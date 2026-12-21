//! Engine-level optional binary media & attachment capability (`/v1/files`).
//!
//! Keeps the core orchestration kernel pure while giving all channels (Console, DingTalk,
//! Feishu, generic plugins) and agents a uniform way to store, reference, preview, and
//! retrieve images, stickers, audio, video, and arbitrary files.

use std::fs;
use std::path::{Path, PathBuf};

use khora_proto::ErrCode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::state::HubState;

/// Persistent metadata namespace in `ext_store`.
pub const MEDIA_EXT_NS: &str = "khora.media";

/// Maximum single uploaded media payload size (25 MiB).
pub const MAX_MEDIA_UPLOAD_BYTES: usize = 25 * 1_048_576;

/// Metadata record persisted for every uploaded media blob.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaRecord {
    pub file_id: String,
    /// Neutral media classification: `"image"` | `"sticker"` | `"file"` | `"audio"` | `"video"`.
    pub kind: String,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub uploaded_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_channel: Option<String>,
    pub created_at: i64,
    pub download_path: String,
}

/// Resolves the on-disk storage directory for uploaded media blobs.
#[must_use]
pub fn resolve_default_media_dir() -> PathBuf {
    if let Ok(raw) = std::env::var("KHORA_FILES_DIR")
        && !raw.trim().is_empty()
    {
        return PathBuf::from(raw.trim());
    }
    if let Ok(db_raw) = std::env::var("KHORA_DB_PATH")
        && !db_raw.trim().is_empty()
        && let Some(parent) = Path::new(db_raw.trim()).parent()
        && !parent.as_os_str().is_empty()
    {
        return parent.join("files");
    }
    let container_data = Path::new("/data");
    if container_data.is_dir() {
        return container_data.join("files");
    }
    std::env::temp_dir().join("khora_files")
}

/// Validates a `file_id` strictly to prevent path traversal.
#[must_use]
pub fn is_valid_file_id(file_id: &str) -> bool {
    let trimmed = file_id.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 64
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Sanitizes an arbitrary filename into a safe single-segment display name.
#[must_use]
pub fn sanitize_filename(raw: &str, fallback_ext: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .trim()
        .chars()
        .filter(|c| !c.is_control() && *c != '"' && *c != '\'' && *c != '`' && *c != ']')
        .take(120)
        .collect::<String>();
    let cleaned = base.trim().trim_matches('.');
    if cleaned.is_empty() {
        return format!("attachment.{fallback_ext}");
    }
    if !cleaned.contains('.') || cleaned.ends_with(".file") {
        let stem = cleaned.strip_suffix(".file").unwrap_or(cleaned);
        if stem.is_empty() {
            return format!("attachment.{fallback_ext}");
        }
        return format!("{stem}.{fallback_ext}");
    }
    cleaned.to_string()
}

/// Detects MIME type, file extension, and normalized `kind` from magic bytes + hints.
#[must_use]
pub fn sniff_media_metadata(
    bytes: &[u8],
    hint_name: Option<&str>,
    hint_mime: Option<&str>,
    hint_kind: Option<&str>,
) -> (String, String, String) {
    let (sniffed_mime, sniffed_ext): (Option<&str>, Option<&str>) = if bytes.len() >= 8
        && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
    {
        (Some("image/png"), Some("png"))
    } else if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        (Some("image/jpeg"), Some("jpg"))
    } else if bytes.len() >= 6 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        (Some("image/gif"), Some("gif"))
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        (Some("image/webp"), Some("webp"))
    } else if bytes.len() >= 4 && bytes.starts_with(b"%PDF") {
        (Some("application/pdf"), Some("pdf"))
    } else if bytes.len() >= 4 && bytes.starts_with(&[0x50, 0x4B, 0x03, 0x04]) {
        (Some("application/zip"), Some("zip"))
    } else if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        (Some("video/mp4"), Some("mp4"))
    } else {
        (None, None)
    };

    let clean_hint_mime = hint_mime
        .map(|s| s.split(';').next().unwrap_or("").trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "application/octet-stream");

    let name_ext = hint_name
        .and_then(|n| n.rsplit('.').next())
        .map(|e| e.trim().to_ascii_lowercase())
        .filter(|e| !e.is_empty() && e.len() <= 10 && e != "file");

    let ext_mime = match name_ext.as_deref() {
        Some("png") => Some("image/png"),
        Some("jpg" | "jpeg") => Some("image/jpeg"),
        Some("gif") => Some("image/gif"),
        Some("webp") => Some("image/webp"),
        Some("svg") => Some("image/svg+xml"),
        Some("pdf") => Some("application/pdf"),
        Some("json") => Some("application/json"),
        Some("md") => Some("text/markdown"),
        Some("txt" | "log" | "rs" | "ts" | "tsx" | "js" | "py" | "toml" | "yaml" | "yml") => {
            Some("text/plain")
        }
        Some("csv") => Some("text/csv"),
        Some("mp3") => Some("audio/mpeg"),
        Some("wav") => Some("audio/wav"),
        Some("ogg" | "amr") => Some("audio/ogg"),
        Some("mp4") => Some("video/mp4"),
        _ => None,
    };

    let mime = sniffed_mime
        .map(str::to_string)
        .or(clean_hint_mime)
        .or_else(|| ext_mime.map(str::to_string))
        .unwrap_or_else(|| {
            if std::str::from_utf8(bytes).is_ok() {
                "text/plain".to_string()
            } else {
                "application/octet-stream".to_string()
            }
        });

    let ext = sniffed_ext
        .map(str::to_string)
        .or(name_ext)
        .unwrap_or_else(|| match mime.as_str() {
            "image/png" => "png".to_string(),
            "image/jpeg" => "jpg".to_string(),
            "image/gif" => "gif".to_string(),
            "image/webp" => "webp".to_string(),
            "application/pdf" => "pdf".to_string(),
            "text/plain" => "txt".to_string(),
            "application/json" => "json".to_string(),
            _ => "bin".to_string(),
        });

    let normalized_kind = match hint_kind
        .map(|k| k.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("sticker") => "sticker".to_string(),
        Some("image") => "image".to_string(),
        Some("audio") => "audio".to_string(),
        Some("video") => "video".to_string(),
        Some("file") if !mime.starts_with("image/") => "file".to_string(),
        _ => {
            if mime.starts_with("image/") {
                "image".to_string()
            } else if mime.starts_with("audio/") {
                "audio".to_string()
            } else if mime.starts_with("video/") {
                "video".to_string()
            } else {
                "file".to_string()
            }
        }
    };

    let filename = sanitize_filename(hint_name.unwrap_or(""), &ext);
    (filename, mime, normalized_kind)
}

