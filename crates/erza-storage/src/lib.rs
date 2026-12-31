//! SQLite persistence: profiles, sessions, messages, tool calls, usage, memory.
//! Synchronous rusqlite behind a Mutex (see ADR-0002); WAL mode, foreign keys on.

pub mod db;
pub mod memory;
pub mod migrate;
pub mod outbox;
pub mod postgres;
pub mod schedules;
pub mod sessions;
pub mod storage;

pub use db::{SqliteStorage, StorageError};
pub use memory::MemoryItem;
pub use migrate::{migrate_sqlite_to_postgres, MigrationReport, TableMigration};
pub use outbox::OutboxEvent;
pub use postgres::PostgresStorage;
pub use schedules::ScheduledJob;
pub use sessions::SessionMeta;
pub use storage::Storage;
