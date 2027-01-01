package workflows_test

import (
	"context"
	"errors"
	"fmt"
	"testing"
	"time"

	"github.com/bitspark-solutions/erza/deploy/temporal/go-worker/activities"
	"github.com/bitspark-solutions/erza/deploy/temporal/go-worker/workflows"
	"github.com/stretchr/testify/mock"
	"go.temporal.io/sdk/activity"
	"go.temporal.io/sdk/converter"
	"go.temporal.io/sdk/testsuite"
	"go.temporal.io/sdk/workflow"
)

func newWorkflowEnvironment() *testsuite.TestWorkflowEnvironment {
	var suite testsuite.WorkflowTestSuite
	env := suite.NewTestWorkflowEnvironment()
	env.RegisterWorkflow(workflows.ChatWorkflow)
	env.RegisterActivityWithOptions(activities.RunTurn, activity.RegisterOptions{Name: workflows.RunTurnActivity})
	return env
}

func TestChatWorkflowSignalRunQuery(t *testing.T) {
	env := newWorkflowEnvironment()

	env.OnActivity(workflows.RunTurnActivity, mock.Anything, workflows.RunTurnInput{
		SessionID: "session-1",
		Prompt:    "hello",
		TurnSeq:   1,
	}).Return(workflows.RunTurnResult{
		SessionID: "session-1",
		FinalText: "hi there",
		TurnsUsed: 1,
	}, nil).Once()

	env.RegisterDelayedCallback(func() {
		env.SignalWorkflow(workflows.UserMessageSignal, workflows.UserMessage{Prompt: "hello", TurnSeq: 1})
	}, time.Second)

	env.RegisterDelayedCallback(func() {
		value, err := env.QueryWorkflow(workflows.StatusQuery)
		if err != nil {
			t.Fatalf("query Status: %v", err)
		}
		var status workflows.ChatStatus
		if err := value.Get(&status); err != nil {
			t.Fatalf("decode Status: %v", err)
		}
		if status.SessionID != "session-1" {
			t.Fatalf("status session_id = %q, want session-1", status.SessionID)
		}
		if status.Status != "waiting" {
			t.Fatalf("status = %q, want waiting", status.Status)
		}
		if status.Turns != 1 || status.LastTurnSeq != 1 {
			t.Fatalf("turns=%d last_turn_seq=%d, want 1/1", status.Turns, status.LastTurnSeq)
		}
		if status.LastPrompt != "hello" {
			t.Fatalf("last_prompt = %q, want hello", status.LastPrompt)
		}
		if status.LastResult != "hi there" {
			t.Fatalf("last_result = %q, want hi there", status.LastResult)
		}
	}, 2*time.Second)

	env.RegisterDelayedCallback(func() {
		value, err := env.QueryWorkflow(workflows.LastResultQuery)
		if err != nil {
			t.Fatalf("query LastResult: %v", err)
		}
		var result string
		if err := value.Get(&result); err != nil {
			t.Fatalf("decode LastResult: %v", err)
		}
		if result != "hi there" {
			t.Fatalf("last result = %q, want hi there", result)
		}
	}, 3*time.Second)

	// A re-delivered turn must be ignored and must not call the activity again.
	env.RegisterDelayedCallback(func() {
		env.SignalWorkflow(workflows.UserMessageSignal, workflows.UserMessage{Prompt: "hello", TurnSeq: 1})
	}, 4*time.Second)

	env.RegisterDelayedCallback(func() {
		value, err := env.QueryWorkflow(workflows.StatusQuery)
		if err != nil {
			t.Fatalf("query Status after duplicate: %v", err)
		}
		var status workflows.ChatStatus
		if err := value.Get(&status); err != nil {
			t.Fatalf("decode Status after duplicate: %v", err)
		}
		if status.Turns != 1 || status.LastTurnSeq != 1 {
			t.Fatalf("duplicate changed state: turns=%d last_turn_seq=%d", status.Turns, status.LastTurnSeq)
		}
	}, 5*time.Second)

	env.RegisterDelayedCallback(func() {
		env.SignalWorkflow(workflows.CancelSignal, "test done")
	}, 6*time.Second)

	env.ExecuteWorkflow(workflows.ChatWorkflow, workflows.ChatWorkflowInput{SessionID: "session-1"})

	if !env.IsWorkflowCompleted() {
		t.Fatal("workflow did not complete")
	}
	if err := env.GetWorkflowError(); err != nil {
		t.Fatalf("workflow error: %v", err)
	}
	env.AssertNumberOfCalls(t, workflows.RunTurnActivity, 1)
	env.AssertExpectations(t)
}

