#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("provider configuration error: {0}")]
    Config(String),
    #[error("provider HTTP error {status}: {body}")]
    Http { status: u16, body: String },
    #[error("provider transport error: {0}")]
    Transport(String),
    #[error("provider response parse error: {0}")]
    Parse(String),
    #[error("provider request timed out")]
    Timeout,
    #[error("provider stream error: {0}")]
    Stream(String),
}

pub type Result<T> = std::result::Result<T, ProviderError>;
