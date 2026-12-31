package config

import "os"

// TemporalAddress returns the default Temporal server address (gRPC).
func TemporalAddress() string {
	if v := os.Getenv("TEMPORAL_ADDRESS"); v != "" {
		return v
	}
	return "localhost:7233"
}

// ChatTaskQueue returns the default task queue for the Go bridge worker.
func ChatTaskQueue() string {
	if v := os.Getenv("CHAT_TASK_QUEUE"); v != "" {
		return v
	}
	return "chat-task-queue"
}

// ErzaDaemonURL is the daemon API URL (loopback-only 127.0.0.1:4319).
func ErzaDaemonURL() string {
	if v := os.Getenv("ERZA_API_URL"); v != "" {
		return v
	}
	return "http://127.0.0.1:4319"
}

// ErzaDaemonToken is the bearer token required by the daemon (default dev-token).
func ErzaDaemonToken() string {
	if v := os.Getenv("ERZA_DAEMON_TOKEN"); v != "" {
		return v
	}
	return ""
}