func TestChatWorkflowRetriesFailedTurnWithoutAdvancingSeq(t *testing.T) {
	env := newWorkflowEnvironment()

	input := workflows.RunTurnInput{SessionID: "session-2", Prompt: "retry me", TurnSeq: 1}
	env.OnActivity(workflows.RunTurnActivity, mock.Anything, input).Return(func(context.Context, workflows.RunTurnInput) (workflows.RunTurnResult, error) {
		return workflows.RunTurnResult{}, context.DeadlineExceeded
	}).Once()
	env.OnActivity(workflows.RunTurnActivity, mock.Anything, input).Return(workflows.RunTurnResult{
		SessionID: "session-2",
		FinalText: "recovered",
	}, nil).Once()

	env.RegisterDelayedCallback(func() {
		env.SignalWorkflow(workflows.UserMessageSignal, workflows.UserMessage{Prompt: "retry me", TurnSeq: 1})
	}, time.Second)

	// Same turn_seq after a failed activity must be accepted and run.
	env.RegisterDelayedCallback(func() {
		env.SignalWorkflow(workflows.UserMessageSignal, workflows.UserMessage{Prompt: "retry me", TurnSeq: 1})
	}, 2*time.Second)

	env.RegisterDelayedCallback(func() {
		value, err := env.QueryWorkflow(workflows.StatusQuery)
		if err != nil {
			t.Fatalf("query Status: %v", err)
		}
		var status workflows.ChatStatus
		if err := value.Get(&status); err != nil {
			t.Fatalf("decode Status: %v", err)
		}
		if status.LastResult != "recovered" || status.Turns != 1 || status.LastTurnSeq != 1 {
			t.Fatalf("unexpected status after retry: %+v", status)
		}
	}, 3*time.Second)

	env.RegisterDelayedCallback(func() {
		env.SignalWorkflow(workflows.CancelSignal, "test done")
	}, 4*time.Second)

	env.ExecuteWorkflow(workflows.ChatWorkflow, workflows.ChatWorkflowInput{SessionID: "session-2"})

	if err := env.GetWorkflowError(); err != nil {
		t.Fatalf("workflow error: %v", err)
	}
	env.AssertNumberOfCalls(t, workflows.RunTurnActivity, 2)
}

