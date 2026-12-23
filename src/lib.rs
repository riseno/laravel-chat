#![doc = include_str!("../README.md")]

mod config;
mod error;
pub mod events;
mod integrations;
mod models;
mod service_provider;

pub use config::ChatConfig;
pub use error::Error;
pub use models::{
    Attachment, HasConversations, Message, MessageRow, Messages, Participant, PendingAttachment,
    PendingMember, PendingMessage, PendingThread, Reaction, Thread, ThreadRow, Threads,
};
pub use service_provider::ChatServiceProvider;

/// The package's tables, for an application's migration that names them, such as one turning on
/// laravel-organization's row-level security:
///
/// ```no_run
/// # #[cfg(feature = "organization")]
/// pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
///     for table in laravel_chat::TABLES {
///         laravel_organization::rls::enable(tx, table).await?;
///     }
///     Ok(())
/// }
/// ```
pub const TABLES: [&str; 5] = [
    "chat_threads",
    "chat_participants",
    "chat_messages",
    "chat_reactions",
    "chat_attachments",
];

/// What most code needs: `use laravel_chat::prelude::*;`.
pub mod prelude {
    pub use crate::{
        Attachment, ChatServiceProvider, Error, HasConversations, Message, Participant, Thread,
    };
}
