#![forbid(unsafe_code)]

pub mod cli;
pub mod framing;
pub mod host;
pub mod registry;
pub mod wakeup;

pub use cli::{CliAction, CliError, normalize_extension_id, parse_cli_args, usage_text};
pub use framing::{
    FramingError, read_frame, read_frame_with_limit, write_frame, write_response,
    write_response_with_size_fallback,
};
pub use host::{handle_raw_message, handle_request, run_native_host_loop};
pub use registry::{
    BrowserRegistrationEntry, MANIFEST_FILE_NAME, ManifestValidation, NativeHostManifest,
    RegistrationReport, RegistrationStatus, RegistryError, UNIX_BROWSER_DIRS,
    UNIX_EXTRA_BROWSER_DIRS, UnregisterReport, WINDOWS_BROWSER_REGISTRY_KEYS,
    atomic_rename_with_retry, copy_executable_atomic, ensure_persistent_bridge_binary_in_dir,
    is_ephemeral_mount_path, is_registered, is_registered_in_unix_config_root,
    normalize_manifest_binary_path, register, register_for_binary,
    register_for_binary_with_persistent_dir, register_in_unix_config_root,
    register_in_unix_config_root_with_persistent_dir, registration_status,
    registration_status_in_unix_config_root, resolve_default_persistent_bin_dir,
    strip_windows_verbatim_prefix, unregister, unregister_in_unix_config_root,
    validate_manifest_file, write_file_atomic,
};
pub use wakeup::{
    APP_BINARY_POINTER_FILE, AppWaker, ENV_APP_BINARY, SystemAppWaker,
    WIN_CREATE_BREAKAWAY_FROM_JOB, WIN_CREATE_NEW_PROCESS_GROUP, WIN_DETACHED_PROCESS,
    discover_app_binary, discover_app_binary_from_bridge_exe, record_persistent_app_binary,
    spawn_detached_wakeup, spawn_detached_with_args, windows_wakeup_creation_flags,
};
