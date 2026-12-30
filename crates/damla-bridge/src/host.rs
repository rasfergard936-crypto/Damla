#![forbid(unsafe_code)]

use std::io::{Read, Write};

use damla_shared::{
    BRIDGE_ERR_DB_ERROR, BRIDGE_ERR_INVALID_REQUEST, BridgeRequest, BridgeResponse, Database,
};

use crate::framing::{FramingError, read_frame, write_response_with_size_fallback};
use crate::wakeup::AppWaker;

/// Native Messaging standart G/Ç döngüsünü çalıştırır.
///
/// - Hiçbir TCP/UDP/HTTP portu açmaz; yalnızca `reader`/`writer` üzerinde 4-byte LE framing kullanır.
/// - Bozuk veya şemaya uymayan JSON geldiğinde süreci exit code 1 ile öldürmez;
///   `BridgeResponse::Error { code: "invalid_json", ... }` döndürüp sonraki çerçeveyi okumaya devam eder.
/// - Temiz EOF geldiğinde `Ok(())` döner (çıkış kodu `0`).
pub fn run_native_host_loop<R, W>(
    reader: &mut R,
    writer: &mut W,
    db: &Database,
    rt: &tokio::runtime::Handle,
    waker: &dyn AppWaker,
) -> Result<(), FramingError>
where
    R: Read,
    W: Write,
{
    loop {
        let raw_payload = match read_frame(reader) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => break,
            Err(FramingError::IncomingTooLarge { length, max }) => {
                eprintln!("damla-bridge: gelen çerçeve üst sınırı aşıyor ({length} > {max} bayt)");
                let _ =
                    write_response_with_size_fallback(writer, &BridgeResponse::message_too_large());
                break;
            }
            Err(FramingError::TruncatedHeader { read }) => {
                eprintln!("damla-bridge: kesik çerçeve başlığı ({read}/4 bayt)");
                let _ = write_response_with_size_fallback(writer, &BridgeResponse::invalid_json());
                break;
            }
            Err(FramingError::TruncatedPayload { expected, actual }) => {
                eprintln!("damla-bridge: kesik çerçeve gövdesi ({actual}/{expected} bayt)");
                let _ = write_response_with_size_fallback(writer, &BridgeResponse::invalid_json());
                break;
            }
            Err(err) => return Err(err),
        };

        let response = handle_raw_message(&raw_payload, db, rt, waker);
        write_response_with_size_fallback(writer, &response)?;
    }

    Ok(())
}

/// Tek bir ham JSON mesajını paniksiz olarak işler ve `BridgeResponse` üretir.
pub fn handle_raw_message(
    raw_payload: &[u8],
    db: &Database,
    rt: &tokio::runtime::Handle,
    waker: &dyn AppWaker,
) -> BridgeResponse {
    let request: BridgeRequest = match serde_json::from_slice(raw_payload) {
        Ok(req) => req,
        Err(err) => {
            eprintln!("damla-bridge: bozuk veya uyumsuz JSON isteği: {err}");
            return BridgeResponse::invalid_json();
        }
    };

    handle_request(request, db, rt, waker)
}

pub fn handle_request(
    request: BridgeRequest,
    db: &Database,
    rt: &tokio::runtime::Handle,
    waker: &dyn AppWaker,
) -> BridgeResponse {
    match request {
        BridgeRequest::Ping => BridgeResponse::Pong {
            version: env!("CARGO_PKG_VERSION").to_owned(),
        },
        BridgeRequest::Status => match rt.block_on(db.count_pending_bridge_inbox_items()) {
            Ok(pending_inbox_count) => BridgeResponse::Status {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                pending_inbox_count,
            },
            Err(err) => {
                eprintln!("damla-bridge: bridge_inbox sayısı okunamadı: {err}");
                BridgeResponse::error(BRIDGE_ERR_DB_ERROR, "Durum bilgisi okunamadı.")
            }
        },
        BridgeRequest::Enqueue(payload) => {
            if let Err(validation_err) = payload.validate() {
                return BridgeResponse::error(
                    BRIDGE_ERR_INVALID_REQUEST,
                    validation_err.to_string(),
                );
            }

            let inbox_item = match rt.block_on(db.enqueue_bridge_inbox_item(payload)) {
                Ok(item) => item,
                Err(err) => {
                    eprintln!("damla-bridge: bridge_inbox kaydı başarısız: {err}");
                    return BridgeResponse::error(BRIDGE_ERR_DB_ERROR, "İstek kaydedilemedi.");
                }
            };

            let app_launched = waker.wake_main_app();
            BridgeResponse::Queued {
                inbox_id: inbox_item.id,
                app_launched,
            }
        }
    }
}
