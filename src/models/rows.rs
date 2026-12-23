//! The rows of `chat_threads` and `chat_messages` as they're stored. Read and write them through
//! [`Thread`](crate::Thread) and [`Message`](crate::Message), which lock the thread, number each
//! change and open sealed bodies; these are for exports and reports of your own.

use laravel::model::model;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde_json::Value;

use crate::integrations::organization::organization;

/// A row of `chat_threads`.
#[cfg_attr(
    feature = "organization",
    laravel_organization::belongs_to_organization
)]
#[model(table = "chat_threads")]
pub struct ThreadRow {
    pub id: Uuid,
    /// The organization it belongs to, `0` without the `organization` feature.
    #[default]
    pub organization_id: i64,
    pub name: Option<String>,
    pub meta: Value,
    /// The number of its latest change.
    #[default]
    pub seq: i64,
    pub created_by_type: Option<String>,
    pub created_by_id: Option<String>,
    /// When its last message was sent, or when it was made.
    pub active_at: Timestamp,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A row of `chat_messages`. With the `organization` feature, `body` is sealed with the
/// organization's key: an export opens it with `.decrypting(MessageRow::body)`.
#[cfg_attr(
    feature = "organization",
    laravel_organization::belongs_to_organization
)]
#[model(table = "chat_messages")]
pub struct MessageRow {
    pub id: Uuid,
    #[default]
    pub organization_id: i64,
    pub thread_id: Uuid,
    pub author_type: String,
    pub author_id: String,
    pub seq: i64,
    pub changed_seq: i64,
    pub reply_to_id: Option<Uuid>,
    pub body: Option<String>,
    pub edited_at: Option<Timestamp>,
    pub deleted_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// Each model's query in the current organization, which laravel-organization's guard asks of
/// every read and write of a scoped table.
macro_rules! in_organization {
    ($($model:ty),*) => {$(
        impl $model {
            pub(crate) fn in_organization() -> laravel::Result<laravel::db::Builder<Self>> {
                Ok(Self::query().filter(Self::organization_id.eq(organization()?)))
            }
        }
    )*};
}

in_organization!(
    ThreadRow,
    MessageRow,
    crate::Participant,
    crate::Reaction,
    crate::Attachment
);
