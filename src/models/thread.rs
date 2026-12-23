use std::future::{Future, IntoFuture};
use std::pin::Pin;

use laravel::db;
use laravel::model::{Model, create, update};
use laravel::pagination::Paginator;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::Serialize;
use serde_json::{Value, json};

use crate::events::{Hint, MemberAdded, MemberRemoved, ThreadCreated, ThreadRead, ThreadUpdated};
use crate::integrations::organization::{Sealer, organization};
use crate::models::participant::Who;
use crate::{
    Error, HasConversations, Message, MessageRow, Messages, Participant, PendingMessage, ThreadRow,
};

/// How many times a transaction that locks a thread is tried, should the database make it a
/// deadlock's victim.
pub(crate) const ATTEMPTS: u32 = 5;

/// A conversation with its own members, such as a support ticket, a team channel or a family's
/// chat. Every change to it takes the next number of its `seq`, so a client that saw `seq` 12
/// catches up with [`messages().since(12)`](Messages::since).
///
/// ```no_run
/// use laravel_chat::prelude::*;
///
/// # async fn example(sam: impl HasConversations, alex: impl HasConversations) -> laravel::Result<()> {
/// let thread = Thread::create().name("Parents").by(&sam).members([&alex]).await?;
/// thread.send(&sam, "Pick-up at 3?").await?;
/// let messages = thread.messages().latest().limit(50).get().await?;
/// # Ok(()) }
/// ```
///
/// With the `organization` feature, a thread belongs to the organization that was current when
/// it was made, and the package's calls find only the current organization's.
#[derive(Clone, Debug, Serialize)]
#[non_exhaustive]
pub struct Thread {
    pub id: Uuid,
    #[serde(skip)]
    pub organization_id: i64,
    pub name: Option<String>,
    /// The application's own details, such as what it's about, `{}` for none.
    pub meta: Value,
    /// The number of its latest change when this was read.
    pub seq: i64,
    pub created_by_type: Option<String>,
    pub created_by_id: Option<String>,
    /// When its last message was sent, or when it was made.
    pub active_at: Timestamp,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Thread {
    /// The thread of `row`, its name opened.
    fn opened(row: ThreadRow, sealer: &Sealer) -> laravel::Result<Self> {
        Ok(Self {
            id: row.id,
            organization_id: row.organization_id,
            name: row
                .name
                .as_deref()
                .map(|name| sealer.open(name))
                .transpose()?,
            meta: row.meta,
            seq: row.seq,
            created_by_type: row.created_by_type,
            created_by_id: row.created_by_id,
            active_at: row.active_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
        })
    }

    /// Start making a thread: give it members, and await it.
    ///
    /// ```no_run
    /// # use laravel_chat::{Thread, HasConversations};
    /// # async fn example<U: HasConversations>(sam: U, alex: U) -> laravel::Result<()> {
    /// let thread = Thread::create().members([&sam, &alex]).await?;
    /// # Ok(()) }
    /// ```
    pub fn create() -> PendingThread {
        PendingThread {
            id: None,
            name: None,
            meta: json!({}),
            by: None,
            members: Vec::new(),
        }
    }

    /// The thread with the ID `id` in the current organization, whoever asks: for jobs and admin
    /// screens. A route finds it through its user, with
    /// [`user.threads().find_or_fail(id)`](Threads::find_or_fail), so anyone else gets a `404`.
    ///
    /// ```no_run
    /// # async fn example(id: laravel::str::Uuid) -> laravel::Result<()> {
    /// let thread = laravel_chat::Thread::find_in_organization(id).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database can't be read, and with the `organization` feature, when no
    /// organization is current.
    pub async fn find_in_organization(id: Uuid) -> laravel::Result<Option<Self>> {
        let rows = ThreadRow::in_organization()?
            .filter(ThreadRow::id.eq(id))
            .get()
            .await?;
        Ok(open(rows).await?.pop())
    }

    /// Start a message from `by`, a member: await it to send it.
    ///
    /// ```no_run
    /// # use laravel_chat::{Thread, HasConversations};
    /// # async fn example(thread: Thread, sam: impl HasConversations) -> laravel::Result<()> {
    /// let message = thread.send(&sam, "On my way").await?;
    /// # Ok(()) }
    /// ```
    pub fn send<M: HasConversations>(&self, by: &M, body: impl Into<String>) -> PendingMessage {
        PendingMessage::new(self.id, Who::of(by), body.into())
    }

    /// Its messages, oldest first, deleted ones as tombstones: narrow them with
    /// [`since`](Messages::since), [`before`](Messages::before) and [`limit`](Messages::limit).
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread) -> laravel::Result<()> {
    /// let changed = thread.messages().since(12).get().await?;
    /// # Ok(()) }
    /// ```
    pub fn messages(&self) -> Messages {
        Messages::of(self.id)
    }

    /// Its message with the ID `id`.
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread, id: laravel::str::Uuid) -> laravel::Result<()> {
    /// let message = thread.message(id).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database can't be read.
    pub async fn message(&self, id: Uuid) -> laravel::Result<Option<Message>> {
        Message::find_in_organization(id)
            .await
            .map(|message| message.filter(|message| message.thread_id == self.id))
    }

    /// Its latest message, a tombstone if it was deleted.
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread) -> laravel::Result<()> {
    /// let preview = thread.last_message().await?.and_then(|message| message.body);
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database can't be read.
    pub async fn last_message(&self) -> laravel::Result<Option<Message>> {
        Ok(self.messages().latest().limit(1).get().await?.pop())
    }

    /// Its members now, in the order they joined.
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread) -> laravel::Result<()> {
    /// let members = thread.members().await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database can't be read.
    pub async fn members(&self) -> laravel::Result<Vec<Participant>> {
        members_of(self.id).await
    }

    /// `model`'s membership, while it's a member.
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread, alex: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// let read_up_to = thread.member(&alex).await?.map(|member| member.read_seq);
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database can't be read.
    pub async fn member<M: Model>(&self, model: &M) -> laravel::Result<Option<Participant>> {
        member_of(self.id, &Who::of(model)).await
    }

    /// Whether `model` is a member now.
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread, alex: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// if !thread.has_member(&alex).await? {
    ///     return Err(laravel::abort(404));
    /// }
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database can't be read.
    pub async fn has_member<M: Model>(&self, model: &M) -> laravel::Result<bool> {
        Ok(self.member(model).await?.is_some())
    }

    /// Add `model` to the members, or bring it back; a member already is one. It starts caught up:
    /// the messages sent before aren't unread for it, and it counts among those who've read them.
    /// [`with_history_unread`](PendingMember::with_history_unread) leaves them unread.
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread, rose: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// thread.add_member(&rose).await?;
    /// # Ok(()) }
    /// ```
    pub fn add_member<M: HasConversations>(&self, model: &M) -> PendingMember {
        PendingMember {
            thread: self.id,
            who: Who::of(model),
            history_unread: false,
        }
    }

    /// Take `model` out of the members. Its messages stay, and it may be added again.
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread, rose: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// thread.remove_member(&rose).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::ThreadNotFound`], and the database's.
    pub async fn remove_member<M: HasConversations>(&self, model: &M) -> laravel::Result<()> {
        let who = Who::of(model);
        db::transaction_with_attempts(ATTEMPTS, async |_| {
            let thread = lock(self.id).await?;
            let Some(mut member) = member_of(self.id, &who).await? else {
                return Ok(());
            };
            let now: Timestamp = laravel::now().into();
            update!(Participant::in_organization()?.filter(Participant::id.eq(member.id)) {
                left_at: now,
            })
            .await?;
            member.left_at = Some(now);
            let mut told = members_of(self.id).await?;
            told.push(member);
            MemberRemoved {
                organization_id: thread.organization_id,
                thread_id: self.id,
                participant_type: who.kind.clone(),
                participant_id: who.id.clone(),
                hint: Hint::to(&told, self.id, thread.seq, None).await?,
            }
            .dispatch()
            .await
        })
        .await
    }

    /// Rename it, as `by`, a member. The name is sealed, as bodies are. Hinted as
    /// `chat.thread.updated`.
    ///
    /// ```no_run
    /// # async fn example(mut thread: laravel_chat::Thread, sam: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// thread.rename(&sam, "Parents only").await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::NotAMember`], [`Error::ThreadNotFound`], and the database's.
    pub async fn rename<M: HasConversations>(
        &mut self,
        by: &M,
        name: impl Into<String>,
    ) -> laravel::Result<()> {
        let name = Sealer::current().await?.seal(&name.into())?;
        self.update(&Who::of(by), Some(&name), None).await
    }

    /// Replace its `meta`, the application's own details, as `by`, a member. Stored as given, never
    /// sealed. Hinted as `chat.thread.updated`.
    ///
    /// ```no_run
    /// # async fn example(mut thread: laravel_chat::Thread, sam: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// thread.update_meta(&sam, serde_json::json!({ "kind": "private" })).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::NotAMember`], [`Error::ThreadNotFound`], and the database's.
    pub async fn update_meta<M: HasConversations>(
        &mut self,
        by: &M,
        meta: Value,
    ) -> laravel::Result<()> {
        self.update(&Who::of(by), None, Some(&meta)).await
    }

    /// Writes its sealed name or its meta, for `who`, a member, and reads it back. Like a
    /// membership change, it takes the lock but no `seq`: no message changed.
    async fn update(
        &mut self,
        who: &Who,
        name: Option<&str>,
        meta: Option<&Value>,
    ) -> laravel::Result<()> {
        db::transaction_with_attempts(ATTEMPTS, async |_| {
            let thread = lock(self.id).await?;
            membership(self.id, who).await?;
            let query = ThreadRow::in_organization()?.filter(ThreadRow::id.eq(self.id));
            if let Some(name) = name {
                update!(query.clone() { name: name }).await?;
            }
            if let Some(meta) = meta {
                update!(query { meta: meta.clone() }).await?;
            }
            ThreadUpdated {
                organization_id: thread.organization_id,
                thread_id: self.id,
                updated_by_type: who.kind.clone(),
                updated_by_id: who.id.clone(),
                hint: Hint::to(&members_of(self.id).await?, self.id, thread.seq, None).await?,
            }
            .dispatch()
            .await
        })
        .await?;
        *self = Self::find_in_organization(self.id)
            .await?
            .ok_or(Error::ThreadNotFound { thread: self.id })?;
        Ok(())
    }

    /// Move `by`'s read cursor to `up_to`, a message's `seq`: forward only, and no further than
    /// the thread's latest. Reading takes no `seq` of its own, so it changes nothing others catch
    /// up on.
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread, alex: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// let latest = thread.messages().latest().limit(1).get().await?;
    /// if let Some(message) = latest.first() {
    ///     thread.mark_read(&alex, message.seq).await?;
    /// }
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::NotAMember`], [`Error::ThreadNotFound`], and the database's.
    pub async fn mark_read<M: HasConversations>(&self, by: &M, up_to: i64) -> laravel::Result<()> {
        let who = Who::of(by);
        let seq: i64 = ThreadRow::in_organization()?
            .filter(ThreadRow::id.eq(self.id))
            .value(ThreadRow::seq)
            .await?
            .ok_or(Error::ThreadNotFound { thread: self.id })?;
        let up_to = up_to.min(seq);
        let moved = update!(member_query(self.id, &who)?.filter(Participant::read_seq.lt(up_to)) {
            read_seq: up_to,
        })
        .await?;
        if moved == 0 {
            if member_of(self.id, &who).await?.is_none() {
                return Err(not_a_member(self.id, &who));
            }
            return Ok(());
        }
        let members = members_of(self.id).await?;
        ThreadRead {
            organization_id: organization()?,
            thread_id: self.id,
            participant_type: who.kind,
            participant_id: who.id,
            read_seq: up_to,
            hint: Hint::to(&members, self.id, seq, None).await?,
        }
        .dispatch()
        .await
    }

    /// How many messages `by` hasn't read: others' messages after its read cursor, not
    /// deleted. `0` for someone who isn't a member.
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread, alex: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// let badge = thread.unread_count(&alex).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the database can't be read.
    pub async fn unread_count<M: Model>(&self, by: &M) -> laravel::Result<u64> {
        let who = Who::of(by);
        let Some(member) = member_of(self.id, &who).await? else {
            return Ok(0);
        };
        MessageRow::in_organization()?
            .filter(
                MessageRow::thread_id.eq(self.id)
                    & MessageRow::seq.gt(member.read_seq)
                    & MessageRow::deleted_at.is_null()
                    & !(MessageRow::author_type.eq(who.kind.as_str())
                        & MessageRow::author_id.eq(who.id.as_str())),
            )
            .count()
            .await
    }
}

/// A participant's threads, which [`HasConversations::threads`] returns: the latest active
/// first, those it has left or was taken out of left out. Await it for all of them, or narrow
/// it; a route starts from [`find_or_fail`](Self::find_or_fail).
///
/// ```no_run
/// # async fn example(alex: impl laravel_chat::HasConversations, id: laravel::str::Uuid) -> laravel::Result<()> {
/// let inbox = alex.threads().limit(50).await?;
/// let thread = alex.threads().find_or_fail(id).await?;   // a 404 unless Alex is a member
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
#[must_use = "threads are read when they're awaited"]
pub struct Threads {
    who: Who,
    limit: Option<u64>,
}

impl Threads {
    pub(crate) fn of(who: Who) -> Self {
        Self { who, limit: None }
    }

    /// At most `count` of them.
    ///
    /// ```no_run
    /// # async fn example(alex: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// let inbox = alex.threads().limit(50).await?;
    /// # Ok(()) }
    /// ```
    pub fn limit(mut self, count: u64) -> Self {
        self.limit = Some(count);
        self
    }

    /// The thread `id`, while the participant is a member of it.
    ///
    /// ```no_run
    /// # async fn example(alex: impl laravel_chat::HasConversations, id: laravel::str::Uuid) -> laravel::Result<()> {
    /// let thread = alex.threads().find(id).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// As [`get`](Self::get)'s.
    pub async fn find(self, id: Uuid) -> laravel::Result<Option<Thread>> {
        let rows = self.query()?.filter(ThreadRow::id.eq(id)).get().await?;
        Ok(open(rows).await?.pop())
    }

    /// The thread `id`, or [`Error::ThreadNotFound`], a `404`, unless the participant is a
    /// member of it now: where a route starts, so someone outside the thread, or taken out of it,
    /// reads nothing of it.
    ///
    /// ```no_run
    /// # use laravel_chat::prelude::*;
    /// # async fn example(alex: impl HasConversations, id: laravel::str::Uuid, seq: i64) -> laravel::Result<()> {
    /// let thread = alex.threads().find_or_fail(id).await?;
    /// let changed = thread.messages().since(seq).limit(100).get().await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// [`Error::ThreadNotFound`], and [`get`](Self::get)'s.
    pub async fn find_or_fail(self, id: Uuid) -> laravel::Result<Thread> {
        self.find(id)
            .await?
            .ok_or_else(|| Error::ThreadNotFound { thread: id }.into())
    }

    /// A page of `per_page` threads, from the request's `page` parameter.
    ///
    /// ```no_run
    /// # async fn example(alex: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// let page = alex.threads().paginate(25).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// As [`get`](Self::get)'s.
    pub async fn paginate(self, per_page: u64) -> laravel::Result<Paginator<Thread>> {
        let page = self.query()?.paginate(per_page).await?;
        let (total, current) = (page.total(), page.current_page());
        let threads = open(page.into_items()).await?;
        Ok(Paginator::new(threads, total, per_page, current))
    }

    /// The threads.
    ///
    /// # Errors
    ///
    /// When the database can't be read, and with the `organization` feature, when no
    /// organization is current.
    pub async fn get(self) -> laravel::Result<Vec<Thread>> {
        let mut query = self.query()?;
        if let Some(limit) = self.limit {
            query = query.limit(limit);
        }
        open(query.get().await?).await
    }

    fn query(&self) -> laravel::Result<db::Builder<ThreadRow>> {
        let threads = Participant::in_organization()?
            .filter(
                Participant::participant_type.eq(self.who.kind.as_str())
                    & Participant::participant_id.eq(self.who.id.as_str())
                    & Participant::left_at.is_null(),
            )
            .select_column(Participant::thread_id);
        Ok(ThreadRow::in_organization()?
            .filter(ThreadRow::id.is_in(threads))
            .order_by(ThreadRow::active_at.desc())
            .order_by(ThreadRow::id.desc()))
    }
}

impl IntoFuture for Threads {
    type Output = laravel::Result<Vec<Thread>>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.get())
    }
}

