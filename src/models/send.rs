use std::future::{Future, IntoFuture};
use std::pin::Pin;

use laravel::db;
use laravel::model::{create, update};
use laravel::str::Uuid;

use crate::config::ChatConfig;
use crate::events::{Hint, MessageSent};
use crate::integrations::organization::{self, Sealer};
use crate::models::message::load;
use crate::models::participant::Who;
use crate::models::thread::{ATTEMPTS, lock, member_query, members_of, membership, next_seq};
use crate::{Attachment, Error, Message, MessageRow, Participant, PendingAttachment};

/// A message on its way, which [`Thread::send`](crate::Thread::send) returns: await it to send
/// it.
///
/// ```no_run
/// # use laravel_chat::{Attachment, Message, Thread, HasConversations};
/// # async fn example(thread: Thread, sam: impl HasConversations, earlier: Message, id: laravel::str::Uuid, photo: Vec<u8>) -> laravel::Result<()> {
/// let message = thread
///     .send(&sam, "Here's the one I meant")
///     .id(id)                                        // the client's, so a retry sends it once
///     .reply_to(&earlier)
///     .attach(Attachment::make("photo.jpg", "image/jpeg", photo))
///     .await?;
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
#[must_use = "a message is sent when it's awaited"]
pub struct PendingMessage {
    thread: Uuid,
    by: Who,
    body: String,
    id: Option<Uuid>,
    reply_to: Option<Uuid>,
    attachments: Vec<PendingAttachment>,
}

impl PendingMessage {
    pub(crate) fn new(thread: Uuid, by: Who, body: String) -> Self {
        Self {
            thread,
            by,
            body,
            id: None,
            reply_to: None,
            attachments: Vec::new(),
        }
    }

