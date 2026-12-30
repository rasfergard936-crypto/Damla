#![forbid(unsafe_code)]

use std::io::{Read, Write};

use damla_shared::{BridgeResponse, MAX_CLIENT_MESSAGE_BYTES, MAX_HOST_RESPONSE_BYTES};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum FramingError {
    #[error("çerçeve uzunluk başlığı kesildi ({read}/4 bayt okundu)")]
    TruncatedHeader { read: usize },
    #[error("çerçeve gövdesi kesildi ({actual}/{expected} bayt okundu)")]
    TruncatedPayload { expected: usize, actual: usize },
    #[error("gelen mesaj üst sınırı aşıyor ({length} > {max} bayt)")]
    IncomingTooLarge { length: usize, max: usize },
    #[error("yanıt boyutu 1 MiB üst sınırını aşıyor ({size} > {max} bayt)")]
    ResponseTooLarge { size: usize, max: usize },
    #[error("JSON serileştirme hatası: {0}")]
    Json(#[from] serde_json::Error),
    #[error("G/Ç hatası: {0}")]
    Io(#[from] std::io::Error),
}

/// Standart 4-byte little-endian Native Messaging çerçevesini okur.
///
/// - Akış tam 0. baytta EOF verirse `Ok(None)` döner (temiz kapanış).
/// - Kısmi başlık, kesik gövde veya `max_len` üstü çerçeve boyutlarında paniklemeden `Err` döner.
pub fn read_frame_with_limit<R: Read>(
    reader: &mut R,
    max_len: usize,
) -> Result<Option<Vec<u8>>, FramingError> {
    let mut header = [0u8; 4];
    let mut header_read = 0usize;

    while header_read < 4 {
        match reader.read(&mut header[header_read..]) {
            Ok(0) => {
                if header_read == 0 {
                    return Ok(None);
                }
                return Err(FramingError::TruncatedHeader { read: header_read });
            }
            Ok(n) => header_read += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(FramingError::Io(err)),
        }
    }

    let payload_len = u32::from_le_bytes(header) as usize;
    if payload_len > max_len {
        return Err(FramingError::IncomingTooLarge {
            length: payload_len,
            max: max_len,
        });
    }

    let mut payload = vec![0u8; payload_len];
    let mut payload_read = 0usize;

    while payload_read < payload_len {
        match reader.read(&mut payload[payload_read..]) {
            Ok(0) => {
                return Err(FramingError::TruncatedPayload {
                    expected: payload_len,
                    actual: payload_read,
                });
            }
            Ok(n) => payload_read += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(FramingError::Io(err)),
        }
    }

    Ok(Some(payload))
}

/// Standart gelen sınır (`MAX_CLIENT_MESSAGE_BYTES`) ile 4-byte LE çerçeve okur.
pub fn read_frame<R: Read>(reader: &mut R) -> Result<Option<Vec<u8>>, FramingError> {
    read_frame_with_limit(reader, MAX_CLIENT_MESSAGE_BYTES)
}

/// Ham bayt yükünü 4-byte little-endian uzunluk önekiyle yazar.
///
/// Host → Eklenti yanıtı kesinlikle `MAX_HOST_RESPONSE_BYTES` (`1_048_576` bayt / 1 MiB)
/// üst sınırıyla doğrulanır; sınırı aşarsa akışa hiçbir bayt yazmadan `ResponseTooLarge` döner.
pub fn write_frame<W: Write>(writer: &mut W, payload: &[u8]) -> Result<(), FramingError> {
    if payload.len() > MAX_HOST_RESPONSE_BYTES {
        return Err(FramingError::ResponseTooLarge {
            size: payload.len(),
            max: MAX_HOST_RESPONSE_BYTES,
        });
    }

    let len_u32 = u32::try_from(payload.len()).map_err(|_| FramingError::ResponseTooLarge {
        size: payload.len(),
        max: MAX_HOST_RESPONSE_BYTES,
    })?;

    writer.write_all(&len_u32.to_le_bytes())?;
    writer.write_all(payload)?;
    writer.flush()?;
    Ok(())
}

/// `BridgeResponse` nesnesini serileştirip kesin `1_048_576` bayt sınırıyla çerçeveleyerek yazar.
pub fn write_response<W: Write>(
    writer: &mut W,
    response: &BridgeResponse,
) -> Result<(), FramingError> {
    let encoded = serde_json::to_vec(response)?;
    write_frame(writer, &encoded)
}

/// `write_response` 1 MiB sınırını aşarsa yerine garanti küçük `BridgeResponse::response_too_large()`
/// hata yanıtını yazar.
pub fn write_response_with_size_fallback<W: Write>(
    writer: &mut W,
    response: &BridgeResponse,
) -> Result<bool, FramingError> {
    match write_response(writer, response) {
        Ok(()) => Ok(true),
        Err(FramingError::ResponseTooLarge { size, max }) => {
            eprintln!(
                "damla-bridge: yanıt boyutu {size} bayt, 1 MiB sınırını ({max} bayt) aştı; hata yanıtı gönderiliyor"
            );
            let fallback = BridgeResponse::response_too_large();
            write_response(writer, &fallback)?;
            Ok(false)
        }
        Err(err) => Err(err),
    }
}
