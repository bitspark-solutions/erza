package workflows

import (
	"time"

	"go.temporal.io/sdk/workflow"
)

// ChatTaskQueue is the task queue the Go bridge worker polls.
const ChatTaskQueue = "chat-task-queue"

// Activity names are registered explicitly (see cmd/worker) so they stay
// stable across refactors and match the workflow-side constants.
const RunTurnActivity = "RunTurn"

// Signal names for the ChatWorkflow prototype.
const (
	UserMessageSignal = "UserMessage"
	CancelSignal      = "Cancel"
)

// Query names for the ChatWorkflow prototype.
const (
	StatusQuery     = "Status"
	LastResultQuery = "LastResult"
)

// idleWait is how long a single wait-for-signal blocks before the workflow
// re-arms its wait (the workflow itself stays alive and durable).
const idleWait = 10 * time.Minute

// ContinueAsNewAfterTurns bounds the event history of a single workflow run:
// once the total completed-turn count reaches a multiple of this value, the
// workflow continues as new with its durable state carried in the input.
const ContinueAsNewAfterTurns int64 = 100

// ChatWorkflowInput is the start argument for ChatWorkflow. The durable state
// fields are populated when a run continues as new so the next run resumes
// with the same session, turn counters, and last result.
type ChatWorkflowInput struct {
	SessionID   string `json:"session_id"`
	Turns       int64  `json:"turns,omitempty"`
	LastTurnSeq int64  `json:"last_turn_seq,omitempty"`
	LastPrompt  string `json:"last_prompt,omitempty"`
	LastResult  string `json:"last_result,omitempty"`
}

// UserMessage is the payload of the UserMessage signal. TurnSeq is the
// idempotency key: a re-delivered turn is ignored.
type UserMessage struct {
	Prompt  string `json:"prompt"`
	TurnSeq int64  `json:"turn_seq"`
}

// RunTurnInput is passed to the RunTurn activity, which calls Erza's
// daemon API (POST /run) with this session_id and prompt.
type RunTurnInput struct {
	SessionID string `json:"session_id"`
	Prompt    string `json:"prompt"`
	TurnSeq   int64  `json:"turn_seq"`
}

// RunTurnResult is returned by the RunTurn activity (parsed from the daemon
// API response).
type RunTurnResult struct {
	SessionID        string `json:"session_id"`
	FinalText        string `json:"final_text"`
	TurnsUsed        int    `json:"turns_used"`
	ToolCallsMade    int    `json:"tool_calls_made"`
	PromptTokens     int    `json:"prompt_tokens"`
	CompletionTokens int    `json:"completion_tokens"`
	TotalTokens      int    `json:"total_tokens"`
}

// ChatStatus is the durable state the workflow exposes to queries.
type ChatStatus struct {
	SessionID   string `json:"session_id"`
	Status      string `json:"status"` // waiting | running | cancelled
	Turns       int64  `json:"turns"`
	LastTurnSeq int64  `json:"last_turn_seq"`
	LastPrompt  string `json:"last_prompt"`
	LastResult  string `json:"last_result"`
}

// ChatWorkflow is the P12.4 prototype: one workflow per conversation
// (workflowId = chat-{session_id}), signal -> run -> query, durable in
// Temporal across worker restarts.
//
// Loop: wait for a UserMessage (or Cancel) signal with a timeout future ->
// run the RunTurn activity (which calls Erza's daemon POST /run) -> record
// the result in workflow state -> wait again. The state lives in the
// workflow's event history, not in worker process memory, so a worker or
// container restart resumes the same workflow deterministically.
func ChatWorkflow(ctx workflow.Context, input ChatWorkflowInput) error {
	logger := workflow.GetLogger(ctx)

	state := &ChatStatus{
		SessionID:   input.SessionID,
		Status:      "waiting",
		Turns:       input.Turns,
		LastTurnSeq: input.LastTurnSeq,
		LastPrompt:  input.LastPrompt,
		LastResult:  input.LastResult,
	}

	if err := workflow.SetQueryHandler(ctx, StatusQuery, func() (*ChatStatus, error) {
		return state, nil
	}); err != nil {
		return err
	}
	if err := workflow.SetQueryHandler(ctx, LastResultQuery, func() (string, error) {
		return state.LastResult, nil
	}); err != nil {
		return err
	}

	msgCh := workflow.GetSignalChannel(ctx, UserMessageSignal)
	cancelCh := workflow.GetSignalChannel(ctx, CancelSignal)

	for {
		var (
			msg       UserMessage
			gotMsg    bool
			gotCancel bool
		)

		timer := workflow.NewTimer(ctx, idleWait)
		selector := workflow.NewSelector(ctx)
		selector.AddReceive(msgCh, func(c workflow.ReceiveChannel, more bool) {
			c.Receive(ctx, &msg)
			gotMsg = true
		})
		selector.AddReceive(cancelCh, func(c workflow.ReceiveChannel, more bool) {
			var reason string
			c.Receive(ctx, &reason)
			logger.Info("Cancel signal received", "reason", reason)
			gotCancel = true
		})
		selector.AddFuture(timer, func(f workflow.Future) {
			logger.Info("No signal before idle timeout; re-arming wait", "session_id", state.SessionID)
		})
		selector.Select(ctx)

		if gotCancel {
			state.Status = "cancelled"
			return nil
		}
		if !gotMsg {
			// Idle timeout: loop and wait again.
			continue
		}

		// Idempotency: ignore re-delivered or out-of-order turns.
		if msg.TurnSeq <= state.LastTurnSeq {
			logger.Info("Ignoring duplicate turn", "turn_seq", msg.TurnSeq, "last", state.LastTurnSeq)
			continue
		}

		state.Status = "running"
		state.LastPrompt = msg.Prompt
		logger.Info("Running turn", "session_id", state.SessionID, "turn_seq", msg.TurnSeq)

		ao := workflow.ActivityOptions{
			StartToCloseTimeout: 10 * time.Minute,
			HeartbeatTimeout:    30 * time.Second,
		}
		actx := workflow.WithActivityOptions(ctx, ao)

		var result RunTurnResult
		err := workflow.ExecuteActivity(actx, RunTurnActivity, RunTurnInput{
			SessionID: state.SessionID,
			Prompt:    msg.Prompt,
			TurnSeq:   msg.TurnSeq,
		}).Get(ctx, &result)

		if err != nil {
			state.Status = "waiting"
			logger.Error("RunTurn activity failed", "error", err, "turn_seq", msg.TurnSeq)
			// Do not advance LastTurnSeq: the client can re-send the turn.
			continue
		}

		state.LastResult = result.FinalText
		state.Turns++
		state.LastTurnSeq = msg.TurnSeq
		state.Status = "waiting"
		logger.Info("Turn completed", "session_id", state.SessionID, "turn_seq", msg.TurnSeq, "turns", state.Turns)

		if state.Turns%ContinueAsNewAfterTurns == 0 {
			logger.Info("History bound reached; continuing as new", "session_id", state.SessionID, "turns", state.Turns)
			return workflow.NewContinueAsNewError(ctx, ChatWorkflow, ChatWorkflowInput{
				SessionID:   state.SessionID,
				Turns:       state.Turns,
				LastTurnSeq: state.LastTurnSeq,
				LastPrompt:  state.LastPrompt,
				LastResult:  state.LastResult,
			})
		}
	}
}
