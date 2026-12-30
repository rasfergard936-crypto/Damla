#![forbid(unsafe_code)]

use thiserror::Error;

/// `damla-bridge` komut satırı eylemi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliAction {
    /// Tarayıcı Native Messaging standart G/Ç döngüsü (argümansız veya yalnızca Chrome argümanları).
    RunNativeHost,
    /// Native Messaging manifest/kayıt defteri kurulumu (`--register <ID>` veya `--register-extension <ID>`).
    Register { extension_id: Option<String> },
    /// Native Messaging kayıtlarını temizleme (`--unregister`).
    Unregister,
    /// Kayıt ve ikili varlık durumunu JSON olarak yazdırma (`--status`).
    Status,
    /// Yardım metnini yazdırma (`--help`, `-h`).
    Help,
    /// Sürüm bilgisini yazdırma (`--version`, `-V`).
    Version,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CliError {
    #[error("bilinmeyen argüman: {0}")]
    UnknownArgument(String),
    #[error("{flag} bayrağı için eklenti kimliği gerekli")]
    MissingExtensionId { flag: String },
    #[error("geçersiz eklenti kimliği: {0}")]
    InvalidExtensionId(String),
    #[error("çakışan veya fazla argüman: {0}")]
    UnexpectedExtraArgument(String),
}

/// Kullanıcıya veya betiklere gösterilecek yardım metni.
pub fn usage_text() -> &'static str {
    "Damla Tarayıcı Köprüsü (Native Messaging Host)\n\
\n\
Kullanım:\n\
  damla-bridge                                Tarayıcı Native Messaging modunda çalışır (stdin/stdout)\n\
  damla-bridge --register <EKLENTI_ID>        Köprüyü desteklenen tarayıcılara kaydeder\n\
  damla-bridge --register-extension <ID>      Belirtilen eklenti kimliğiyle köprüyü kaydeder\n\
  damla-bridge --unregister                   Tarayıcı köprü kayıtlarını kaldırır\n\
  damla-bridge --status                       Kayıt ve ikili dosya durumunu JSON olarak yazdırır\n\
  damla-bridge --help | -h                    Bu yardım metnini gösterir\n\
  damla-bridge --version | -V                 Sürüm bilgisini gösterir\n"
}

/// Eklenti kimliğini normalize eder ve güvenli biçimde doğrular.
///
/// Hem ham kimlik (`abcdefghijklmnopabcdefghijklmnop`) hem tam origin
/// (`chrome-extension://abcdefghijklmnopabcdefghijklmnop/`) biçimini kabul eder.
pub fn normalize_extension_id(raw: &str) -> Result<String, CliError> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let stripped = lower
        .strip_prefix("chrome-extension://")
        .unwrap_or(&lower)
        .trim_end_matches('/');

    if stripped.is_empty()
        || stripped.len() > 128
        || stripped.starts_with('-')
        || !stripped
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(CliError::InvalidExtensionId(raw.to_owned()));
    }

    Ok(stripped.to_owned())
}

