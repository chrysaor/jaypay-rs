#![doc = include_str!("../README.md")]
#![warn(missing_docs)]

use sqlx::PgExecutor;
use uuid::Uuid;

/// The SQL that creates the tables of this crate, oldest first. Apply each
/// once, in order, with the migration tool of the application. The tables
/// are created in the first schema of the connection's `search_path`.
pub const MIGRATIONS: &[&str] = &[include_str!("../migrations/0001_create_durably_inbox.sql")];

/// Whether a consumer saw a message before.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Receipt {
    /// No committed transaction recorded this message for this consumer.
    /// Handle it in the same transaction.
    First,
    /// A committed transaction already recorded it. Skip it.
    AlreadyProcessed,
}

/// Records that `consumer` receives `message_id`, on the caller's
/// transaction.
///
/// When another transaction recorded the same message and has not finished,
/// this call waits for it: its commit makes the answer
/// [`Receipt::AlreadyProcessed`], and its rollback makes it
/// [`Receipt::First`].
pub async fn receive<'c>(
    executor: impl PgExecutor<'c>,
    consumer: &str,
    message_id: Uuid,
) -> Result<Receipt, sqlx::Error> {
    let inserted = sqlx::query(
        "INSERT INTO durably_inbox (consumer, message_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(consumer)
    .bind(message_id)
    .execute(executor)
    .await?;
    Ok(if inserted.rows_affected() == 1 {
        Receipt::First
    } else {
        Receipt::AlreadyProcessed
    })
}
