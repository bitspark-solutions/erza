//! Persistence: profiles, sessions, messages, tool calls, usage, memory,
//! outbox, schedules, and daemon turn idempotency. The synchronous `Storage`
//! trait is implemented by SQLite and PostgreSQL backends (ADR-0002); SQLite
//! uses rusqlite behind a Mutex with WAL mode and foreign keys on.

pub mod audit;
pub mod db;
pub mod memory;
pub mod migrate;
pub mod outbox;
pub mod postgres;
pub mod run_turns;
pub mod schedules;
pub mod sessions;
pub mod storage;

pub use audit::{AuditEntry, AuditQuery, NewAuditEvent};
pub use db::{SqliteStorage, StorageError};
pub use memory::MemoryItem;
pub use migrate::{migrate_sqlite_to_postgres, MigrationReport, TableMigration};
pub use outbox::OutboxEvent;
pub use postgres::PostgresStorage;
pub use run_turns::RunTurnClaim;
pub use schedules::ScheduledJob;
pub use sessions::SessionMeta;
pub use storage::Storage;