/// Komut satırı argümanlarını (`argv[1..]`) ayrıştırır.
///
/// Chrome/Chromium/Edge/Brave'in Native Messaging host'u başlatırken geçirdiği argümanlar
/// (`chrome-extension://...`, `--parent-window=...`) tanınır; bunun dışındaki tüm bilinmeyen
/// `--` bayrakları ve beklenmeyen konum argümanları stdin'de asılı kalmadan anında `Err` döner.
pub fn parse_cli_args<I, S>(args: I) -> Result<CliAction, CliError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let items: Vec<String> = args.into_iter().map(|s| s.as_ref().to_owned()).collect();
    if items.is_empty() {
        return Ok(CliAction::RunNativeHost);
    }

    // Yalnızca Chrome Native Messaging argümanlarından oluşuyorsa doğrudan host moduna gir.
    if is_chrome_native_messaging_invocation(&items) {
        return Ok(CliAction::RunNativeHost);
    }

    match items[0].as_str() {
        "--help" | "-h" => {
            if items.len() > 1 {
                return Err(CliError::UnexpectedExtraArgument(items[1].clone()));
            }
            Ok(CliAction::Help)
        }
        "--version" | "-V" => {
            if items.len() > 1 {
                return Err(CliError::UnexpectedExtraArgument(items[1].clone()));
            }
            Ok(CliAction::Version)
        }
        "--status" => {
            if items.len() > 1 {
                return Err(CliError::UnexpectedExtraArgument(items[1].clone()));
            }
            Ok(CliAction::Status)
        }
        "--unregister" => {
            if items.len() > 1 {
                return Err(CliError::UnexpectedExtraArgument(items[1].clone()));
            }
            Ok(CliAction::Unregister)
        }
        "--register" => match items.len() {
            1 => Ok(CliAction::Register { extension_id: None }),
            2 => {
                if items[1].starts_with('-') {
                    return Err(CliError::UnknownArgument(items[1].clone()));
                }
                let id = normalize_extension_id(&items[1])?;
                Ok(CliAction::Register {
                    extension_id: Some(id),
                })
            }
            _ => Err(CliError::UnexpectedExtraArgument(items[2].clone())),
        },
        "--register-extension" => match items.len() {
            1 => Err(CliError::MissingExtensionId {
                flag: "--register-extension".to_owned(),
            }),
            2 => {
                if items[1].starts_with('-') {
                    return Err(CliError::MissingExtensionId {
                        flag: "--register-extension".to_owned(),
                    });
                }
                let id = normalize_extension_id(&items[1])?;
                Ok(CliAction::Register {
                    extension_id: Some(id),
                })
            }
            _ => Err(CliError::UnexpectedExtraArgument(items[2].clone())),
        },
        first => {
            if let Some(raw_id) = first.strip_prefix("--register=") {
                if items.len() > 1 {
                    return Err(CliError::UnexpectedExtraArgument(items[1].clone()));
                }
                if raw_id.is_empty() {
                    return Err(CliError::MissingExtensionId {
                        flag: "--register".to_owned(),
                    });
                }
                let id = normalize_extension_id(raw_id)?;
                return Ok(CliAction::Register {
                    extension_id: Some(id),
                });
            }
            if let Some(raw_id) = first.strip_prefix("--register-extension=") {
                if items.len() > 1 {
                    return Err(CliError::UnexpectedExtraArgument(items[1].clone()));
                }
                if raw_id.is_empty() {
                    return Err(CliError::MissingExtensionId {
                        flag: "--register-extension".to_owned(),
                    });
                }
                let id = normalize_extension_id(raw_id)?;
                return Ok(CliAction::Register {
                    extension_id: Some(id),
                });
            }
            Err(CliError::UnknownArgument(first.to_owned()))
        }
    }
}

fn is_chrome_native_messaging_invocation(items: &[String]) -> bool {
    let mut idx = 0;
    let mut has_origin = false;
    while idx < items.len() {
        let arg = &items[idx];
        if is_chrome_origin_arg(arg) {
            has_origin = true;
            idx += 1;
        } else if is_parent_window_eq_arg(arg) {
            idx += 1;
        } else if arg == "--parent-window"
            && idx + 1 < items.len()
            && !items[idx + 1].is_empty()
            && items[idx + 1].bytes().all(|b| b.is_ascii_digit())
        {
            idx += 2;
        } else {
            return false;
        }
    }
    has_origin
}

fn is_chrome_origin_arg(arg: &str) -> bool {
    arg.starts_with("chrome-extension://") && arg.len() > "chrome-extension://".len()
}

fn is_parent_window_eq_arg(arg: &str) -> bool {
    arg.strip_prefix("--parent-window=")
        .is_some_and(|val| !val.is_empty() && val.bytes().all(|b| b.is_ascii_digit()))
}