/// A thread on its way, which [`Thread::create`] returns: await it to make it.
#[derive(Clone, Debug)]
#[must_use = "a thread is made when it's awaited"]
pub struct PendingThread {
    id: Option<Uuid>,
    name: Option<String>,
    meta: Value,
    by: Option<Who>,
    members: Vec<Who>,
}

impl PendingThread {
    /// Make it with the ID a client made, so a retry gets the same thread instead of a second
    /// one. Without it, or with `None`, the thread gets a new UUIDv7. Name its creator with
    /// [`by`](Self::by): without one, the ID returns whichever thread was made with it and no
    /// creator.
    ///
    /// ```
    /// # let client_id: Option<laravel::str::Uuid> = Some(laravel::str::uuid7());
    /// let thread = laravel_chat::Thread::create().id(client_id);   // a form's optional `id`
    /// ```
    pub fn id(mut self, id: impl Into<Option<Uuid>>) -> Self {
        self.id = id.into();
        self
    }

    /// Its name, such as `Parents`, sealed as message bodies are.
    ///
    /// ```
    /// let thread = laravel_chat::Thread::create().name("Parents");
    /// ```
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Details of the application's own, such as the order a support thread is about. They're
    /// stored as given, never sealed.
    ///
    /// ```
    /// let thread = laravel_chat::Thread::create().meta(serde_json::json!({ "order": 1001 }));
    /// ```
    pub fn meta(mut self, meta: Value) -> Self {
        self.meta = meta;
        self
    }

