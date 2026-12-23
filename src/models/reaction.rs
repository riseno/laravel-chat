use laravel::model::{Model, model};
use laravel::str::Uuid;
use laravel::time::Timestamp;

use crate::models::participant::Who;

/// Someone's reaction to a message, such as `👍`: one per person, message and emoji.
///
/// ```no_run
/// # async fn example(message: laravel_chat::Message) {
/// for reaction in &message.reactions {
///     println!("{} {} reacted {}", reaction.participant_type, reaction.participant_id, reaction.emoji);
/// }
/// # }
/// ```
///
/// It's a model so the package can query it: change reactions with
/// [`Message::react`](crate::Message::react) and [`Message::unreact`](crate::Message::unreact),
/// which lock the thread and number the change.
#[cfg_attr(
    feature = "organization",
    laravel_organization::belongs_to_organization
)]
#[model(table = "chat_reactions")]
pub struct Reaction {
    #[serde(skip)]
    pub id: i64,
    #[serde(skip)]
    #[default]
    pub organization_id: i64,
    pub message_id: Uuid,
    pub participant_type: String,
    pub participant_id: String,
    pub emoji: String,
    pub created_at: Timestamp,
}

impl Reaction {
    /// Whether `model` reacted.
    ///
    /// ```no_run
    /// # async fn example(message: laravel_chat::Message, alex: impl laravel_chat::HasConversations) {
    /// let mine = message.reactions.iter().any(|reaction| reaction.is_by(&alex) && reaction.emoji == "👍");
    /// # }
    /// ```
    pub fn is_by<M: Model>(&self, model: &M) -> bool {
        Who::of(model).is(&self.participant_type, &self.participant_id)
    }
}
