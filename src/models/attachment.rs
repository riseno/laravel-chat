use laravel::http::{Download, UploadedFile};
use laravel::model::model;
use laravel::storage::Bytes;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde_json::{Value, json};

use crate::integrations::organization;

/// A file sent with a message, such as a photo or a voice note. Its bytes are on `CHAT_DISK`,
/// sealed with the organization's key under the `organization` feature: a route returns them
/// with [`download`](Self::download), and [`contents`](Self::contents) reads them.
///
/// ```no_run
/// # async fn example(message: laravel_chat::Message) -> laravel::Result<()> {
/// for attachment in &message.attachments {
///     let bytes = attachment.contents().await?;
///     println!("{} ({}, {} bytes)", attachment.name, attachment.content_type, bytes.len());
/// }
/// # Ok(()) }
/// ```
///
/// It's a model so the package can query it: a file goes with [`Message::delete`](crate::Message::delete),
/// which takes it off the disk and tells the members, where a row deleted directly leaves both.
#[cfg_attr(
    feature = "organization",
    laravel_organization::belongs_to_organization
)]
#[model(table = "chat_attachments")]
pub struct Attachment {
    pub id: Uuid,
    #[serde(skip)]
    #[default]
    pub organization_id: i64,
    pub message_id: Uuid,
    /// The name it was sent with, for showing; never a path. Sealed as message bodies are.
    pub name: String,
    pub content_type: String,
    /// Its size in bytes, as sent.
    pub size: i64,
    #[serde(skip)]
    pub disk: Option<String>,
    #[serde(skip)]
    pub path: String,
    /// The application's own details, such as a voice note's length, `{}` for none. Stored as
    /// given, never sealed: keep text that's private in the message's body.
    pub meta: Value,
    #[serde(skip)]
    pub position: i32,
    pub created_at: Timestamp,
}

impl Attachment {
    /// A file to [`attach`](crate::PendingMessage::attach) to a message.
    ///
    /// ```no_run
    /// # use laravel_chat::{Attachment, Thread, HasConversations};
    /// # async fn example(thread: Thread, sam: impl HasConversations, photo: Vec<u8>) -> laravel::Result<()> {
    /// thread.send(&sam, "The view").attach(Attachment::make("view.jpg", "image/jpeg", photo)).await?;
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn make(
        name: impl Into<String>,
        content_type: impl Into<String>,
        contents: impl Into<Vec<u8>>,
    ) -> PendingAttachment {
        PendingAttachment {
            name: name.into(),
            content_type: content_type.into(),
            contents: contents.into(),
            meta: json!({}),
        }
    }

    /// An uploaded file to attach, with its name on the user's device and the type its bytes
    /// show, `application/octet-stream` when they show none: `text/html` for a page, which
    /// [`download`](Attachment::download) never serves as one. Validate the upload first, as its
    /// size and type.
    ///
    /// ```no_run
    /// # use laravel_chat::{Attachment, Thread, HasConversations};
    /// # async fn example(thread: Thread, sam: impl HasConversations, photo: laravel::http::UploadedFile) -> laravel::Result<()> {
    /// thread.send(&sam, "").attach(Attachment::upload(&photo).await?).await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// When the upload's temporary file can't be read.
    pub async fn upload(file: &UploadedFile) -> laravel::Result<PendingAttachment> {
        Ok(Self::make(
            file.client_name(),
            file.content_type().unwrap_or("application/octet-stream"),
            file.bytes().await?,
        ))
    }

    /// Its bytes, opened, as a download for a route of yours to return: under the name it was
    /// sent with, as the type it was sent as only for an image, audio or a video, else as
    /// `application/octet-stream`, and with `Content-Disposition: attachment` and
    /// `X-Content-Type-Options: nosniff`, so a browser never runs an HTML or SVG file as one of
    /// your pages. An `<img>` or `<audio>` still shows it.
    ///
    /// ```no_run
    /// use laravel::http::Download;
    /// use laravel::str::Uuid;
    /// use laravel_chat::prelude::*;
    ///
    /// async fn show(user: impl HasConversations, thread: Uuid, message: Uuid, file: usize) -> laravel::Result<Download> {
    ///     let thread = user.threads().find_or_fail(thread).await?;   // a 404 unless a member
    ///     let message = thread.message(message).await?.ok_or_else(|| laravel::abort(404))?;
    ///     message.attachments.get(file).ok_or_else(|| laravel::abort(404))?.download().await
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// As [`contents`](Self::contents)'.
    pub async fn download(&self) -> laravel::Result<Download> {
        let kind = self.content_type.to_ascii_lowercase();
        let shown = ["image/", "audio/", "video/"]
            .iter()
            .any(|shown| kind.starts_with(shown))
            && !kind.contains("xml");
        Ok(Download::new(self.name.clone(), self.contents().await?)
            .content_type(if shown {
                self.content_type.as_str()
            } else {
                "application/octet-stream"
            })
            .with_header("x-content-type-options", "nosniff"))
    }

    /// Its bytes, opened.
    ///
    /// ```no_run
    /// # async fn example(attachment: laravel_chat::Attachment) -> laravel::Result<()> {
    /// let photo = attachment.contents().await?;
    /// # Ok(()) }
    /// ```
    ///
    /// # Errors
    ///
    /// The disk's, such as a missing file, and with the `organization` feature, when no
    /// organization is current or the file doesn't open with its key.
    pub async fn contents(&self) -> laravel::Result<Bytes> {
        organization::get(self.disk.as_deref(), &self.path, self.size.unsigned_abs()).await
    }
}

/// A file on its way to a message, which [`Attachment::make`] and [`Attachment::upload`] return.
#[derive(Clone, Debug)]
pub struct PendingAttachment {
    pub(crate) name: String,
    pub(crate) content_type: String,
    pub(crate) contents: Vec<u8>,
    pub(crate) meta: Value,
}

impl PendingAttachment {
    /// Details of the application's own, such as a voice note's length. They're stored as given,
    /// never sealed.
    ///
    /// ```
    /// use laravel_chat::Attachment;
    /// use serde_json::json;
    ///
    /// let voice = Attachment::make("voice.m4a", "audio/mp4", vec![0; 16]).meta(json!({ "duration_ms": 4200 }));
    /// ```
    #[must_use]
    pub fn meta(mut self, meta: Value) -> Self {
        self.meta = meta;
        self
    }
}