    /// Who's making it: kept as its creator, and a member.
    ///
    /// ```no_run
    /// # async fn example(sam: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// let thread = laravel_chat::Thread::create().by(&sam).await?;
    /// # Ok(()) }
    /// ```
    pub fn by<M: HasConversations>(mut self, creator: &M) -> Self {
        self.by = Some(Who::of(creator));
        self
    }

    /// Add `members`, models of one type; call it again for another.
    ///
    /// ```no_run
    /// # async fn example<U: laravel_chat::HasConversations>(sam: U, alex: U) -> laravel::Result<()> {
    /// let thread = laravel_chat::Thread::create().members([&sam, &alex]).await?;
    /// # Ok(()) }
    /// ```
    pub fn members<'a, M: HasConversations + 'a>(
        mut self,
        members: impl IntoIterator<Item = &'a M>,
    ) -> Self {
        self.members.extend(members.into_iter().map(Who::of));
        self
    }

    /// Add `member`.
    ///
    /// ```no_run
    /// # async fn example(sam: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// let thread = laravel_chat::Thread::create().member(&sam).await?;
    /// # Ok(()) }
    /// ```
    pub fn member<M: HasConversations>(mut self, member: &M) -> Self {
        self.members.push(Who::of(member));
        self
    }

    async fn make(self) -> laravel::Result<Thread> {
        organization()?;
        let id = self.id.unwrap_or_else(laravel::str::uuid7);
        if let Some(thread) = self.made_already(id).await? {
            return Ok(thread);
        }
        let sealer = Sealer::current().await?;
        let name = self
            .name
            .as_deref()
            .map(|name| sealer.seal(name))
            .transpose()?;
        let mut members: Vec<&Who> = self.by.iter().chain(&self.members).collect();
        let mut seen = std::collections::HashSet::new();
        members.retain(|who| seen.insert(*who));

        let made = db::transaction(async |_| {
            let now: Timestamp = laravel::now().into();
            let row = create!(ThreadRow {
                id,
                name: name.clone(),
                meta: self.meta.clone(),
                created_by_type: self.by.as_ref().map(|by| by.kind.clone()),
                created_by_id: self.by.as_ref().map(|by| by.id.clone()),
                active_at: now,
            })
            .await?;
            let mut participants = Vec::with_capacity(members.len());
            for who in &members {
                participants.push(
                    create!(Participant {
                        thread_id: id,
                        participant_type: &who.kind,
                        participant_id: &who.id,
                        joined_at: now,
                    })
                    .await?,
                );
            }
            ThreadCreated {
                organization_id: row.organization_id,
                thread_id: id,
                hint: Hint::to(&participants, id, row.seq, None).await?,
            }
            .dispatch()
            .await?;
            Thread::opened(row, &sealer)
        })
        .await;
        match made {
            // Another server made it first, from the same client's retry, or it's someone
            // else's ID...
            Err(error) if db::is_unique_violation(&error) => self
                .made_already(id)
                .await?
                .ok_or_else(|| Error::IdTaken { id }.into()),
            made => made,
        }
    }

