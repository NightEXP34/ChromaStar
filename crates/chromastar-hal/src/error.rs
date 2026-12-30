use thiserror::Error;

#[derive(Debug, Error)]
pub enum HalError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("board not verified for this machine: {0}")]
    BoardGated(String),

    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    #[error("protocol error: {0}")]
    Protocol(String),

    #[error("device not found: {0}")]
    DeviceNotFound(String),

    #[error("battery too low: {0}% (need {1}%)")]
    BatteryTooLow(u8, u8),

    #[error("nvram validation failed: {0}")]
    NvramValidation(String),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}