//! What happens in threads, as events with IDs, never text, so they're safe to queue. With
//! [`ChatServiceProvider::broadcast`](crate::ChatServiceProvider::broadcast), each one is also a
//! hint on every member's private channel: the thread, its `seq`, and the message, if any, so
//! the member's client catches up with [`Thread::messages`](crate::Thread::messages).
//!
//! Each runs its listeners as it's dispatched, inside the change's transaction. A queued
//! listener's job is made then and pushed once the transaction commits, so with the
//! `organization` feature, laravel-organization's `InOrganization` runs it in the thread's
//! organization. A listener that isn't queued runs under the thread's lock, and its error undoes
//! the change.

use std::sync::Arc;

use laravel::broadcast::{Broadcast, Channel};
use laravel::event::Event;
use laravel::queue::Queueable;
use laravel::str::Uuid;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Participant;
use crate::integrations::organization::hint_organization;

/// The channel a member's hints go to, as the provider names it.
pub(crate) type Channels = Arc<dyn Fn(&Participant) -> String + Send + Sync>;

/// What an event broadcasts: its private channels' names, none when broadcasting is off, and its
/// payload. A queued listener's copy carries them too: IDs, never text.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Hint {
    channels: Vec<String>,
    payload: Value,
}

impl Hint {
    /// The hint of a change to `thread` as of `seq`, about `message` if it names one, for
    /// `members`.
    pub(crate) async fn to(
        members: &[Participant],
        thread: Uuid,
        seq: i64,
        message: Option<Uuid>,
    ) -> laravel::Result<Self> {
        let Some(channel) = laravel::resolve::<crate::service_provider::Settings>()
            .await?
            .broadcast
            .clone()
        else {
            return Ok(Self::default());
        };
        let channels = members
            .iter()
            .map(|member| {
                let name = channel(member);
                // A failure, so a client sees "Server Error" and the log the member's key...
                Channel::private(&name).map(|_| name.clone()).map_err(|error| {
                    laravel::Error::msg(
                        format!(
                            "{error}: the chat channel of {} {} is `{name}`. Name it with ChatServiceProvider::new().broadcast_to(|member| ..)",
                            member.participant_type, member.participant_id
                        ),
                    )
                })
            })
            .collect::<laravel::Result<_>>()?;
        let mut payload = json!({ "thread": thread, "seq": seq });
        if let Some(message) = message {
            payload["message"] = json!(message);
        }
        if let Some(organization) = hint_organization() {
            payload["organization"] = json!(organization);
        }
        Ok(Self { channels, payload })
    }
}

/// Each event's `Broadcast`, by the hint it was made with.
macro_rules! hinted {
    ($($event:ident => $name:literal,)*) => {$(
        impl Broadcast for $event {
            fn broadcast_on(&self) -> laravel::Result<Vec<Channel>> {
                self.hint.channels.iter().map(Channel::private).collect()
            }

            fn broadcast_as(&self) -> &str {
                $name
            }

            fn broadcast_with(&self) -> laravel::Result<Value> {
                Ok(self.hint.payload.clone())
            }
        }
    )*};
}

hinted! {
    ThreadCreated => "chat.thread.created",
    ThreadUpdated => "chat.thread.updated",
    MemberAdded => "chat.member.added",
    MemberRemoved => "chat.member.removed",
    MessageSent => "chat.message.sent",
    MessageEdited => "chat.message.edited",
    MessageDeleted => "chat.message.deleted",
    ReactionAdded => "chat.reaction.added",
    ReactionRemoved => "chat.reaction.removed",
    ThreadRead => "chat.thread.read",
}

/// A thread was made, with its first members. Hinted as `chat.thread.created` to them.
#[derive(Clone, Debug, Event, Queueable)]
#[event(broadcast, at_dispatch)]
pub struct ThreadCreated {
    pub organization_id: i64,
    pub thread_id: Uuid,
    #[serde(default)]
    pub(crate) hint: Hint,
}

/// A member renamed a thread or changed its `meta`. Hinted as `chat.thread.updated` to every
/// member, without the name: a client reads the thread again.
#[derive(Clone, Debug, Event, Queueable)]
#[event(broadcast, at_dispatch)]
pub struct ThreadUpdated {
    pub organization_id: i64,
    pub thread_id: Uuid,
    pub updated_by_type: String,
    pub updated_by_id: String,
    #[serde(default)]
    pub(crate) hint: Hint,
}

