#![forbid(unsafe_code)]

pub mod error;
pub mod models;

pub use error::{UserErrorCode, user_friendly_message};
pub use models::{
    AppSettings, DownloadJob, DownloadStatus, MediaFormat, SpeedLimit, SubtitleMode, ThemeMode,
    ToolId, ToolMetadata, ToolState, VideoQuality,
};
