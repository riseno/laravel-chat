use laravel::errors::Status;
use laravel::str::Uuid;

/// Why a chat call was refused. Its `Display` is for the developer and says what to do next.
///
/// The package's async calls return a `laravel::Error` that carries it, so a handler that
/// returns it with `?` answers its status: `403` for someone who isn't a member or may not edit,
/// `404` for a thread or message that isn't there, `409` for an ID that's taken or a message
/// that's deleted, and `422` for a message that can't be sent. [`Error::from_laravel`] gets it
/// back to match on:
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
    /// No thread has the ID in the current organization.
    #[error(
        "No thread {thread} is in the current organization: check the ID, or create it with Thread::create()"
    )]
    #[status(404)]
    ThreadNotFound { thread: Uuid },

    /// No message has the ID in the current organization.
    #[error("No message {message} is in the current organization")]
    #[status(404)]
    MessageNotFound { message: Uuid },

    /// Sending, editing, deleting, reacting or reading needs a member of the thread.
    #[error(
        "{participant} isn't a member of thread {thread}: add them with thread.add_member(..) first"
    )]
    #[status(403)]
    NotAMember { thread: Uuid, participant: String },

    /// The participant may not edit or delete the message: by default, only its author may.
    #[error(
        "{participant} may not {action} message {message}: only its author may, unless HasConversations::can_{action}_message says otherwise"
    )]
    #[status(403)]
    NotAllowed {
        action: &'static str,
        message: Uuid,
        participant: String,
    },

    /// A client's ID names a thread or message that someone else made, or that's in another
    /// thread. Nothing changed.
    #[error(
        "The ID {id} is taken by another thread or message: a client makes a new UUID for each one, and sends the same one only to retry it"
    )]
    #[status(409)]
    IdTaken { id: Uuid },

    /// The message was deleted, so it can't be edited or reacted to.
    #[error("Message {message} was deleted, so it can't change")]
    #[status(409)]
    MessageDeleted { message: Uuid },

    /// A message needs a body or an attachment.
    #[error("A message needs a body or an attachment: send text, or .attach(Attachment::make(..))")]
    #[status(422)]
    EmptyMessage,

    /// A reaction is 1 to 64 bytes, such as an emoji or a short name.
    #[error("A reaction is 1 to 64 bytes, such as \"👍\" or \"thumbsup\", not {length}")]
    #[status(422)]
    InvalidReaction { length: usize },

    /// A member left as many different reactions on the message as one may.
    #[error(
        "A member leaves at most 20 different reactions on a message: take one back with message.unreact(..) first"
    )]
    #[status(422)]
    TooManyReactions,

    /// A reply names a message that isn't in the thread.
    #[error("Message {message} isn't in this thread, so a message there can't reply to it")]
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
}