/// Someone joined a thread, or came back to it. Hinted as `chat.member.added` to every member.
#[derive(Clone, Debug, Event, Queueable)]
#[event(broadcast, at_dispatch)]
pub struct MemberAdded {
    pub organization_id: i64,
    pub thread_id: Uuid,
    pub participant_type: String,
    pub participant_id: String,
    #[serde(default)]
    pub(crate) hint: Hint,
}

/// Someone left a thread or was removed. Hinted as `chat.member.removed` to the members and to
/// them.
#[derive(Clone, Debug, Event, Queueable)]
#[event(broadcast, at_dispatch)]
pub struct MemberRemoved {
    pub organization_id: i64,
    pub thread_id: Uuid,
    pub participant_type: String,
    pub participant_id: String,
    #[serde(default)]
    pub(crate) hint: Hint,
}

/// A message was sent: once per message, however often its client sent it. Hinted as
/// `chat.message.sent`.
#[derive(Clone, Debug, Event, Queueable)]
#[event(broadcast, at_dispatch)]
pub struct MessageSent {
    pub organization_id: i64,
    pub thread_id: Uuid,
    pub message_id: Uuid,
    /// Its place in the thread.
    pub seq: i64,
    pub author_type: String,
    pub author_id: String,
    pub reply_to_id: Option<Uuid>,
    #[serde(default)]
    pub(crate) hint: Hint,
}

/// A message's body was changed. Hinted as `chat.message.edited`.
#[derive(Clone, Debug, Event, Queueable)]
#[event(broadcast, at_dispatch)]
pub struct MessageEdited {
    pub organization_id: i64,
    pub thread_id: Uuid,
    pub message_id: Uuid,
    /// The change's number in the thread.
    pub seq: i64,
    pub editor_type: String,
    pub editor_id: String,
    #[serde(default)]
    pub(crate) hint: Hint,
}

/// A message was deleted: its body, files and reactions are gone, and its row stays as a
/// tombstone. Hinted as `chat.message.deleted`.
#[derive(Clone, Debug, Event, Queueable)]
#[event(broadcast, at_dispatch)]
pub struct MessageDeleted {
    pub organization_id: i64,
    pub thread_id: Uuid,
    pub message_id: Uuid,
    /// The change's number in the thread.
    pub seq: i64,
    pub deleted_by_type: String,
    pub deleted_by_id: String,
    #[serde(default)]
    pub(crate) hint: Hint,
}

/// Someone reacted to a message. Hinted as `chat.reaction.added`, without the emoji.
#[derive(Clone, Debug, Event, Queueable)]
#[event(broadcast, at_dispatch)]
pub struct ReactionAdded {
    pub organization_id: i64,
    pub thread_id: Uuid,
    pub message_id: Uuid,
    /// The change's number in the thread.
    pub seq: i64,
    pub participant_type: String,
    pub participant_id: String,
    pub emoji: String,
    #[serde(default)]
    pub(crate) hint: Hint,
}

/// Someone took a reaction back. Hinted as `chat.reaction.removed`, without the emoji.
#[derive(Clone, Debug, Event, Queueable)]
#[event(broadcast, at_dispatch)]
pub struct ReactionRemoved {
    pub organization_id: i64,
    pub thread_id: Uuid,
    pub message_id: Uuid,
    /// The change's number in the thread.
    pub seq: i64,
    pub participant_type: String,
    pub participant_id: String,
    pub emoji: String,
    #[serde(default)]
    pub(crate) hint: Hint,
}

/// Someone's read cursor moved forward. Hinted as `chat.thread.read` with the thread's `seq`,
/// not who read it, so "seen" stays quiet.
#[derive(Clone, Debug, Event, Queueable)]
#[event(broadcast, at_dispatch)]
pub struct ThreadRead {
    pub organization_id: i64,
    pub thread_id: Uuid,
    pub participant_type: String,
    pub participant_id: String,
    /// The `seq` they've read up to.
    pub read_seq: i64,
    #[serde(default)]
    pub(crate) hint: Hint,
}
