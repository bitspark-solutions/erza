package activities

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"log"
	"net/http"
	"os"
	"time"

	"github.com/bitspark-solutions/erza/deploy/temporal/go-worker/workflows"
	"go.temporal.io/sdk/activity"
)

// RunTurn calls Erza's daemon API (POST /run) with the session_id and prompt.
// The daemon runs loopback-only on 127.0.0.1:4319. The worker container reaches it
// via ERZA_API_URL env var (default http://host.docker.internal:4319) which
// Docker Desktop forwards to the host loopback. A token may be provided via
// ERZA_DAEMON_TOKEN; if empty the daemon allows unauthenticated loopback access.
func RunTurn(ctx context.Context, input workflows.RunTurnInput) (workflows.RunTurnResult, error) {
	daemonURL := os.Getenv("ERZA_API_URL")
	if daemonURL == "" {
		daemonURL = "http://127.0.0.1:4319"
	}

	token := os.Getenv("ERZA_DAEMON_TOKEN")

	log.Printf("[Go] RunTurn started: session=%s turn=%d", input.SessionID, input.TurnSeq)

	// Heartbeat so Temporal UI shows progress; the workflow's StartToCloseTimeout
	// bounds the total call duration (10 min) and the activity itself can heartbeat
	// again if needed for very long LLM runs.
	activity.RecordHeartbeat(ctx, "starting turn")

	payload := map[string]any{
		"session_id": input.SessionID,
		"prompt":     input.Prompt,
		"turn_seq":   input.TurnSeq,
	}
	body, err := json.Marshal(payload)
	if err != nil {
		return workflows.RunTurnResult{}, fmt.Errorf("marshal request: %w", err)
	}

	req, err := http.NewRequestWithContext(ctx, http.MethodPost, daemonURL+"/run", bytes.NewReader(body))
	if err != nil {
		return workflows.RunTurnResult{}, fmt.Errorf("create request: %w", err)
	}
	req.Header.Set("content-type", "application/json")
	if token != "" {
		req.Header.Set("x-erza-token", token)
	}

	client := &http.Client{Timeout: 15 * time.Minute}

	activity.RecordHeartbeat(ctx, "calling daemon /run")

	resp, err := client.Do(req)
	if err != nil {
		return workflows.RunTurnResult{}, fmt.Errorf("POST /run: %w", err)
	}
	defer resp.Body.Close()

	respBody, err := io.ReadAll(resp.Body)
	if err != nil {
		return workflows.RunTurnResult{}, fmt.Errorf("read response: %w", err)
	}

	if resp.StatusCode != http.StatusOK {
		return workflows.RunTurnResult{}, fmt.Errorf("daemon %d: %s", resp.StatusCode, string(respBody))
	}

	var out struct {
		SessionID     string `json:"session_id"`
		FinalText     string `json:"final_text"`
		TurnsUsed     int    `json:"turns_used"`
		ToolCallsMade int    `json:"tool_calls_made"`
		Usage         struct {
			PromptTokens     int `json:"prompt_tokens"`
			CompletionTokens int `json:"completion_tokens"`
			TotalTokens      int `json:"total_tokens"`
		} `json:"usage"`
	}
	if err := json.Unmarshal(respBody, &out); err != nil {
		return workflows.RunTurnResult{}, fmt.Errorf("parse response: %w", err)
	}

	activity.RecordHeartbeat(ctx, "turn complete")

	return workflows.RunTurnResult{
		SessionID:        out.SessionID,
		FinalText:        out.FinalText,
		TurnsUsed:        out.TurnsUsed,
		ToolCallsMade:    out.ToolCallsMade,
		PromptTokens:     out.Usage.PromptTokens,
		CompletionTokens: out.Usage.CompletionTokens,
		TotalTokens:      out.Usage.TotalTokens,
	}, nil
}
