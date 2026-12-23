use std::collections::HashMap;

use laravel::db;
use laravel::model::{Model, create, update};
use laravel::pagination::Paginator;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::Serialize;

use crate::events::{Hint, MessageDeleted, MessageEdited, ReactionAdded, ReactionRemoved};
use crate::integrations::organization::{self, Sealer};
use crate::models::participant::{self, Who};
use crate::models::thread::{ATTEMPTS, lock, members_of, membership, next_seq};
use crate::{Attachment, Error, HasConversations, MessageRow, Participant, Reaction};

/// How many different reactions one member may leave on one message.
const REACTIONS: u64 = 20;

/// A message in a thread, its body opened. A deleted one is a tombstone: no body, files or
/// reactions, and `deleted_at` set, so replies to it and clients catching up still know it.
///
/// ```no_run
/// # use laravel_chat::{Message, HasConversations};
/// # async fn example(mut message: Message, sam: impl HasConversations, alex: impl HasConversations) -> laravel::Result<()> {
/// message.react(&alex, "👍").await?;
/// message.edit(&sam, "On my way, 5 minutes").await?;
/// let seen = message.seen().await?;      // every other member has read it
/// message.delete(&sam).await?;
/// # Ok(()) }
/// ```
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct Message {
    /// The UUID its client made, or a new UUIDv7.
    pub id: Uuid,
    pub thread_id: Uuid,
    /// The author's model's morph name, such as `user`.
    pub author_type: String,
    /// The author's key, as text.
    pub author_id: String,
    /// Its place in the thread, taken when it was sent.
    pub seq: i64,
    /// The number of its latest change: sent, edited, deleted, or a reaction.
    pub changed_seq: i64,
    pub reply_to_id: Option<Uuid>,
    /// Its text, `None` for files alone and once deleted.
    pub body: Option<String>,
    pub attachments: Vec<Attachment>,
    pub reactions: Vec<Reaction>,
    pub edited_at: Option<Timestamp>,
    pub deleted_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// So [`reply_to`](crate::PendingMessage::reply_to) takes a message as well as an ID.
impl From<&Message> for Option<Uuid> {
    fn from(message: &Message) -> Self {
        Some(message.id)
    }
}

impl Message {
    /// The message with the ID `id` in the current organization, whoever asks: for jobs, such as a
    /// queued listener that loads the message its event names. A route reads it through its
    /// thread, with [`thread.message(id)`](crate::Thread::message).
    ///
    /// ```no_run
    /// # async fn example(id: laravel::str::Uuid) -> laravel::Result<()> {
    /// let message = laravel_chat::Message::find_in_organization(id).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database can't be read, and with the `organization` feature, when no
    /// organization is current or a body doesn't open with its key.
    pub async fn find_in_organization(id: Uuid) -> laravel::Result<Option<Self>> {
        let rows = MessageRow::in_organization()?
            .filter(MessageRow::id.eq(id))
            .get()
            .await?;
        Ok(load(rows).await?.pop())
    }

    /// Whether `model` wrote it.
    ///
    /// ```no_run
    /// # fn example(message: laravel_chat::Message, sam: impl laravel_chat::HasConversations) {
    /// let mine = message.is_by(&sam);
    /// # }
    /// ```
    pub fn is_by<M: Model>(&self, model: &M) -> bool {
        Who::of(model).is(&self.author_type, &self.author_id)
    }

    /// Whether it was deleted.
    #[must_use]
    pub fn is_deleted(&self) -> bool {
        self.deleted_at.is_some()
    }

    /// Its author, when it's an `M`.
    ///
    /// ```no_run
    /// # use laravel::model::model;
    /// # #[model] pub struct User { pub id: u64, pub name: String }
    /// # async fn example(message: laravel_chat::Message) -> laravel::Result<()> {
    /// let name = message.author::<User>().await?.map(|user| user.name);
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database can't be read.
    pub async fn author<M: Model>(&self) -> laravel::Result<Option<M>> {
        participant::find(&self.author_type, &self.author_id).await
    }

    /// Change its body, when `by` is a member of its thread and
    /// [`HasConversations::can_edit_message`] lets it: by default, its author. It keeps its place
    /// and files, and `edited_at` says when. An empty body, on a message with files, is `None`.
    ///
    /// ```no_run
    /// # async fn example(mut message: laravel_chat::Message, sam: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// message.edit(&sam, "On my way, 5 minutes").await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::NotAMember`], [`Error::NotAllowed`], [`Error::MessageDeleted`],
    /// [`Error::EmptyMessage`] for no body and no files, and the database's.
    pub async fn edit<M: HasConversations>(
        &mut self,
        by: &M,
        body: impl Into<String>,
    ) -> laravel::Result<()> {
        let body = body.into();
        let who = Who::of(by);
        membership(self.thread_id, &who).await?;
        self.allowed(by, "edit", by.can_edit_message(self).await?)?;
        if body.is_empty() && self.attachments.is_empty() {
            return Err(Error::EmptyMessage.into());
        }
        let sealer = Sealer::current().await?;
        let sealed = (!body.is_empty()).then(|| sealer.seal(&body)).transpose()?;
        db::transaction_with_attempts(ATTEMPTS, async |_| {
            let (thread, row) = self.locked(&who).await?;
            if row.deleted_at.is_some() {
                return Err(Error::MessageDeleted { message: self.id }.into());
            }
            let seq = next_seq(&thread, false).await?;
            update!(self.row()? {
                body: sealed.clone(),
                edited_at: laravel::now(),
                changed_seq: seq,
            })
            .await?;
            MessageEdited {
                organization_id: thread.organization_id,
                thread_id: self.thread_id,
                message_id: self.id,
                seq,
                editor_type: who.kind.clone(),
                editor_id: who.id.clone(),
                hint: self.hint(seq).await?,
            }
            .dispatch()
            .await
        })
        .await?;
        self.reload().await
    }

    /// Delete it for everyone, when `by` is a member of its thread and
    /// [`HasConversations::can_delete_message`] lets it: by default, its author. Its body, files
    /// and reactions go, and it stays as a tombstone. Deleting a deleted message does nothing.
    ///
    /// ```no_run
    /// # async fn example(mut message: laravel_chat::Message, sam: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// message.delete(&sam).await?;
    /// assert!(message.is_deleted());
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::NotAMember`], [`Error::NotAllowed`], the disk's, and the database's.
    pub async fn delete<M: HasConversations>(&mut self, by: &M) -> laravel::Result<()> {
        if self.is_deleted() {
            return Ok(());
        }
        let who = Who::of(by);
        membership(self.thread_id, &who).await?;
        self.allowed(by, "delete", by.can_delete_message(self).await?)?;
        // The files go first: should what follows fail, deleting again finishes the job, where
        // the other way round could leave files no row names...
        let files = Attachment::in_organization()?
            .filter(Attachment::message_id.eq(self.id))
            .get()
            .await?;
        for file in &files {
            organization::delete(file.disk.as_deref(), &file.path).await?;
        }
        db::transaction_with_attempts(ATTEMPTS, async |_| {
            let (thread, row) = self.locked(&who).await?;
            if row.deleted_at.is_some() {
                return Ok(());
            }
            let seq = next_seq(&thread, false).await?;
            update!(self.row()? {
                body: None::<String>,
                deleted_at: laravel::now(),
                changed_seq: seq,
            })
            .await?;
            Attachment::in_organization()?
                .filter(Attachment::message_id.eq(self.id))
                .delete()
                .await?;
            Reaction::in_organization()?
                .filter(Reaction::message_id.eq(self.id))
                .delete()
                .await?;
            MessageDeleted {
                organization_id: thread.organization_id,
                thread_id: self.thread_id,
                message_id: self.id,
                seq,
                deleted_by_type: who.kind.clone(),
                deleted_by_id: who.id.clone(),
                hint: self.hint(seq).await?,
            }
            .dispatch()
            .await
        })
        .await?;
        self.reload().await
    }

    /// React with `emoji`, as `by`, a member. Reacting twice with the same emoji is one
    /// reaction, and a member leaves at most 20 different ones on a message.
    ///
    /// ```no_run
    /// # async fn example(mut message: laravel_chat::Message, alex: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// message.react(&alex, "👍").await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::InvalidReaction`], [`Error::TooManyReactions`], [`Error::NotAMember`],
    /// [`Error::MessageDeleted`], and the database's.
    pub async fn react<M: HasConversations>(&mut self, by: &M, emoji: &str) -> laravel::Result<()> {
        self.reaction(by, emoji, true).await
    }

    /// Take back `by`'s `emoji` reaction, if it has one.
    ///
    /// ```no_run
    /// # async fn example(mut message: laravel_chat::Message, alex: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// message.unreact(&alex, "👍").await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::InvalidReaction`], [`Error::NotAMember`], [`Error::MessageDeleted`], and the
    /// database's.
    pub async fn unreact<M: HasConversations>(
        &mut self,
        by: &M,
        emoji: &str,
    ) -> laravel::Result<()> {
        self.reaction(by, emoji, false).await
    }

    async fn reaction<M: HasConversations>(
        &mut self,
        by: &M,
        emoji: &str,
        add: bool,
    ) -> laravel::Result<()> {
        if emoji.is_empty() || emoji.len() > 64 {
            return Err(Error::InvalidReaction {
                length: emoji.len(),
            }
            .into());
        }
        let who = Who::of(by);
        db::transaction_with_attempts(ATTEMPTS, async |_| {
            let (thread, row) = self.locked(&who).await?;
            if row.deleted_at.is_some() {
                return Err(Error::MessageDeleted { message: self.id }.into());
            }
            let all_mine = Reaction::in_organization()?.filter(
                Reaction::message_id.eq(self.id)
                    & Reaction::participant_type.eq(who.kind.as_str())
                    & Reaction::participant_id.eq(who.id.as_str()),
            );
            let mine = all_mine.clone().filter(Reaction::emoji.eq(emoji));
            if mine.clone().exists().await? == add {
                return Ok(());
            }
            // Every read of the message loads its reactions, so a member can't pile them up...
            if add && all_mine.count().await? >= REACTIONS {
                return Err(Error::TooManyReactions.into());
            }
            let seq = next_seq(&thread, false).await?;
            if add {
                create!(Reaction {
                    message_id: self.id,
                    participant_type: &who.kind,
                    participant_id: &who.id,
                    emoji,
                    created_at: laravel::now(),
                })
                .await?;
            } else {
                mine.delete().await?;
            }
            update!(self.row()? { changed_seq: seq }).await?;
            let hint = self.hint(seq).await?;
            let (organization_id, thread_id, message_id) =
                (thread.organization_id, self.thread_id, self.id);
            let (participant_type, participant_id, emoji) =
                (who.kind.clone(), who.id.clone(), emoji.to_owned());
            if add {
                ReactionAdded {
                    organization_id,
                    thread_id,
                    message_id,
                    seq,
                    participant_type,
                    participant_id,
                    emoji,
                    hint,
                }
                .dispatch()
                .await
            } else {
                ReactionRemoved {
                    organization_id,
                    thread_id,
                    message_id,
                    seq,
                    participant_type,
                    participant_id,
                    emoji,
                    hint,
                }
                .dispatch()
                .await
            }
        })
        .await?;
        self.reload().await
    }

    /// The members, but its author, who have read it.
    ///
    /// ```no_run
    /// # async fn example(message: laravel_chat::Message) -> laravel::Result<()> {
    /// let readers = message.seen_by().await?.len();
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database can't be read.
    pub async fn seen_by(&self) -> laravel::Result<Vec<Participant>> {
        Ok(self
            .others()
            .await?
            .into_iter()
            .filter(|member| member.read_seq >= self.seq)
            .collect())
    }

    /// Whether every member but its author has read it: a quiet "seen" that never says who.
    /// `false` while it's the only member.
    ///
    /// ```no_run
    /// # async fn example(message: laravel_chat::Message) -> laravel::Result<()> {
    /// let line = if message.seen().await? { "Seen" } else { "Sent" };
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database can't be read.
    pub async fn seen(&self) -> laravel::Result<bool> {
        let others = self.others().await?;
        Ok(!others.is_empty() && others.iter().all(|member| member.read_seq >= self.seq))
    }

    async fn others(&self) -> laravel::Result<Vec<Participant>> {
        Ok(members_of(self.thread_id)
            .await?
            .into_iter()
            .filter(|member| !member.who().is(&self.author_type, &self.author_id))
            .collect())
    }

    fn allowed<M: Model>(
        &self,
        by: &M,
        action: &'static str,
        allowed: bool,
    ) -> laravel::Result<()> {
        if allowed {
            return Ok(());
        }
        let who = Who::of(by);
        Err(Error::NotAllowed {
            action,
            message: self.id,
            participant: format!("{} {}", who.kind, who.id),
        }
        .into())
    }

    /// The hint of its change as of `seq`, for the thread's members.
    async fn hint(&self, seq: i64) -> laravel::Result<Hint> {
        Hint::to(
            &members_of(self.thread_id).await?,
            self.thread_id,
            seq,
            Some(self.id),
        )
        .await
    }

    fn row(&self) -> laravel::Result<db::Builder<MessageRow>> {
        Ok(MessageRow::in_organization()?.filter(MessageRow::id.eq(self.id)))
    }

    /// The thread, locked, and the message's row as it is under the lock, for `who`, a member.
    async fn locked(&self, who: &Who) -> laravel::Result<(crate::ThreadRow, MessageRow)> {
        let thread = lock(self.thread_id).await?;
        membership(self.thread_id, who).await?;
        let row = self
            .row()?
            .first()
            .await?
            .ok_or(Error::MessageNotFound { message: self.id })?;
        Ok((thread, row))
    }

    async fn reload(&mut self) -> laravel::Result<()> {
        *self = Self::find_in_organization(self.id)
            .await?
            .ok_or(Error::MessageNotFound { message: self.id })?;
        Ok(())
    }
}

/// A thread's messages, which [`Thread::messages`](crate::Thread::messages) returns: oldest
/// first, deleted ones as tombstones.
///
/// ```no_run
/// # async fn example(thread: laravel_chat::Thread) -> laravel::Result<()> {
/// let page = thread.messages().latest().limit(50).get().await?;          // the newest 50
/// let older = thread.messages().before(page[49].seq).limit(50).get().await?; // the 50 before
/// let changed = thread.messages().since(120).get().await?;              // catching up from seq 120
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
#[must_use = "messages are read when `get` or `paginate` is awaited"]
pub struct Messages {
    thread: Uuid,
    since: Option<i64>,
    before: Option<i64>,
    latest: bool,
    limit: Option<u64>,
}

impl Messages {
    pub(crate) fn of(thread: Uuid) -> Self {
        Self {
            thread,
            since: None,
            before: None,
            latest: false,
            limit: None,
        }
    }

    /// The messages that changed after `seq`: sent, edited, deleted or reacted to, in the order
    /// they changed. A client keeps the largest `changed_seq` it has seen, or the thread's
    /// `seq`, and asks again from it.
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread) -> laravel::Result<()> {
    /// let changed = thread.messages().since(120).limit(100).get().await?;
    /// # Ok(()) }
    /// ```
    pub fn since(mut self, seq: i64) -> Self {
        self.since = Some(seq);
        self
    }

    /// The messages before `seq`, newest first, for scrolling back.
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread) -> laravel::Result<()> {
    /// let older = thread.messages().before(120).limit(50).get().await?;
    /// # Ok(()) }
    /// ```
    pub fn before(mut self, seq: i64) -> Self {
        self.before = Some(seq);
        self.latest = true;
        self
    }

    /// Newest first.
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread) -> laravel::Result<()> {
    /// let newest = thread.messages().latest().limit(50).get().await?;
    /// # Ok(()) }
    /// ```
    pub fn latest(mut self) -> Self {
        self.latest = true;
        self
    }

    /// At most `count` of them.
    pub fn limit(mut self, count: u64) -> Self {
        self.limit = Some(count);
        self
    }

    /// The messages.
    ///
    /// # Errors
    ///
    /// When the database can't be read, and with the `organization` feature, when no
    /// organization is current or a body doesn't open with its key.
    pub async fn get(self) -> laravel::Result<Vec<Message>> {
        let mut query = self.query()?;
        if let Some(limit) = self.limit {
            query = query.limit(limit);
        }
        load(query.get().await?).await
    }

    /// A page of `per_page` messages, from the request's `page` parameter, for an inbox or an
    /// admin screen; chat clients scroll with [`before`](Self::before).
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread) -> laravel::Result<()> {
    /// let page = thread.messages().latest().paginate(25).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// As [`get`](Self::get)'s.
    pub async fn paginate(self, per_page: u64) -> laravel::Result<Paginator<Message>> {
        let page = self.query()?.paginate(per_page).await?;
        let (total, current) = (page.total(), page.current_page());
        let messages = load(page.into_items()).await?;
        Ok(Paginator::new(messages, total, per_page, current))
    }

    fn query(&self) -> laravel::Result<db::Builder<MessageRow>> {
        let mut query =
            MessageRow::in_organization()?.filter(MessageRow::thread_id.eq(self.thread));
        if let Some(seq) = self.since {
            return Ok(query
                .filter(MessageRow::changed_seq.gt(seq))
                .order_by(MessageRow::changed_seq));
        }
        if let Some(seq) = self.before {
            query = query.filter(MessageRow::seq.lt(seq));
        }
        Ok(if self.latest {
            query.order_by(MessageRow::seq.desc())
        } else {
            query.order_by(MessageRow::seq)
        })
    }
}

/// The messages of `rows`, in their order, with their files and reactions, bodies opened.
pub(crate) async fn load(rows: Vec<MessageRow>) -> laravel::Result<Vec<Message>> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let sealer = Sealer::current().await?;
    let ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
    let mut attachments: HashMap<Uuid, Vec<Attachment>> = HashMap::new();
    for mut attachment in Attachment::in_organization()?
        .filter(Attachment::message_id.is_in(ids.clone()))
        .order_by(Attachment::position)
        .get()
        .await?
    {
        attachment.name = sealer.open(&attachment.name)?;
        attachments
            .entry(attachment.message_id)
            .or_default()
            .push(attachment);
    }
    let mut reactions: HashMap<Uuid, Vec<Reaction>> = HashMap::new();
    for reaction in Reaction::in_organization()?
        .filter(Reaction::message_id.is_in(ids))
        .order_by(Reaction::id)
        .get()
        .await?
    {
        reactions
            .entry(reaction.message_id)
            .or_default()
            .push(reaction);
    }
    rows.into_iter()
        .map(|row| {
            Ok(Message {
                body: row
                    .body
                    .as_deref()
                    .map(|body| sealer.open(body))
                    .transpose()?,
                attachments: attachments.remove(&row.id).unwrap_or_default(),
                reactions: reactions.remove(&row.id).unwrap_or_default(),
                id: row.id,
                thread_id: row.thread_id,
                author_type: row.author_type,
                author_id: row.author_id,
                seq: row.seq,
                changed_seq: row.changed_seq,
                reply_to_id: row.reply_to_id,
                edited_at: row.edited_at,
                deleted_at: row.deleted_at,
                created_at: row.created_at,
                updated_at: row.updated_at,
            })
        })
        .collect()
}
