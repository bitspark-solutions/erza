package workflows_test

import (
	"context"
	"testing"
	"time"

	"github.com/bitspark-solutions/erza/deploy/temporal/go-worker/activities"
	"github.com/bitspark-solutions/erza/deploy/temporal/go-worker/workflows"
	"github.com/stretchr/testify/mock"
	"go.temporal.io/sdk/activity"
	"go.temporal.io/sdk/testsuite"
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
