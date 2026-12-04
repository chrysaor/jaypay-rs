//! Outbox, inbox, deadlines and sagas on PostgreSQL, for services that run
//! as several processes that can stop at any time.
//!
//! Each part is a crate of its own, re-exported here under a feature of the
//! same name. Every feature is on by default.
//!
//! | Feature | Module | What it does |
//! | --- | --- | --- |
//! | `outbox` | [`outbox`] | Stores messages in your transaction and sends them at least once, in commit order per key. |
//! | `inbox` | [`inbox`] | Drops repeated messages, in the transaction that handles them. |
//! | `deadline` | [`deadline`] | Stores deadlines in your transaction and runs each due one through your handler. |
//! | `saga` | [`saga`] | Runs state machines whose steps each commit in one transaction with their messages and deadline. |
//!
//! | `events` | [`events`] | Appends events to streams in your transaction and reads every event in an order that never skips one. |
//!
//! Apply the `MIGRATIONS` of each part you use, in the order outbox, inbox,
//! deadline, saga, events.
#![warn(missing_docs)]

pub use durably_core::{Backoff, BoxError};

#[cfg(feature = "deadline")]
#[doc(inline)]
pub use durably_deadline as deadline;
#[cfg(feature = "events")]
#[doc(inline)]
pub use durably_events as events;
#[cfg(feature = "inbox")]
#[doc(inline)]
pub use durably_inbox as inbox;
#[cfg(feature = "outbox")]
#[doc(inline)]
pub use durably_outbox as outbox;
#[cfg(feature = "saga")]
#[doc(inline)]
pub use durably_saga as saga;