    /// The thread `id`, when this create made it before: a retry. Another's is refused.
    async fn made_already(&self, id: Uuid) -> laravel::Result<Option<Thread>> {
        let Some(thread) = Thread::find_in_organization(id).await? else {
            return Ok(None);
        };
        let by = self.by.as_ref();
        if thread.created_by_type.as_deref() == by.map(|by| by.kind.as_str())
            && thread.created_by_id.as_deref() == by.map(|by| by.id.as_str())
        {
            Ok(Some(thread))
        } else {
            Err(Error::IdTaken { id }.into())
        }
    }
}

impl IntoFuture for PendingThread {
    type Output = laravel::Result<Thread>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.make())
    }
}

/// A member on its way into a thread, which [`Thread::add_member`] returns: await it to add them.
/// Awaiting it fails with [`Error::ThreadNotFound`], and the database's errors.
#[derive(Clone, Debug)]
#[must_use = "a member is added when it's awaited"]
pub struct PendingMember {
    thread: Uuid,
    who: Who,
    history_unread: bool,
}

impl PendingMember {
    /// Leave the messages sent before it joined unread, as they'd be for a member from the
    /// start: a new member's read cursor starts at `0`, and one brought back keeps the cursor it
    /// left with.
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread, kim: impl laravel_chat::HasConversations) -> laravel::Result<()> {
    /// thread.add_member(&kim).with_history_unread().await?;
    /// # Ok(()) }
    /// ```
    pub fn with_history_unread(mut self) -> Self {
        self.history_unread = true;
        self
    }

    async fn add(self) -> laravel::Result<()> {
        let who = &self.who;
        db::transaction_with_attempts(ATTEMPTS, async |_| {
            let thread = lock(self.thread).await?;
            let now: Timestamp = laravel::now().into();
            // Caught up, unless the history stays unread...
            let read_seq = |kept: i64| {
                if self.history_unread {
                    kept
                } else {
                    thread.seq
                }
            };
            match find_participant(self.thread, who).await? {
                Some(member) if member.left_at.is_none() => return Ok(()),
                Some(member) => {
                    update!(Participant::in_organization()?.filter(Participant::id.eq(member.id)) {
                        left_at: None::<Timestamp>,
                        joined_at: now,
                        read_seq: read_seq(member.read_seq),
                    })
                    .await?;
                }
                None => {
                    create!(Participant {
                        thread_id: self.thread,
                        participant_type: &who.kind,
                        participant_id: &who.id,
                        read_seq: read_seq(0),
                        joined_at: now,
                    })
                    .await?;
                }
            }
            let members = members_of(self.thread).await?;
            MemberAdded {
                organization_id: thread.organization_id,
                thread_id: self.thread,
                participant_type: who.kind.clone(),
                participant_id: who.id.clone(),
                hint: Hint::to(&members, self.thread, thread.seq, None).await?,
            }
            .dispatch()
            .await
        })
        .await
    }
}

