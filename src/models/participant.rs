use std::future::Future;

use laravel::db::{self, col};
use laravel::model::{Model, model};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde_json::Value;

use crate::Message;
use crate::models::thread::Threads;

/// Who someone is in a thread: their model's morph name, such as `user`, and its key as text, so
/// any key type fits.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Who {
    pub(crate) kind: String,
    pub(crate) id: String,
}

impl Who {
    pub(crate) fn of<M: Model>(model: &M) -> Self {
        Self {
            kind: M::META.morph.to_owned(),
            id: M::META.key.get(model).to_string(),
        }
    }

    pub(crate) fn is(&self, kind: &str, id: &str) -> bool {
        self.kind == kind && self.id == id
    }
}

/// A model that takes part in conversations, such as the application's user, a support agent or
/// a bot, with any key: `i64`, `u64`, `Uuid` or `String`. Implement it with an empty `impl`:
///
/// ```no_run
/// use laravel::model::model;
/// use laravel_chat::prelude::*;
///
/// #[model]
/// pub struct User {
///     pub id: u64,
///     pub name: String,
/// }
///
/// impl HasConversations for User {}
///
/// # async fn example(sam: User, alex: User) -> laravel::Result<()> {
/// let thread = Thread::create().by(&sam).members([&alex]).await?;
/// thread.send(&sam, "On my way").await?;
/// let inbox = alex.threads().limit(50).await?;
/// # Ok(()) }
/// ```
///
/// A thread knows its members by their model's morph name (`user`, or `#[model(morph = "..")]`)
/// and their key as text, so a `u64` user 42 is `("user", "42")` in its rows.
///
/// Override [`can_edit_message`](Self::can_edit_message) and
/// [`can_delete_message`](Self::can_delete_message) to let moderators edit or delete others'
/// messages: by default only a message's author may. Either way, only a member of the thread
/// edits or deletes in it.
pub trait HasConversations: Model {
    /// The threads it's a member of, the latest active first: await them, or narrow them, as
    /// a route does to find the thread it was asked for.
    ///
    /// ```no_run
    /// # async fn example(user: impl laravel_chat::HasConversations, id: laravel::str::Uuid) -> laravel::Result<()> {
    /// for thread in user.threads().limit(50).await? {
    ///     println!("{:?}: {} unread", thread.name, thread.unread_count(&user).await?);
    /// }
    /// let thread = user.threads().find_or_fail(id).await?;    // a 404 unless it's a member
    /// # Ok(()) }
    /// ```
    fn threads(&self) -> Threads {
        Threads::of(Who::of(self))
    }

    /// Whether it may edit `message`, a member of its thread. By default, when it wrote it.
    ///
    /// ```no_run
    /// use laravel::model::model;
    /// use laravel_chat::{HasConversations, Message};
    ///
    /// #[model]
    /// pub struct User {
    ///     pub id: i64,
    ///     pub moderator: bool,
    /// }
    ///
    /// impl HasConversations for User {
    ///     async fn can_delete_message(&self, message: &Message) -> laravel::Result<bool> {
    ///         Ok(self.moderator || message.is_by(self))
    ///     }
    /// }
    /// ```
    fn can_edit_message(
        &self,
        message: &Message,
    ) -> impl Future<Output = laravel::Result<bool>> + Send {
        let own = message.is_by(self);
        async move { Ok(own) }
    }

    /// Whether it may delete `message`, a member of its thread. By default, when it wrote it.
    fn can_delete_message(
        &self,
        message: &Message,
    ) -> impl Future<Output = laravel::Result<bool>> + Send {
        let own = message.is_by(self);
        async move { Ok(own) }
    }
}

/// A member of a thread, past or present, and how far they've read. A route may return
/// [`members()`](crate::Thread::members) as they are: `read_seq` isn't serialized, so no member
/// learns how far another has read; [`Message::seen`] and [`Message::seen_by`] say that.
///
/// ```no_run
/// # async fn example(thread: laravel_chat::Thread, alex: impl laravel_chat::HasConversations) -> laravel::Result<()> {
/// for member in thread.members().await? {
///     println!("{} {}", member.participant_type, member.participant_id);
/// }
/// let read_up_to = thread.member(&alex).await?.map(|me| me.read_seq);   // Alex's own, for Alex
/// # Ok(()) }
/// ```
///
/// It's a model so the package can query it: change members through
/// [`Thread`](crate::Thread), whose calls lock the thread and tell the members.
#[cfg_attr(
    feature = "organization",
    laravel_organization::belongs_to_organization
)]
#[model(table = "chat_participants")]
pub struct Participant {
    #[serde(skip)]
    pub id: i64,
    #[serde(skip)]
    #[default]
    pub organization_id: i64,
    pub thread_id: Uuid,
    /// The model's morph name, such as `user`.
    pub participant_type: String,
    /// The model's key, as text.
    pub participant_id: String,
    /// The `seq` of the last message they've read: not serialized.
    #[serde(skip)]
    #[default]
    pub read_seq: i64,
    pub joined_at: Timestamp,
    /// When they left or were removed, `None` while they're a member.
    pub left_at: Option<Timestamp>,
    #[serde(skip)]
    pub created_at: Timestamp,
    #[serde(skip)]
    pub updated_at: Timestamp,
}

impl Participant {
    /// Whether it's `model`.
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread, sam: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// let others: Vec<_> = thread.members().await?.into_iter().filter(|member| !member.is_model(&sam)).collect();
    /// # Ok(()) }
    /// ```
    pub fn is_model<M: Model>(&self, model: &M) -> bool {
        Who::of(model).is(&self.participant_type, &self.participant_id)
    }

    /// The model it is, when it's an `M`: `None` for another kind of model, or one that's gone.
    ///
    /// ```no_run
    /// # use laravel::model::model;
    /// # #[model] pub struct User { pub id: u64 }
    /// # async fn example(member: laravel_chat::Participant) -> laravel::Result<()> {
    /// let user: Option<User> = member.model::<User>().await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database can't be read.
    pub async fn model<M: Model>(&self) -> laravel::Result<Option<M>> {
        find(&self.participant_type, &self.participant_id).await
    }

    pub(crate) fn who(&self) -> Who {
        Who {
            kind: self.participant_type.clone(),
            id: self.participant_id.clone(),
        }
    }
}

/// The `M` that `kind` and `id` name, as a row names a participant.
pub(crate) async fn find<M: Model>(kind: &str, id: &str) -> laravel::Result<Option<M>> {
    if kind != M::META.morph {
        return Ok(None);
    }
    // A UUID or a string reads as it is, and a number as JSON...
    let Ok(key) = serde_json::from_value::<M::Key>(Value::String(id.to_owned()))
        .or_else(|_| serde_json::from_str::<M::Key>(id))
    else {
        return Ok(None);
    };
    // ponytail: the default connection's table, which is the model's unless it names another.
    let found = db::table(M::META.table)
        .filter(col(M::META.key.name()).eq(key))
        .first::<M>()
        .await?;
    // ...and only the model whose key is `id` as written, whatever the database's collation
    // matched.
    Ok(found.filter(|model| Who::of(model).id == id))
}
