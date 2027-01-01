package main

import (
	"context"
	"flag"
	"fmt"
	"log"
	"os"
	"strings"

	"github.com/bitspark-solutions/erza/deploy/temporal/go-worker/internal/config"
	"github.com/bitspark-solutions/erza/deploy/temporal/go-worker/workflows"
	"go.temporal.io/sdk/client"
)

func main() {
	workflowID := flag.String("workflow-id", "", "workflow ID to signal (required; chat-<session-id>)")
	runID := flag.String("run-id", "", "run ID (optional; omit if only one run is active)")
	signalName := flag.String("signal", workflows.UserMessageSignal, "signal name (UserMessage or Cancel)")
	prompt := flag.String("prompt", "", "prompt to send with a UserMessage signal (required for UserMessage)")
	turnSeq := flag.Int64("turn-seq", 0, "turn sequence number (required, > 0, for UserMessage)")
	reason := flag.String("reason", "cancelled by client", "reason sent with a Cancel signal")
	address := flag.String("address", config.TemporalAddress(), "Temporal server address")

	flag.Parse()

	if *workflowID == "" {
		fmt.Fprintln(os.Stderr, "error: --workflow-id is required")
		flag.Usage()
		os.Exit(2)
	}

	var payload any
	switch *signalName {
	case workflows.UserMessageSignal:
		if strings.TrimSpace(*prompt) == "" {
			fmt.Fprintln(os.Stderr, "error: --prompt is required for the UserMessage signal")
			flag.Usage()
			os.Exit(2)
		}
		if *turnSeq <= 0 {
			fmt.Fprintln(os.Stderr, "error: --turn-seq must be > 0 for the UserMessage signal")
			flag.Usage()
			os.Exit(2)
		}
		payload = workflows.UserMessage{Prompt: *prompt, TurnSeq: *turnSeq}
	case workflows.CancelSignal:
		payload = *reason
	default:
		fmt.Fprintf(os.Stderr, "error: unknown signal %q (expected %s or %s)\n", *signalName, workflows.UserMessageSignal, workflows.CancelSignal)
		os.Exit(2)
	}

	c, err := client.Dial(client.Options{HostPort: *address})
	if err != nil {
		log.Fatalf("unable to create Temporal client: %v", err)
	}
	defer c.Close()

	if err := c.SignalWorkflow(
		context.Background(),
		*workflowID,
		*runID,
		*signalName,
		payload,
	); err != nil {
		log.Fatalf("unable to send signal: %v", err)
	}

	fmt.Printf("Sent signal %q to workflow %q\n", *signalName, *workflowID)
}