impl IntoFuture for PendingMember {
    type Output = laravel::Result<()>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.add())
    }
}

/// The thread's row, locked for the rest of the transaction: every change to a thread takes the
/// lock, so its changes are numbered one at a time, whichever server makes them.
pub(crate) async fn lock(thread: Uuid) -> laravel::Result<ThreadRow> {
    ThreadRow::in_organization()?
        .filter(ThreadRow::id.eq(thread))
        .lock_for_update()
        .first()
        .await?
        .ok_or_else(|| Error::ThreadNotFound { thread }.into())
}

/// Takes the locked thread's next `seq`, and marks it active when a message was sent.
pub(crate) async fn next_seq(thread: &ThreadRow, sent: bool) -> laravel::Result<i64> {
    let seq = thread.seq + 1;
    let query = ThreadRow::in_organization()?.filter(ThreadRow::id.eq(thread.id));
    if sent {
        update!(query {
            seq: seq,
            active_at: laravel::now()
        })
        .await?;
    } else {
        update!(query { seq: seq }).await?;
    }
    Ok(seq)
}

/// The thread's members now, in the order they joined.
pub(crate) async fn members_of(thread: Uuid) -> laravel::Result<Vec<Participant>> {
    Participant::in_organization()?
        .filter(Participant::thread_id.eq(thread) & Participant::left_at.is_null())
        .order_by(Participant::joined_at)
        .order_by(Participant::id)
        .get()
        .await
}

