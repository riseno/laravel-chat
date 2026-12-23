use std::fmt;
use std::sync::Arc;

use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::http::Json;
use serde_json::json;

use crate::events::Channels;
use crate::{Error, Participant};

laravel::db::migrations!(pub(crate) fn migrations = "database/migrations");

/// Registers chat: the `chat_*` migrations, a JSON body for the package's [`Error`]s, and, with
/// [`broadcast`](Self::broadcast), hints on each member's private channel.
///
/// ```no_run
/// use laravel::Application;
/// use laravel_chat::ChatServiceProvider;
///
/// let app = Application::configure().with_providers(|providers| {
///     providers.add(ChatServiceProvider::new().broadcast());
/// });
/// # let _ = app;
/// ```
#[derive(Clone, Default)]
pub struct ChatServiceProvider {
    broadcast: Option<Channels>,
}

impl fmt::Debug for ChatServiceProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ChatServiceProvider")
            .field("broadcast", &self.broadcast.is_some())
            .finish()
    }
}

impl ChatServiceProvider {
    /// The provider, with broadcasting off: events still go to listeners.
    ///
    /// ```
    /// let provider = laravel_chat::ChatServiceProvider::new();
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Broadcast each event as a hint on every member's private channel, named after the
    /// member's model and key, as `user.42`: authorize `private-user.{id}` for that user alone.
    ///
    /// ```
    /// let provider = laravel_chat::ChatServiceProvider::new().broadcast();
    /// ```
    #[must_use]
    pub fn broadcast(self) -> Self {
        self.broadcast_to(|member| format!("{}.{}", member.participant_type, member.participant_id))
    }

    /// Broadcast each event as a hint on the private channel `channel` names for each member,
    /// without the `private-` prefix.
    ///
    /// ```
    /// let provider = laravel_chat::ChatServiceProvider::new()
    ///     .broadcast_to(|member| format!("App.Models.User.{}", member.participant_id));
    /// ```
    #[must_use]
    pub fn broadcast_to(
        mut self,
        channel: impl Fn(&Participant) -> String + Send + Sync + 'static,
    ) -> Self {
        self.broadcast = Some(Arc::new(channel));
        self
    }
}

/// What the provider was given, for the package's code to read.
#[derive(Clone)]
pub(crate) struct Settings {
    pub(crate) broadcast: Option<Channels>,
}

impl ServiceProvider for ChatServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.migrations().add(migrations());
        app.instance(Settings {
            broadcast: self.broadcast.clone(),
        });
        // The short message and the code for a client, the hint for the developer alone...
        app.errors().render(|error: &Error, request, status| {
            if !request.expects_json() {
                return None;
            }
            let mut body = json!({ "message": error.to_string(), "code": error.code() });
            if laravel::config().app.debug {
                body["hint"] = json!(error.hint());
            }
            Some((status, Json(body)))
        });
    }
}
