package main

import (
	"context"
	"flag"
	"fmt"
	"log"
	"os"

	"github.com/bitspark-solutions/erza/deploy/temporal/go-worker/internal/config"
	"github.com/bitspark-solutions/erza/deploy/temporal/go-worker/workflows"
	"go.temporal.io/sdk/client"
)

func main() {
	session := flag.String("session", "", "session ID (required)")
	taskQueue := flag.String("task-queue", config.ChatTaskQueue(), "Temporal task queue for the workflow")
	address := flag.String("address", config.TemporalAddress(), "Temporal server address")

	flag.Parse()

	if *session == "" {
		fmt.Fprintln(os.Stderr, "error: --session is required")
		flag.Usage()
		os.Exit(2)
	}

	c, err := client.Dial(client.Options{HostPort: *address})
	if err != nil {
		log.Fatalf("unable to create Temporal client: %v", err)
	}
	defer c.Close()

	workflowID := "chat-" + *session
	we, err := c.ExecuteWorkflow(context.Background(), client.StartWorkflowOptions{
		ID:        workflowID,
		TaskQueue: *taskQueue,
	}, workflows.ChatWorkflow, workflows.ChatWorkflowInput{SessionID: *session})
	if err != nil {
		log.Fatalf("unable to start workflow: %v", err)
	}

	fmt.Printf("Started workflow\n  WorkflowID: %s\n  RunID:      %s\n", we.GetID(), we.GetRunID())
	fmt.Println("Chat workflow is now waiting for UserMessage signals (prompt, turn_seq).")
}