func TestChatWorkflowContinuesAsNewPreservingState(t *testing.T) {
	limit := workflows.ContinueAsNewAfterTurns

	env := newWorkflowEnvironment()
	env.OnActivity(workflows.RunTurnActivity, mock.Anything, mock.Anything).
		Return(func(_ context.Context, input workflows.RunTurnInput) (workflows.RunTurnResult, error) {
			return workflows.RunTurnResult{
				SessionID: input.SessionID,
				FinalText: fmt.Sprintf("reply-%d", input.TurnSeq),
			}, nil
		})

	for seq := int64(1); seq <= limit; seq++ {
		turn := seq
		env.RegisterDelayedCallback(func() {
			env.SignalWorkflow(workflows.UserMessageSignal, workflows.UserMessage{
				Prompt:  fmt.Sprintf("prompt-%d", turn),
				TurnSeq: turn,
			})
		}, time.Duration(turn)*time.Second)
	}

	env.ExecuteWorkflow(workflows.ChatWorkflow, workflows.ChatWorkflowInput{SessionID: "session-can"})

	if !env.IsWorkflowCompleted() {
		t.Fatal("workflow did not complete first run")
	}
	err := env.GetWorkflowError()
	var continueAsNew *workflow.ContinueAsNewError
	if !errors.As(err, &continueAsNew) {
		t.Fatalf("expected ContinueAsNewError after %d turns, got %v", limit, err)
	}
	env.AssertNumberOfCalls(t, workflows.RunTurnActivity, int(limit))

	var nextInput workflows.ChatWorkflowInput
	if err := converter.GetDefaultDataConverter().FromPayloads(continueAsNew.Input, &nextInput); err != nil {
		t.Fatalf("decode continue-as-new input: %v", err)
	}
	if nextInput.SessionID != "session-can" {
		t.Fatalf("continued session_id = %q, want session-can", nextInput.SessionID)
	}
	if nextInput.Turns != limit || nextInput.LastTurnSeq != limit {
		t.Fatalf("continued turns=%d last_turn_seq=%d, want %d/%d", nextInput.Turns, nextInput.LastTurnSeq, limit, limit)
	}
	if nextInput.LastPrompt != fmt.Sprintf("prompt-%d", limit) {
		t.Fatalf("continued last_prompt = %q", nextInput.LastPrompt)
	}
	if nextInput.LastResult != fmt.Sprintf("reply-%d", limit) {
		t.Fatalf("continued last_result = %q", nextInput.LastResult)
	}

	// Simulate the next Temporal run starting from the continue-as-new input.
	env2 := newWorkflowEnvironment()

	restoredAssert := func() {
		value, err := env2.QueryWorkflow(workflows.StatusQuery)
		if err != nil {
			t.Fatalf("query Status: %v", err)
		}
		var status workflows.ChatStatus
		if err := value.Get(&status); err != nil {
			t.Fatalf("decode Status: %v", err)
		}
		if status.SessionID != "session-can" || status.Status != "waiting" {
			t.Fatalf("restored session/status = %+v", status)
		}
		if status.Turns != limit || status.LastTurnSeq != limit {
			t.Fatalf("restored turns=%d last_turn_seq=%d, want %d/%d", status.Turns, status.LastTurnSeq, limit, limit)
		}
		if status.LastPrompt != fmt.Sprintf("prompt-%d", limit) {
			t.Fatalf("restored last_prompt = %q", status.LastPrompt)
		}
		if status.LastResult != fmt.Sprintf("reply-%d", limit) {
			t.Fatalf("restored last_result = %q", status.LastResult)
		}
	}

	env2.RegisterDelayedCallback(func() {
		restoredAssert()
		value, err := env2.QueryWorkflow(workflows.LastResultQuery)
		if err != nil {
			t.Fatalf("query LastResult: %v", err)
		}
		var result string
		if err := value.Get(&result); err != nil {
			t.Fatalf("decode LastResult: %v", err)
		}
		if result != fmt.Sprintf("reply-%d", limit) {
			t.Fatalf("restored LastResult = %q", result)
		}
	}, time.Second)

	// A re-delivered turn from before the continuation must still be ignored.
	env2.RegisterDelayedCallback(func() {
		env2.SignalWorkflow(workflows.UserMessageSignal, workflows.UserMessage{
			Prompt:  "duplicate",
			TurnSeq: limit,
		})
	}, 2*time.Second)

	env2.RegisterDelayedCallback(func() {
		restoredAssert()
	}, 3*time.Second)

	nextSeq := limit + 1
	env2.OnActivity(workflows.RunTurnActivity, mock.Anything, workflows.RunTurnInput{
		SessionID: "session-can",
		Prompt:    fmt.Sprintf("prompt-%d", nextSeq),
		TurnSeq:   nextSeq,
	}).Return(workflows.RunTurnResult{
		SessionID: "session-can",
		FinalText: fmt.Sprintf("reply-%d", nextSeq),
	}, nil).Once()

	env2.RegisterDelayedCallback(func() {
		env2.SignalWorkflow(workflows.UserMessageSignal, workflows.UserMessage{
			Prompt:  fmt.Sprintf("prompt-%d", nextSeq),
			TurnSeq: nextSeq,
		})
	}, 4*time.Second)

	env2.RegisterDelayedCallback(func() {
		value, err := env2.QueryWorkflow(workflows.StatusQuery)
		if err != nil {
			t.Fatalf("query Status after next turn: %v", err)
		}
		var status workflows.ChatStatus
		if err := value.Get(&status); err != nil {
			t.Fatalf("decode Status after next turn: %v", err)
		}
		if status.Turns != limit+1 || status.LastTurnSeq != nextSeq {
			t.Fatalf("after next turn turns=%d last_turn_seq=%d, want %d/%d", status.Turns, status.LastTurnSeq, limit+1, nextSeq)
		}
		if status.LastResult != fmt.Sprintf("reply-%d", nextSeq) {
			t.Fatalf("after next turn last_result = %q", status.LastResult)
		}
	}, 5*time.Second)

	env2.RegisterDelayedCallback(func() {
		env2.SignalWorkflow(workflows.CancelSignal, "test done")
	}, 6*time.Second)

	env2.ExecuteWorkflow(workflows.ChatWorkflow, nextInput)

	if err := env2.GetWorkflowError(); err != nil {
		t.Fatalf("second run workflow error: %v", err)
	}
	env2.AssertNumberOfCalls(t, workflows.RunTurnActivity, 1)
	env2.AssertExpectations(t)
}
