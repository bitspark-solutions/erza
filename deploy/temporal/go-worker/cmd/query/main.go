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
	queryType := flag.String("query", "Status", "query type (Status, LastResult)")
	workflowID := flag.String("workflow-id", "", "workflow ID to query")
	address := flag.String("address", config.TemporalAddress(), "Temporal server address")

	flag.Parse()

	if *workflowID == "" {
		fmt.Fprintln(os.Stderr, "error: --workflow-id is required")
		flag.Usage()
		os.Exit(2)
	}

	c, err := client.Dial(client.Options{HostPort: *address})
	if err != nil {
		log.Fatalf("unable to create Temporal client: %v", err)
	}
	defer c.Close()

	args := workflows.ChatStatus{
		SessionID: *workflowID,
	}

	switch *queryType {
	case "Status":
		var status workflows.ChatStatus
		err := c.GetWorkflow(context.Background(), *workflowID, &args)
		if err != nil {
			log.Fatalf("failed to get status: %v", err)
		}
		fmt.Printf("Session %s status: %s, turns=%d\n", args.SessionID, args.Status, args.Turns)
	case "LastResult":
		var result string
		err := c.GetWorkflow(context.Background(), *workflowID, &args)
		if err != nil {
			log.Fatalf("failed to get last result: %v", err)
		}
		fmt.Println(result)
	default:
		fmt.Fprintf(os.Stderr, "unknown query type %q", *queryType)
		flag.Usage()
		os.Exit(2)
	}
}