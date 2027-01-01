package activities

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/bitspark-solutions/erza/deploy/temporal/go-worker/workflows"
	"go.temporal.io/sdk/testsuite"
)

func TestRunTurnCallsDaemonAndMapsResponse(t *testing.T) {
	var (
		gotMethod string
		gotPath   string
		gotToken  string
		gotBody   map[string]any
	)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotMethod = r.Method
		gotPath = r.URL.Path
		gotToken = r.Header.Get("x-erza-token")
		if err := json.NewDecoder(r.Body).Decode(&gotBody); err != nil {
			t.Errorf("decode request: %v", err)
		}
		w.Header().Set("content-type", "application/json")
		_, _ = w.Write([]byte(`{
			"session_id": "session-1",
			"final_text": "done",
			"turns_used": 2,
			"tool_calls_made": 1,
			"usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
		}`))
	}))
	defer srv.Close()

	t.Setenv("ERZA_API_URL", srv.URL)
	t.Setenv("ERZA_DAEMON_TOKEN", "secret-token")

	var suite testsuite.WorkflowTestSuite
	env := suite.NewTestActivityEnvironment()
	env.RegisterActivity(RunTurn)

	value, err := env.ExecuteActivity(RunTurn, workflows.RunTurnInput{
		SessionID: "session-1",
		Prompt:    "hello",
		TurnSeq:   7,
	})
	if err != nil {
		t.Fatalf("RunTurn: %v", err)
	}

	var result workflows.RunTurnResult
	if err := value.Get(&result); err != nil {
		t.Fatalf("decode result: %v", err)
	}
	if gotMethod != http.MethodPost || gotPath != "/run" {
		t.Fatalf("request = %s %s, want POST /run", gotMethod, gotPath)
	}
	if gotToken != "secret-token" {
		t.Fatalf("x-erza-token = %q, want secret-token", gotToken)
	}
	if gotBody["session_id"] != "session-1" || gotBody["prompt"] != "hello" {
		t.Fatalf("request body = %#v", gotBody)
	}
	if gotBody["turn_seq"] != float64(7) {
		t.Fatalf("request body turn_seq = %#v, want 7", gotBody["turn_seq"])
	}
	if result.SessionID != "session-1" || result.FinalText != "done" {
		t.Fatalf("result = %+v", result)
	}
	if result.TurnsUsed != 2 || result.ToolCallsMade != 1 {
		t.Fatalf("counts = %+v", result)
	}
	if result.PromptTokens != 10 || result.CompletionTokens != 5 || result.TotalTokens != 15 {
		t.Fatalf("usage = %+v", result)
	}
}

func TestRunTurnReturnsErrorOnDaemonFailure(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Error(w, `{"error":"session not found"}`, http.StatusNotFound)
	}))
	defer srv.Close()

	t.Setenv("ERZA_API_URL", srv.URL)

	var suite testsuite.WorkflowTestSuite
	env := suite.NewTestActivityEnvironment()
	env.RegisterActivity(RunTurn)

	_, err := env.ExecuteActivity(RunTurn, workflows.RunTurnInput{SessionID: "missing", Prompt: "hi"})
	if err == nil {
		t.Fatal("expected error for daemon 404")
	}
}
