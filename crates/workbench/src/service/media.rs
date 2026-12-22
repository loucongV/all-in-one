use anyhow::{Result, anyhow};

pub fn is_image_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
        || lower.ends_with(".gif")
}

/// Detects the true image format from magic header bytes (never trusting file extensions)
/// and transcodes formats unsupported by ACP/Codex (such as Windows clipboard BMP or TIFF)
/// into standard PNG so payload bytes and MIME type always match.
pub fn normalize_image_payload(bytes: Vec<u8>, path_hint: &str) -> Result<(Vec<u8>, &'static str)> {
    if bytes.is_empty() {
        return Err(anyhow!("图片附件内容为空: {path_hint}"));
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Ok((bytes, "image/png"));
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Ok((bytes, "image/jpeg"));
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Ok((bytes, "image/webp"));
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Ok((bytes, "image/gif"));
    }

    // Transcode BMP / TIFF / other decoded image payloads into real PNG bytes.
    let img = image::load_from_memory(&bytes)
        .map_err(|err| anyhow!("无法解析图片格式 ({path_hint}): {err}"))?;
    let mut png_bytes = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .map_err(|err| anyhow!("图片转码为 PNG 失败 ({path_hint}): {err}"))?;
    Ok((png_bytes, "image/png"))
}
