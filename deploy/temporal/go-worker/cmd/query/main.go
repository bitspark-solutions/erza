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
	queryType := flag.String("query", workflows.StatusQuery, "query type (Status, LastResult)")
	workflowID := flag.String("workflow-id", "", "workflow ID to query (required; chat-<session-id>)")
	runID := flag.String("run-id", "", "run ID (optional; omit if querying the latest run)")
	address := flag.String("address", config.TemporalAddress(), "Temporal server address")

	flag.Parse()

	if *workflowID == "" {
		fmt.Fprintln(os.Stderr, "error: --workflow-id is required")
		flag.Usage()
		os.Exit(2)
	}

	switch *queryType {
	case workflows.StatusQuery, workflows.LastResultQuery:
	default:
		fmt.Fprintf(os.Stderr, "error: unknown query type %q (expected %s or %s)\n", *queryType, workflows.StatusQuery, workflows.LastResultQuery)
		flag.Usage()
		os.Exit(2)
	}

	c, err := client.Dial(client.Options{HostPort: *address})
	if err != nil {
		log.Fatalf("unable to create Temporal client: %v", err)
	}
	defer c.Close()

	value, err := c.QueryWorkflow(context.Background(), *workflowID, *runID, *queryType)
	if err != nil {
		log.Fatalf("unable to query workflow: %v", err)
	}

	switch *queryType {
	case workflows.StatusQuery:
		var status workflows.ChatStatus
		if err := value.Get(&status); err != nil {
			log.Fatalf("failed to decode status: %v", err)
		}
		fmt.Printf("Session %s status: %s, turns=%d, last_turn_seq=%d, last_result=%q\n",
			status.SessionID, status.Status, status.Turns, status.LastTurnSeq, status.LastResult)
	case workflows.LastResultQuery:
		var result string
		if err := value.Get(&result); err != nil {
			log.Fatalf("failed to decode last result: %v", err)
		}
		fmt.Println(result)
	}
}