    /// Send it with the ID its client made, so sending it again, from a retry on any server,
    /// returns the same message instead of a second one. Without it, or with `None`, it gets a
    /// new UUIDv7.
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread, sam: impl laravel_chat::HasConversations, client_id: laravel::str::Uuid) -> laravel::Result<()> {
    /// let message = thread.send(&sam, "On my way").id(client_id).await?;
    /// # Ok(()) }
    /// ```
    pub fn id(mut self, id: impl Into<Option<Uuid>>) -> Self {
        self.id = id.into();
        self
    }

    /// Reply to `message`, a message of the same thread, or its ID; `None` replies to nothing.
    ///
    /// ```no_run
    /// # async fn example(thread: laravel_chat::Thread, alex: impl laravel_chat::HasConversations, question: laravel_chat::Message) -> laravel::Result<()> {
    /// thread.send(&alex, "Yes, 3 is fine").reply_to(&question).await?;
    /// # Ok(()) }
    /// ```
    pub fn reply_to(mut self, message: impl Into<Option<Uuid>>) -> Self {
        self.reply_to = message.into();
        self
    }

    /// Attach a file, such as a photo or a voice note; call it again for more.
    ///
    /// ```no_run
    /// # use laravel_chat::{Attachment, Thread, HasConversations};
    /// # async fn example(thread: Thread, sam: impl HasConversations, voice: Vec<u8>) -> laravel::Result<()> {
    /// thread
    ///     .send(&sam, "Transcript: running late")
    ///     .attach(Attachment::make("voice.m4a", "audio/mp4", voice).meta(serde_json::json!({ "duration_ms": 4200 })))
    ///     .await?;
    /// # Ok(()) }
    /// ```
    pub fn attach(mut self, attachment: PendingAttachment) -> Self {
        self.attachments.push(attachment);
        self
    }

    async fn send(self) -> laravel::Result<Message> {
        // Members only, before a retry is read back or a file written: the lock checks again...
        membership(self.thread, &self.by).await?;
        let id = self.id.unwrap_or_else(laravel::str::uuid7);
        if let Some(message) = self.sent_already(id).await? {
            return Ok(message);
        }
        if self.body.is_empty() && self.attachments.is_empty() {
            return Err(Error::EmptyMessage.into());
        }
        let sealer = Sealer::current().await?;
        // A message of files alone has no text...
        let body = (!self.body.is_empty())
            .then(|| sealer.seal(&self.body))
            .transpose()?;
        let names = self
            .attachments
            .iter()
            .map(|attachment| sealer.seal(&attachment.name))
            .collect::<laravel::Result<Vec<_>>>()?;

        // The files go first, outside the thread's lock, which they'd hold up...
        let disk = ChatConfig::current().disk;
        let mut files = Vec::with_capacity(self.attachments.len());
        for attachment in &self.attachments {
            let file = laravel::str::uuid7();
            let path = format!("chat/{}/{file}", self.thread);
            if let Err(error) =
                organization::put(disk.as_deref(), &path, attachment.contents.clone()).await
            {
                forget(&disk, &files).await;
                return Err(error);
            }
            files.push((file, path));
        }

        let sent = db::transaction_with_attempts(ATTEMPTS, async |_| {
            let thread = lock(self.thread).await?;
            membership(self.thread, &self.by).await?;
            // A retry that waited for the lock behind its first try...
            if MessageRow::in_organization()?
                .filter(MessageRow::id.eq(id))
                .exists()
                .await?
            {
                return Ok(None);
            }
            if let Some(reply) = self.reply_to {
                let here = MessageRow::in_organization()?
                    .filter(MessageRow::id.eq(reply) & MessageRow::thread_id.eq(self.thread))
                    .exists()
                    .await?;
                if !here {
                    return Err(Error::ReplyElsewhere { message: reply }.into());
                }
            }
            let seq = next_seq(&thread, true).await?;
            let row = create!(MessageRow {
                id,
                thread_id: self.thread,
                author_type: &self.by.kind,
                author_id: &self.by.id,
                seq,
                changed_seq: seq,
                reply_to_id: self.reply_to,
                body: body.clone(),
            })
            .await?;
            for (position, ((attachment, name), (file, path))) in
                self.attachments.iter().zip(&names).zip(&files).enumerate()
            {
                create!(Attachment {
                    id: *file,
                    message_id: id,
                    name,
                    content_type: &attachment.content_type,
                    size: i64::try_from(attachment.contents.len()).unwrap_or(i64::MAX),
                    disk: disk.clone(),
                    path,
                    meta: attachment.meta.clone(),
                    position: i32::try_from(position).unwrap_or(i32::MAX),
                    created_at: row.created_at,
                })
                .await?;
            }
            // Writing it, its author has read up to it...
            update!(member_query(self.thread, &self.by)?.filter(Participant::read_seq.lt(seq)) {
                read_seq: seq,
            })
            .await?;
            MessageSent {
                organization_id: row.organization_id,
                thread_id: self.thread,
                message_id: id,
                seq,
                author_type: self.by.kind.clone(),
                author_id: self.by.id.clone(),
                reply_to_id: self.reply_to,
                hint: Hint::to(&members_of(self.thread).await?, self.thread, seq, Some(id)).await?,
            }
            .dispatch()
            .await?;
            Ok(Some(row))
        })
        .await;

        if let Ok(Some(row)) = sent {
            return Ok(load(vec![row]).await?.remove(0));
        }
        forget(&disk, &files).await;
        match sent {
            // Sent already, by an earlier try on this server or another...
            Ok(_) => {}
            Err(error) if db::is_unique_violation(&error) => {}
            Err(error) => return Err(error),
        }
        self.sent_already(id)
            .await?
            .ok_or_else(|| Error::IdTaken { id }.into())
    }

    /// The message `id`, when this send sent it before: a retry. Another's is refused.
    async fn sent_already(&self, id: Uuid) -> laravel::Result<Option<Message>> {
        let Some(row) = MessageRow::in_organization()?
            .filter(MessageRow::id.eq(id))
            .first()
            .await?
        else {
            return Ok(None);
        };
        if row.thread_id != self.thread || !self.by.is(&row.author_type, &row.author_id) {
            return Err(Error::IdTaken { id }.into());
        }
        Ok(load(vec![row]).await?.pop())
    }
}

/// Deletes the files a try wrote, which no message names.
async fn forget(disk: &Option<String>, files: &[(Uuid, String)]) {
    for (_, path) in files {
        if let Err(error) = organization::delete(disk.as_deref(), path).await {
            laravel::report(error);
        }
    }
}

impl IntoFuture for PendingMessage {
    type Output = laravel::Result<Message>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.send())
    }
}