/// `who`'s membership of the thread, while it's a member.
pub(crate) async fn member_of(thread: Uuid, who: &Who) -> laravel::Result<Option<Participant>> {
    member_query(thread, who)?.first().await
}

/// `who`'s membership of the thread, or why it has none: [`Error::ThreadNotFound`] or
/// [`Error::NotAMember`].
pub(crate) async fn membership(thread: Uuid, who: &Who) -> laravel::Result<Participant> {
    if let Some(member) = member_of(thread, who).await? {
        return Ok(member);
    }
    let here = ThreadRow::in_organization()?
        .filter(ThreadRow::id.eq(thread))
        .exists()
        .await?;
    Err(if here {
        not_a_member(thread, who)
    } else {
        Error::ThreadNotFound { thread }.into()
    })
}

/// The threads of `rows`, their names opened.
async fn open(rows: Vec<ThreadRow>) -> laravel::Result<Vec<Thread>> {
    let sealer = Sealer::current().await?;
    rows.into_iter()
        .map(|row| Thread::opened(row, &sealer))
        .collect()
}

/// `who`'s row of the thread, current or past.
async fn find_participant(thread: Uuid, who: &Who) -> laravel::Result<Option<Participant>> {
    Participant::in_organization()?
        .filter(
            Participant::thread_id.eq(thread)
                & Participant::participant_type.eq(who.kind.as_str())
                & Participant::participant_id.eq(who.id.as_str()),
        )
        .first()
        .await
}

pub(crate) fn member_query(thread: Uuid, who: &Who) -> laravel::Result<db::Builder<Participant>> {
    Ok(Participant::in_organization()?.filter(
        Participant::thread_id.eq(thread)
            & Participant::participant_type.eq(who.kind.as_str())
            & Participant::participant_id.eq(who.id.as_str())
            & Participant::left_at.is_null(),
    ))
}

pub(crate) fn not_a_member(thread: Uuid, who: &Who) -> laravel::Error {
    Error::NotAMember {
        thread,
        participant: format!("{} {}", who.kind, who.id),
    }
    .into()
}
