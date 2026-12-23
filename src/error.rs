use laravel::errors::Status;
use laravel::str::Uuid;

/// Why a chat call was refused. Its `Display` is a short message a client may see, such as
/// `Thread not found`; [`code`](Self::code) is a stable name to match on, and
/// [`hint`](Self::hint) says what to do next, for the developer.
///
/// The package's async calls return a `laravel::Error` that carries it, so a handler that
/// returns it with `?` answers its status: `403` for someone who isn't a member or may not edit,
/// `404` for a thread or message that isn't there, `409` for an ID that's taken or a message
/// that's deleted, and `422` for a message that can't be sent. A JSON request gets
/// `{"message": "Thread not found", "code": "chat.thread_not_found"}`, and the hint as `"hint"`
/// while `APP_DEBUG` is on. [`Error::from_laravel`] gets it back to match on:
///
/// ```no_run
/// use laravel_chat::prelude::*;
///
/// # async fn example(thread: Thread, sam: impl HasConversations) -> laravel::Result<()> {
/// match thread.send(&sam, "Hello").await {
///     Ok(message) => { /* show it */ }
///     Err(error) if matches!(Error::from_laravel(&error), Some(Error::NotAMember { .. })) => { /* ask to join */ }
///     Err(error) => return Err(error),
/// }
/// # Ok(()) }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Status)]
#[non_exhaustive]
pub enum Error {
    /// No thread has the ID in the current organization, or none that the participant is a member
    /// of now, when it was looked up through [`HasConversations::threads`](crate::HasConversations::threads).
    #[error("Thread not found")]
    #[status(404)]
    ThreadNotFound { thread: Uuid },

    /// No message has the ID in the current organization.
    #[error("Message not found")]
    #[status(404)]
    MessageNotFound { message: Uuid },

    /// Sending, editing, deleting, reacting, reading or changing the thread needs a member of it.
    #[error("Not a member of this thread")]
    #[status(403)]
    NotAMember { thread: Uuid, participant: String },

    /// The participant may not edit or delete the message: by default, only its author may.
    #[error("You may not {action} this message")]
    #[status(403)]
    NotAllowed {
        action: &'static str,
        message: Uuid,
        participant: String,
    },

    /// A client's ID names a thread or message that someone else made, or that's in another
    /// thread. Nothing changed.
    #[error("This ID is taken")]
    #[status(409)]
    IdTaken { id: Uuid },

    /// The message was deleted, so it can't be edited or reacted to.
    #[error("This message was deleted")]
    #[status(409)]
    MessageDeleted { message: Uuid },

    /// A message needs a body or an attachment.
    #[error("A message needs text or a file")]
    #[status(422)]
    EmptyMessage,

    /// A reaction is 1 to 64 bytes, such as an emoji or a short name.
    #[error("A reaction is 1 to 64 bytes")]
    #[status(422)]
    InvalidReaction { length: usize },

    /// A member left as many different reactions on the message as one may.
    #[error("Too many reactions on this message")]
    #[status(422)]
    TooManyReactions,

    /// A reply names a message that isn't in the thread.
    #[error("The message replied to isn't in this thread")]
    #[status(422)]
    ReplyElsewhere { message: Uuid },
}

impl Error {
    /// The package's error inside a `laravel::Error`, as the async calls return it.
    ///
    /// ```
    /// use laravel_chat::Error;
    ///
    /// let error: laravel::Error = Error::EmptyMessage.into();
    ///
    /// assert_eq!(Error::from_laravel(&error), Some(&Error::EmptyMessage));
    /// ```
    #[must_use]
    pub fn from_laravel(error: &laravel::Error) -> Option<&Self> {
        error.downcast_ref::<Self>()
    }

    /// A stable name for clients to match on, such as `chat.thread_not_found`.
    ///
    /// ```
    /// assert_eq!(laravel_chat::Error::EmptyMessage.code(), "chat.empty_message");
    /// ```
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::ThreadNotFound { .. } => "chat.thread_not_found",
            Self::MessageNotFound { .. } => "chat.message_not_found",
            Self::NotAMember { .. } => "chat.not_a_member",
            Self::NotAllowed { .. } => "chat.not_allowed",
            Self::IdTaken { .. } => "chat.id_taken",
            Self::MessageDeleted { .. } => "chat.message_deleted",
            Self::EmptyMessage => "chat.empty_message",
            Self::InvalidReaction { .. } => "chat.invalid_reaction",
            Self::TooManyReactions => "chat.too_many_reactions",
            Self::ReplyElsewhere { .. } => "chat.reply_elsewhere",
        }
    }

    /// What went wrong and what to do next, for the developer: never in a response while
    /// `APP_DEBUG` is off, as it names keys and the package's calls.
    ///
    /// ```
    /// let hint = laravel_chat::Error::EmptyMessage.hint();
    ///
    /// assert!(hint.contains(".attach(Attachment::make(..))"));
    /// ```
    #[must_use]
    pub fn hint(&self) -> String {
        match self {
            Self::ThreadNotFound { thread } => format!(
                "No thread {thread} is in reach: it isn't in the current organization, or, found through participant.threads(), the participant isn't a member of it now"
            ),
            Self::MessageNotFound { message } => {
                format!("No message {message} is in the current organization")
            }
            Self::NotAMember {
                thread,
                participant,
            } => format!(
                "{participant} isn't a member of thread {thread}: add them with thread.add_member(..) first"
            ),
            Self::NotAllowed {
                action,
                message,
                participant,
            } => format!(
                "{participant} may not {action} message {message}: only its author may, unless HasConversations::can_{action}_message says otherwise"
            ),
            Self::IdTaken { id } => format!(
                "The ID {id} is taken by another thread or message: a client makes a new UUID for each one, and sends the same one only to retry it"
            ),
            Self::MessageDeleted { message } => {
                format!("Message {message} was deleted, so it can't change")
            }
            Self::EmptyMessage => "A message needs a body or an attachment: send text, or .attach(Attachment::make(..))".to_owned(),
            Self::InvalidReaction { length } => format!(
                "A reaction is 1 to 64 bytes, such as \"👍\" or \"thumbsup\", not {length}"
            ),
            Self::TooManyReactions => "A member leaves at most 20 different reactions on a message: take one back with message.unreact(..) first".to_owned(),
            Self::ReplyElsewhere { message } => format!(
                "Message {message} isn't in this thread, so a message there can't reply to it"
            ),
        }
    }
}