/// Formats a deterministic, parseable attachment marker appended to chat/channel messages.
#[must_use]
pub fn format_attachment_tag(rec: &MediaRecord) -> String {
    let safe_name = rec.filename.replace(['"', '\n', '\r', ']'], "_");
    format!(
        "[khora_attachment file_id={} kind={} mime={} size={} name=\"{}\" path=\"{}\"]",
        rec.file_id, rec.kind, rec.mime_type, rec.size_bytes, safe_name, rec.download_path
    )
}

/// Appends attachment markers cleanly to a user message string.
#[must_use]
pub fn compose_message_with_attachments(text: &str, attachments: &[MediaRecord]) -> String {
    let trimmed = text.trim();
    if attachments.is_empty() {
        return trimmed.to_string();
    }
    let mut lines: Vec<String> = Vec::with_capacity(attachments.len() + 1);
    if !trimmed.is_empty() {
        lines.push(trimmed.to_string());
    }
    for att in attachments {
        lines.push(format_attachment_tag(att));
    }
    lines.join("\n")
}

/// Persists binary bytes to disk and stores [`MediaRecord`] metadata in `ext_store`.
pub fn save_media_bytes(
    state: &HubState,
    bytes: &[u8],
    hint_name: Option<&str>,
    hint_mime: Option<&str>,
    hint_kind: Option<&str>,
    uploaded_by: &str,
    source_channel: Option<&str>,
) -> Result<MediaRecord, ErrCode> {
    if bytes.is_empty() || bytes.len() > MAX_MEDIA_UPLOAD_BYTES {
        return Err(ErrCode::InvalidPayload);
    }
    let (filename, mime_type, kind) = sniff_media_metadata(bytes, hint_name, hint_mime, hint_kind);
    let now_ts = state.now_ts();
    let seq = state.next_media_seq();
    let file_id = format!("mf_{now_ts}_{seq}");
    let sha256 = sha256_hex(bytes);

    let dir = state.media_dir();
    fs::create_dir_all(dir).map_err(|_| ErrCode::InternalError)?;
    let blob_path = dir.join(&file_id);
    fs::write(&blob_path, bytes).map_err(|_| ErrCode::InternalError)?;

    let rec = MediaRecord {
        file_id: file_id.clone(),
        kind,
        filename,
        mime_type,
        size_bytes: bytes.len() as u64,
        sha256,
        uploaded_by: uploaded_by.to_string(),
        source_channel: source_channel
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        created_at: now_ts,
        download_path: format!("/v1/files/{file_id}"),
    };
    let val = serde_json::to_value(&rec).map_err(|_| ErrCode::InternalError)?;
    state
        .engine()
        .put_ext_doc(MEDIA_EXT_NS, &file_id, val, now_ts)?;
    Ok(rec)
}

