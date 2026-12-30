#![forbid(unsafe_code)]

pub mod bridge;
pub mod db;
pub mod error;
pub mod models;
pub mod parser;

pub use bridge::{
    BRIDGE_ERR_DB_ERROR, BRIDGE_ERR_INTERNAL, BRIDGE_ERR_INVALID_JSON, BRIDGE_ERR_INVALID_REQUEST,
    BRIDGE_ERR_MESSAGE_TOO_LARGE, BRIDGE_ERR_RESPONSE_TOO_LARGE, BRIDGE_WAKEUP_ARG,
    BridgeDownloadPayload, BridgeInboxItem, BridgeInboxStatus, BridgeRequest, BridgeResponse,
    BridgeValidationError, DEFAULT_EXTENSION_ID, MAX_CLIENT_MESSAGE_BYTES, MAX_HOST_RESPONSE_BYTES,
    NATIVE_HOST_DESCRIPTION, NATIVE_HOST_NAME, default_extension_origin, is_valid_http_header_name,
    is_valid_http_header_value, resolve_data_dir_for_unix, resolve_data_dir_for_windows,
    resolve_default_data_dir, resolve_default_db_path,
};
pub use db::{Database, DbError};
pub use error::{
    EngineErrorClassification, UserErrorCode, classify_engine_error, is_sensitive_header_name,
    mask_header_pair, sanitize_command_for_log, sanitize_log_text, user_friendly_message,
};
pub use models::{
    AppSettings, DownloadHistoryEntry, DownloadJob, DownloadRoute, DownloadStatus, EnqueueRequest,
    InlineManifest, JobExecutionContext, ManifestKind, MediaFormat, MediaMeta, ProgressUpdate,
    SpeedLimit, SubtitleMode, ThemeMode, ToolId, ToolMetadata, ToolState, VideoQuality,
};
pub use parser::{
    MonotonicProgressTracker, ParsedProgress, ProgressSnapshot, decode_output_line,
    is_merging_status_line, parse_meta_line, parse_nm3u8dl_progress_line,
    parse_yt_dlp_progress_line, strip_ansi_codes,
};
