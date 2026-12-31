package main

import (
	"flag"
	"fmt"
	"log"
	"os"

	"github.com/bitspark-solutions/erza/deploy/temporal/go-worker/internal/config"
	"github.com/bitspark-solutions/erza/deploy/temporal/go-worker/workflows"
	"go.temporal.io/sdk/client"
)

func main() {
	name := flag.String("session", "", "session ID (required)")
	taskQueue := flag.String("task-queue", config.ChatTaskQueue(), "Temporal task queue for the workflow")
	address := flag.String("address", config.TemporalAddress(), "Temporal server address")
	wait := flag.Bool("wait", false, "wait for workflow to complete and print result (default false)")

	flag.Parse()

	if *session == "" {
		fmt.Fprintln(os.Stderr, "error: --session is required")
		flag.Usage()
		os.Exit(2)
	}

	if *wait {
		fmt.Fprintln(os.Stderr, "error: --wait is not supported for ChatWorkflow (long-running); use --wait=false")
		os.Exit(1)
	}

	c, err := client.Dial(client.Options{HostPort: *address})
	if err != nil {
		log.Fatalf("unable to create Temporal client: %v", err)
	}
	defer c.Close()

	we, err := c.ExecuteWorkflow(context.Background(), client.StartWorkflowOptions{
		ID:        *session,
		TaskQueue: *taskQueue,
		Options:   client.StartWorkflowOptions{},
	}, workflows.ChatWorkflow, *session)
	if err != nil {
		log.Fatalf("unable to start workflow: %v", err)
	}

	fmt.Printf("Started workflow\n  WorkflowID: %s\n  RunID:      %s\n", we.GetID(), we.GetRunID())
	fmt.Println("Chat workflow is now waiting for UserMessage signals (prompt, turn_seq).")

	if *wait {
		// This should never happen because ChatWorkflow loops indefinitely.
		fmt.Println("Waiting for workflow to complete (will not finish)")
	}
}