/// Fetches a persisted [`MediaRecord`] by `file_id`.
pub fn get_media_record(state: &HubState, file_id: &str) -> Result<MediaRecord, ErrCode> {
    if !is_valid_file_id(file_id) {
        return Err(ErrCode::InvalidPayload);
    }
    let doc = state.engine().get_ext_doc(MEDIA_EXT_NS, file_id)?;
    serde_json::from_value(doc.data).map_err(|_| ErrCode::InternalError)
}

/// Reads metadata + raw binary bytes for `file_id`.
pub fn read_media_bytes(state: &HubState, file_id: &str) -> Result<(MediaRecord, Vec<u8>), ErrCode> {
    let rec = get_media_record(state, file_id)?;
    let blob_path = state.media_dir().join(&rec.file_id);
    let bytes = fs::read(&blob_path).map_err(|_| ErrCode::InvalidPayload)?;
    Ok((rec, bytes))
}

/// Lists recent media records sorted newest-first, optionally filtered by `kind`.
pub fn list_media_records(
    state: &HubState,
    kind_filter: Option<&str>,
    limit: usize,
) -> Result<Vec<MediaRecord>, ErrCode> {
    let docs = state.engine().list_ext_docs(MEDIA_EXT_NS)?;
    let normalized_filter = kind_filter
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let mut records: Vec<MediaRecord> = docs
        .into_iter()
        .filter_map(|d| serde_json::from_value::<MediaRecord>(d.data).ok())
        .filter(|r| {
            normalized_filter
                .as_deref()
                .is_none_or(|want| r.kind.eq_ignore_ascii_case(want))
        })
        .collect();
    records.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.file_id.cmp(&a.file_id)));
    if limit > 0 && records.len() > limit {
        records.truncate(limit);
    }
    Ok(records)
}

/// Deletes both on-disk blob and persisted metadata for `file_id`.
pub fn delete_media_file(state: &HubState, file_id: &str) -> Result<(), ErrCode> {
    if !is_valid_file_id(file_id) {
        return Err(ErrCode::InvalidPayload);
    }
    let _ = state.engine().delete_ext_doc(MEDIA_EXT_NS, file_id)?;
    let blob_path = state.media_dir().join(file_id);
    let _ = fs::remove_file(blob_path);
    Ok(())
}

/// Decodes standard Base64 (ignoring ASCII whitespace) without extra crate dependencies.
pub fn decode_base64(input: &str) -> Result<Vec<u8>, ErrCode> {
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.is_empty() || !clean.len().is_multiple_of(4) {
        return Err(ErrCode::InvalidPayload);
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.chunks_exact(4) {
        let mut vals = [0u8; 4];
        let mut pad = 0usize;
        for (idx, &b) in chunk.iter().enumerate() {
            if b == b'=' {
                pad += 1;
                vals[idx] = 0;
            } else {
                if pad > 0 {
                    return Err(ErrCode::InvalidPayload);
                }
                vals[idx] = match b {
                    b'A'..=b'Z' => b - b'A',
                    b'a'..=b'z' => b - b'a' + 26,
                    b'0'..=b'9' => b - b'0' + 52,
                    b'+' | b'-' => 62,
                    b'/' | b'_' => 63,
                    _ => return Err(ErrCode::InvalidPayload),
                };
            }
        }
        if pad > 2 {
            return Err(ErrCode::InvalidPayload);
        }
        out.push((vals[0] << 2) | (vals[1] >> 4));
        if pad < 2 {
            out.push((vals[1] << 4) | (vals[2] >> 2));
        }
        if pad == 0 {
            out.push((vals[2] << 6) | vals[3]);
        }
    }
    Ok(out)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniff_detects_png_and_normalizes_dingtalk_file_ext() {
        let png_header = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0];
        let (name, mime, kind) = sniff_media_metadata(&png_header, Some("download.file"), None, None);
        assert_eq!(name, "download.png");
        assert_eq!(mime, "image/png");
        assert_eq!(kind, "image");
    }

    #[test]
    fn sticker_kind_is_preserved_for_images() {
        let gif_header = b"GIF89a\x01\x00\x01\x00";
        let (name, mime, kind) =
            sniff_media_metadata(gif_header, Some("happy"), None, Some("sticker"));
        assert_eq!(name, "happy.gif");
        assert_eq!(mime, "image/gif");
        assert_eq!(kind, "sticker");
    }

    #[test]
    fn base64_decoder_roundtrips() {
        assert_eq!(decode_base64("aGVsbG8=").expect("b64"), b"hello");
        assert_eq!(decode_base64("aGk=").expect("b64"), b"hi");
        assert!(decode_base64("invalid!").is_err());
    }
}
