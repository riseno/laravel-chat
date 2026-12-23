use laravel::config::Section;

/// The package's settings, read from the environment when the application starts:
///
/// | Variable | Default | What it sets |
/// | --- | --- | --- |
/// | `CHAT_DISK` | the default disk | The disk attachments are written to |
#[derive(Clone, Debug, Section)]
#[non_exhaustive]
pub struct ChatConfig {
    /// The disk attachments are written to, `None` for the default disk.
    #[env("CHAT_DISK")]
    pub disk: Option<String>,
}

impl ChatConfig {
    pub(crate) fn current() -> Self {
        laravel::config().section::<Self>().clone()
    }
}
