package main

import (
	"log"
	"os"

	"github.com/bitspark-solutions/erza/deploy/temporal/go-worker/activities"
	"github.com/bitspark-solutions/erza/deploy/temporal/go-worker/internal/config"
	"github.com/bitspark-solutions/erza/deploy/temporal/go-worker/workflows"
	"go.temporal.io/sdk/activity"
	"go.temporal.io/sdk/client"
	"go.temporal.io/sdk/worker"
)

// main starts the Go bridge worker that owns ChatWorkflow for the Erza spike.
func main() {
	temporalAddress := config.TemporalAddress()
	chatTaskQueue := config.ChatTaskQueue()
	logger := log.New(os.Stdout, "[GoWorker] ", log.LstdFlags)
	logger.Printf("starting Go bridge worker on %s task queue %q", temporalAddress, chatTaskQueue)

	c, err := client.Dial(client.Options{HostPort: temporalAddress})
	if err != nil {
		log.Fatalf("unable to create Temporal client: %v", err)
	}
	defer c.Close()

	w := worker.New(c, chatTaskQueue, worker.Options{})
	w.RegisterWorkflow(workflows.ChatWorkflow)

	// Register activities with explicit names matching workflow constants.
	w.RegisterActivityWithOptions(activities.RunTurn, activity.RegisterOptions{Name: workflows.RunTurnActivity})

	logger.Printf("Go worker listening on task queue %q", chatTaskQueue)
	if err := w.Run(worker.InterruptCh()); err != nil {
		log.Fatalf("unable to start worker: %v", err)
	}
}
