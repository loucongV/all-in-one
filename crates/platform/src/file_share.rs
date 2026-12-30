//! Native OS file sharing helpers for cross-application transfer (WeChat, DingTalk, Finder,
//! Explorer, browsers, etc.):
//!
//! - **Copy File to OS Clipboard** ([`copy_file_to_os_clipboard`]): writes a real file reference
//!   (`CF_HDROP` on Windows, `NSURL` on macOS `NSPasteboard`, `text/uri-list` on Linux) so users
//!   can paste (`Ctrl+V` / `Cmd+V`) the file directly into WeChat / DingTalk / Finder / Explorer.
//! - **Windows Outbound OLE File Drag** ([`start_windows_ole_file_drag_prepared`]): creates a
//!   Windows Explorer-compatible `IDataObject` via `SHCreateItemFromParsingName` +
//!   `IShellItem::BindToHandler(BHID_DataObject)` and invokes `SHDoDragDrop` with the Shell's
//!   default `IDropSource`.
//! - **WSL Compatibility Staging** ([`prepare_windows_shareable_path`]): for regular files under
//!   WSL UNC paths (`\\wsl.localhost\...` / `\\wsl$\...`), transparently stages a cached local
//!   Windows drive copy preserving the exact original filename so Windows chat apps (WeChat,
//!   DingTalk) never reject network UNC paths.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result, bail};

use crate::env::{parse_wsl_unc_path, resolve_wsl_symlink_host_path};
pub use crate::env::strip_windows_verbatim;

/// Maximum WSL file size copied into local Windows temp staging (200 MiB). Larger files are
/// passed through directly via their UNC path to avoid multi-second copies.
const MAX_WSL_STAGE_BYTES: u64 = 200 * 1024 * 1024;
/// Maximum cached staged-file buckets kept under `<temp>/<namespace>-share`.
const MAX_STAGED_BUCKETS: usize = 64;
/// Maximum cumulative staged bytes kept under `<temp>/<namespace>-share` (512 MiB).
const MAX_STAGED_TOTAL_BYTES: u64 = 512 * 1024 * 1024;

/// Returns `true` when `path` points into a WSL 9P UNC share (`\\wsl.localhost\...` or `\\wsl$\...`).
pub fn is_wsl_unc_path(path: &Path) -> bool {
    parse_wsl_unc_path(path).is_some()
}

/// Sanitizes a filename so it is safe to create on Windows NTFS while preserving readability.
fn sanitize_staged_file_name(raw: Option<&str>) -> String {
    let Some(name) = raw else {
        return "shared-file".to_owned();
    };
    let mut cleaned: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                || c.is_control()
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    while cleaned.ends_with(['.', ' ']) {
        cleaned.pop();
    }
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return "shared-file".to_owned();
    }
    cleaned
}

/// Prepares a clean Windows-shareable path for OLE drag-and-drop or `CF_HDROP` clipboard transfer.
///
/// - Resolves WSL symlinks and strips `\\?\` / `\\?\UNC\` verbatim prefixes.
/// - For regular files residing on a WSL UNC share (`\\wsl.localhost\...` / `\\wsl$\...`), copies
///   the file into `<temp>/<namespace>-share/<hash>/<original_filename>` (with mtime/size deduplication)
///   so apps like WeChat and DingTalk receive a local drive path with the exact original filename.
/// - Local drive files (`C:\...`), directories, and special files are returned directly with zero copy.
pub fn prepare_windows_shareable_path(path: &Path, is_dir: bool) -> Result<PathBuf> {
    let resolved = resolve_wsl_symlink_host_path(path);
    let clean = strip_windows_verbatim(&resolved);
    let meta =
        fs::metadata(&clean).with_context(|| format!("无法访问目标路径: {}", clean.display()))?;

    if is_dir || !meta.is_file() || !is_wsl_unc_path(&clean) || meta.len() > MAX_WSL_STAGE_BYTES {
        return Ok(clean);
    }

    let stage_root = std::env::temp_dir().join(format!("{}-share", crate::profile::app_namespace()));
    stage_file_preserving_name(&clean, &meta, &stage_root)
}

fn stage_file_preserving_name(
    source: &Path,
    meta: &fs::Metadata,
    stage_root: &Path,
) -> Result<PathBuf> {
    let file_name = sanitize_staged_file_name(source.file_name().and_then(|n| n.to_str()));

    let mut hasher = DefaultHasher::new();
    source.to_string_lossy().hash(&mut hasher);
    meta.len().hash(&mut hasher);
    if let Ok(mtime) = meta.modified()
        && let Ok(dur) = mtime.duration_since(UNIX_EPOCH)
    {
        dur.as_secs().hash(&mut hasher);
        dur.subsec_nanos().hash(&mut hasher);
    }
    let bucket_name = format!("{:016x}", hasher.finish());
    let bucket_dir = stage_root.join(&bucket_name);
    let staged_path = bucket_dir.join(&file_name);

    if staged_path
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() == meta.len())
    {
        return Ok(staged_path);
    }

    fs::create_dir_all(&bucket_dir).context("创建本地文件分享暂存目录失败")?;
    static STAGE_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = bucket_dir.join(format!(".staging-{}-{seq}", std::process::id()));

    let copy_res = (|| -> std::io::Result<u64> {
        let src = fs::File::open(source)?;
        let mut dst = fs::File::create(&tmp_path)?;
        std::io::copy(&mut src.take(MAX_WSL_STAGE_BYTES + 1), &mut dst)
    })();
    let written = match copy_res {
        Ok(n) => n,
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(err)
                .with_context(|| format!("复制 WSL 文件到暂存目录失败: {}", source.display()));
        }
    };
    if written > MAX_WSL_STAGE_BYTES {
        let _ = fs::remove_file(&tmp_path);
        return Ok(source.to_path_buf());
    }

    if let Err(first_err) = fs::rename(&tmp_path, &staged_path) {
        // Another concurrent stager may have already committed the exact same bucket/file,
        // or Windows may refuse to overwrite an existing destination file directly.
        if staged_path
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() == written)
        {
            let _ = fs::remove_file(&tmp_path);
            return Ok(staged_path);
        }
        let _ = fs::remove_file(&staged_path);
        if let Err(err) = fs::rename(&tmp_path, &staged_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err).with_context(|| format!("提交本地暂存文件失败（首次错误: {first_err}）"));
        }
    }
    prune_staged_buckets(
        stage_root,
        &bucket_name,
        MAX_STAGED_BUCKETS,
        MAX_STAGED_TOTAL_BYTES,
    );
    Ok(staged_path)
}

fn dir_size_shallow(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

fn prune_staged_buckets(
    stage_root: &Path,
    keep_name: &str,
    max_buckets: usize,
    max_total_bytes: u64,
) {
    let Ok(rd) = fs::read_dir(stage_root) else {
        return;
    };
    let mut kept_bytes = 0u64;
    let mut dirs: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
    for entry in rd.filter_map(|e| e.ok()) {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let bytes = dir_size_shallow(&p);
        if p.file_name().and_then(|n| n.to_str()) == Some(keep_name) {
            kept_bytes = kept_bytes.saturating_add(bytes);
            continue;
        }
        let modified = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .unwrap_or(UNIX_EPOCH);
        dirs.push((modified, bytes, p));
    }
    let mut total_bytes: u64 = kept_bytes
        .saturating_add(dirs.iter().map(|(_, bytes, _)| *bytes).sum());
    if dirs.len() < max_buckets && total_bytes <= max_total_bytes {
        return;
    }
    dirs.sort_by_key(|(mtime, _, _)| *mtime);
    let mut remaining = dirs.len();
    for (_, bytes, old_dir) in dirs {
        if remaining < max_buckets && total_bytes <= max_total_bytes {
            break;
        }
        let _ = fs::remove_dir_all(old_dir);
        remaining = remaining.saturating_sub(1);
        total_bytes = total_bytes.saturating_sub(bytes);
    }
}

/// Encodes a single path into the Windows `CF_HDROP` payload layout:
/// `[DROPFILES header (20 bytes, pFiles=20, fWide=1)] + UTF-16LE path + NUL + NUL`.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn encode_cf_hdrop_payload(path: &Path) -> Vec<u8> {
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain([0u16, 0u16])
        .collect();
    // Standard Win32 `DROPFILES` struct (20 bytes):
    //   pFiles: u32 = 20
    //   pt.x:   i32 = 0
    //   pt.y:   i32 = 0
    //   fNC:    i32 = 0
    //   fWide:  i32 = 1 (TRUE)
    const HEADER_LEN: usize = 20;
    let mut bytes = Vec::with_capacity(HEADER_LEN + wide.len() * 2);
    bytes.extend_from_slice(&(HEADER_LEN as u32).to_le_bytes());
    bytes.extend_from_slice(&0i32.to_le_bytes());
    bytes.extend_from_slice(&0i32.to_le_bytes());
    bytes.extend_from_slice(&0i32.to_le_bytes());
    bytes.extend_from_slice(&1i32.to_le_bytes());
    for unit in wide {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

/// Encodes a path into a percent-encoded `file://` URI suitable for `text/uri-list`.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn encode_file_uri(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut encoded = String::with_capacity(raw.len() + 16);
    encoded.push_str("file://");
    if !raw.starts_with('/') {
        encoded.push('/');
    }
    for byte in raw.as_bytes() {
        let b = *byte;
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~' | b':') {
            encoded.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(encoded, "%{b:02X}");
        }
    }
    encoded
}

/// Encodes straight RGBA8 pixels into a standard bottom-up 32-bit Windows `CF_DIB`
/// (`BITMAPINFOHEADER` + BGRA pixels) with alpha composited over `bg_rgb` so Win32 apps that
/// ignore the alpha channel (WeChat, Paint, Word, PowerPoint, QQ) never show black backgrounds.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn encode_cf_dib_payload(
    width: u32,
    height: u32,
    rgba_pixels: &[u8],
    bg_rgb: (u8, u8, u8),
) -> Result<Vec<u8>> {
    if width == 0 || height == 0 {
        bail!("图像尺寸非法: {width}x{height}");
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("图像尺寸溢出: {width}x{height}"))?;
    if rgba_pixels.len() != expected {
        bail!(
            "RGBA 像素长度不匹配: 期望 {expected} 字节，实际 {} 字节",
            rgba_pixels.len()
        );
    }
    const HEADER_LEN: usize = 40;
    let img_bytes = u32::try_from(expected).context("图像体积超过 DIB 上限")?;
    let mut out = Vec::with_capacity(HEADER_LEN + expected);
    // Win32 `BITMAPINFOHEADER` (40 bytes, positive biHeight = bottom-up scanlines, BI_RGB = 0).
    out.extend_from_slice(&(HEADER_LEN as u32).to_le_bytes()); // biSize
    out.extend_from_slice(&(width as i32).to_le_bytes()); // biWidth
    out.extend_from_slice(&(height as i32).to_le_bytes()); // biHeight
    out.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    out.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    out.extend_from_slice(&0u32.to_le_bytes()); // biCompression = BI_RGB
    out.extend_from_slice(&img_bytes.to_le_bytes()); // biSizeImage
    out.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    out.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    out.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    out.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    let row_stride = (width as usize) * 4;
    let (bg_r, bg_g, bg_b) = bg_rgb;
    for y in (0..height as usize).rev() {
        let row = &rgba_pixels[y * row_stride..(y + 1) * row_stride];
        for px in row.as_chunks::<4>().0 {
            let a = px[3] as u16;
            let inv_a = 255 - a;
            let r = ((px[0] as u16 * a + bg_r as u16 * inv_a + 127) / 255) as u8;
            let g = ((px[1] as u16 * a + bg_g as u16 * inv_a + 127) / 255) as u8;
            let b = ((px[2] as u16 * a + bg_b as u16 * inv_a + 127) / 255) as u8;
            out.extend_from_slice(&[b, g, r, 0xFF]);
        }
    }
    Ok(out)
}

/// Copies a rasterized PNG image to the native OS clipboard when platform-specific multi-format
/// writing is needed.
///
/// - On Windows: writes BOTH registered `"PNG"` (for Electron/Chromium/Lark/Notion) AND `CF_DIB`
///   (for WeChat, Paint, Office, QQ) in a single clipboard transaction and returns `Ok(true)`.
/// - On macOS / Linux: returns `Ok(false)` so the caller delegates to GPUI's native
///   `ClipboardEntry::Image(ImageFormat::Png)` clipboard path.
pub fn try_copy_png_image_to_native_clipboard(
    png_bytes: &[u8],
    width: u32,
    height: u32,
    rgba_pixels: &[u8],
    bg_rgb: (u8, u8, u8),
) -> Result<bool> {
    #[cfg(target_os = "windows")]
    {
        write_windows_png_and_dib_clipboard(png_bytes, width, height, rgba_pixels, bg_rgb)?;
        Ok(true)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (png_bytes, width, height, rgba_pixels, bg_rgb);
        Ok(false)
    }
}

#[cfg(target_os = "windows")]
fn write_windows_png_and_dib_clipboard(
    png_bytes: &[u8],
    width: u32,
    height: u32,
    rgba_pixels: &[u8],
    bg_rgb: (u8, u8, u8),
) -> Result<()> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock,
    };
    use windows::Win32::System::Ole::CF_DIB;

    let dib_payload = encode_cf_dib_payload(width, height, rgba_pixels, bg_rgb)?;
    let png_format = unsafe { RegisterClipboardFormatW(windows::core::w!("PNG")) };

    let mut opened = false;
    let mut last_err = None;
    for attempt in 0..5 {
        match unsafe { OpenClipboard(None) } {
            Ok(()) => {
                opened = true;
                break;
            }
            Err(err) => {
                last_err = Some(err);
                if attempt < 4 {
                    std::thread::sleep(std::time::Duration::from_millis(15));
                }
            }
        }
    }
    if !opened {
        if let Some(err) = last_err {
            return Err(err).context("无法打开 Windows 剪贴板（可能正被其他程序占用）");
        }
        bail!("无法打开 Windows 剪贴板");
    }
    struct ClipGuard;
    impl Drop for ClipGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }
    let _guard = ClipGuard;

    let set_bytes = |format: u32, data: &[u8]| -> Result<()> {
        unsafe {
            let hglobal: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, data.len())
                .context("分配剪贴板图像内存失败")?;
            let ptr = GlobalLock(hglobal);
            if ptr.is_null() {
                let _ = GlobalFree(Some(hglobal));
                bail!("锁定剪贴板图像内存失败");
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr.cast::<u8>(), data.len());
            let _ = GlobalUnlock(hglobal);
            if let Err(err) = SetClipboardData(format, Some(HANDLE(hglobal.0))) {
                let _ = GlobalFree(Some(hglobal));
                return Err(err).context("写入剪贴板图像数据失败");
            }
        }
        Ok(())
    };

    unsafe {
        EmptyClipboard().context("清空 Windows 剪贴板失败")?;
    }
    if png_format != 0 && !png_bytes.is_empty() {
        set_bytes(png_format, png_bytes)?;
    }
    set_bytes(CF_DIB.0 as u32, &dib_payload)?;
    Ok(())
}

/// Copies a real on-disk file (or folder) to the OS clipboard as a native file reference so
/// users can press `Ctrl+V` / `Cmd+V` directly inside WeChat, DingTalk, Finder, or Explorer.
pub fn copy_file_to_os_clipboard(path: &Path, is_dir: bool) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        let shareable = prepare_windows_shareable_path(path, is_dir)?;
        write_windows_cf_hdrop_clipboard(&shareable)
    }
    #[cfg(target_os = "macos")]
    {
        write_macos_file_pasteboard(path, is_dir)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = is_dir;
        write_linux_uri_list_clipboard(path)
    }
}

#[cfg(target_os = "windows")]
fn write_windows_cf_hdrop_clipboard(path: &Path) -> Result<()> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock,
    };
    use windows::Win32::System::Ole::CF_HDROP;

    let payload = encode_cf_hdrop_payload(path);
    let mut opened = false;
    let mut last_err = None;
    for attempt in 0..5 {
        match unsafe { OpenClipboard(None) } {
            Ok(()) => {
                opened = true;
                break;
            }
            Err(err) => {
                last_err = Some(err);
                if attempt < 4 {
                    std::thread::sleep(std::time::Duration::from_millis(15));
                }
            }
        }
    }
    if !opened {
        if let Some(err) = last_err {
            return Err(err).context("无法打开 Windows 剪贴板（可能正被其他程序占用）");
        }
        bail!("无法打开 Windows 剪贴板");
    }
    struct ClipGuard;
    impl Drop for ClipGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }
    let _guard = ClipGuard;

    unsafe {
        EmptyClipboard().context("清空 Windows 剪贴板失败")?;
        let hglobal: HGLOBAL =
            GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, payload.len()).context("分配剪贴板内存失败")?;
        let ptr = GlobalLock(hglobal);
        if ptr.is_null() {
            let _ = GlobalFree(Some(hglobal));
            bail!("锁定剪贴板全局内存失败");
        }
        std::ptr::copy_nonoverlapping(payload.as_ptr(), ptr.cast::<u8>(), payload.len());
        let _ = GlobalUnlock(hglobal);
        if let Err(err) = SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(hglobal.0))) {
            let _ = GlobalFree(Some(hglobal));
            return Err(err).context("写入 CF_HDROP 文件剪贴板失败");
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn write_macos_file_pasteboard(path: &Path, is_dir: bool) -> Result<()> {
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{NSPasteboard, NSPasteboardWriting};
    use objc2_foundation::{NSArray, NSString, NSURL};

    if !path.exists() {
        bail!("无法访问目标路径: {}", path.display());
    }
    let Some(path_str) = path.to_str() else {
        bail!("路径包含无效 UTF-8 字符: {}", path.display());
    };
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    let ns_path = NSString::from_str(path_str);
    let url = NSURL::fileURLWithPath_isDirectory(&ns_path, is_dir);
    let writer = ProtocolObject::<dyn NSPasteboardWriting>::from_ref(&*url);
    let objects = NSArray::from_slice(&[writer]);
    if !pasteboard.writeObjects(&objects) {
        bail!("写入 macOS 文件剪贴板失败");
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn write_linux_uri_list_clipboard(path: &Path) -> Result<()> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let abs_path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        fs::canonicalize(path)
            .with_context(|| format!("无法解析绝对路径: {}", path.display()))?
    };
    if !abs_path.exists() {
        bail!("无法访问目标路径: {}", abs_path.display());
    }
    let uri_list = format!("{}\r\n", encode_file_uri(&abs_path));

    let candidates: &[(&str, &[&str])] = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        &[
            ("wl-copy", &["--type", "text/uri-list"]),
            ("xclip", &["-selection", "clipboard", "-t", "text/uri-list"]),
        ]
    } else {
        &[
            ("xclip", &["-selection", "clipboard", "-t", "text/uri-list"]),
            ("wl-copy", &["--type", "text/uri-list"]),
        ]
    };

    let mut errors = Vec::new();
    for (bin, args) in candidates {
        let Ok(mut child) = Command::new(bin)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(uri_list.as_bytes());
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        if status.is_some_and(|s| s.success()) {
            return Ok(());
        }
        let mut stderr = String::new();
        if let Some(mut err_pipe) = child.stderr.take() {
            let _ = err_pipe.read_to_string(&mut stderr);
        }
        errors.push(format!("{bin}: {}", stderr.trim()));
    }
    if errors.is_empty() {
        bail!("未找到可用的剪贴板工具（请安装 wl-copy 或 xclip）")
    }
    bail!("写入 Linux 文件剪贴板失败（{}）", errors.join("; "))
}

/// Starts a native Windows OLE outbound file drag (`SHDoDragDrop`) on the STA UI thread for an
/// already-prepared host path (call [`prepare_windows_shareable_path`] on a worker thread first
/// so WSL 9P staging never stalls the UI thread).
///
/// Must be called on the STA UI thread OUTSIDE any GPUI `App` / `Window` mutable borrow because
/// `SHDoDragDrop` pumps a nested Win32 message loop until the user drops or cancels.
#[cfg(target_os = "windows")]
pub fn start_windows_ole_file_drag_prepared(prepared_path: &Path) -> Result<bool> {
    use windows::Win32::System::Com::IDataObject;
    use windows::Win32::System::Ole::{
        DROPEFFECT_COPY, IDropSource, OleInitialize, OleUninitialize,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, ReleaseCapture, VK_LBUTTON, VK_RBUTTON,
    };
    use windows::Win32::UI::Shell::{
        BHID_DataObject, IShellItem, SHCreateItemFromParsingName, SHDoDragDrop,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};
    use windows::core::HSTRING;

    // Respect left-handed mouse button swap (`SM_SWAPBUTTON`) and abort cleanly if the user
    // already released the primary button while WSL staging finished.
    // SAFETY: Pure Win32 queries with no pointer arguments or aliasing requirements.
    let primary_vk = unsafe {
        if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            VK_RBUTTON.0 as i32
        } else {
            VK_LBUTTON.0 as i32
        }
    };
    let primary_down = unsafe { GetAsyncKeyState(primary_vk) < 0 };
    if !primary_down {
        return Ok(false);
    }

    // Ensure OLE is initialized on this STA thread and balanced on drop.
    struct OleInitGuard(bool);
    impl Drop for OleInitGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: Matches the successful `OleInitialize(None)` call on this thread.
                unsafe { OleUninitialize() };
            }
        }
    }
    // SAFETY: `OleInitialize(None)` is safe to call on an STA thread; returns `S_FALSE` when
    // already initialized (still requires a matching `OleUninitialize`).
    let _ole_guard = OleInitGuard(unsafe { OleInitialize(None).is_ok() });

    let wide_path = HSTRING::from(prepared_path.as_os_str());
    // SAFETY: `wide_path` is a valid null-terminated UTF-16 `HSTRING` living for the call.
    let shell_item: IShellItem = unsafe {
        SHCreateItemFromParsingName(&wide_path, None)
            .with_context(|| format!("创建 Shell 拖拽对象失败: {}", prepared_path.display()))?
    };
    // SAFETY: `shell_item` is a valid COM `IShellItem` requesting its standard `IDataObject`.
    let data_object: IDataObject = unsafe {
        shell_item
            .BindToHandler(None, &BHID_DataObject)
            .context("绑定 Windows Shell IDataObject 失败")?
    };

    // Hand mouse capture cleanly from GPUI's Win32 window to Shell's OLE drag modal loop.
    // SAFETY: Releases Win32 mouse capture on the calling UI thread prior to `SHDoDragDrop`.
    unsafe {
        let _ = ReleaseCapture();
    }

    // SAFETY: Called on an OLE-initialized STA thread with a valid `IDataObject` and no GPUI borrows.
    let effect = unsafe {
        SHDoDragDrop(None, &data_object, None::<&IDropSource>, DROPEFFECT_COPY)
            .context("Windows OLE SHDoDragDrop 失败")?
    };
    Ok(effect.0 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_wsl_unc_and_strips_windows_verbatim_prefixes() {
        assert!(is_wsl_unc_path(Path::new(
            r"\\wsl.localhost\Ubuntu-24.04\home\dev\deck.pptx"
        )));
        assert!(is_wsl_unc_path(Path::new(
            r"\\?\UNC\wsl.localhost\Ubuntu-24.04\home\dev\deck.pptx"
        )));
        assert!(is_wsl_unc_path(Path::new(r"\\WSL$\Ubuntu\tmp\a.md")));
        assert!(!is_wsl_unc_path(Path::new(r"C:\Users\dev\deck.pptx")));
        assert!(!is_wsl_unc_path(Path::new("/home/dev/deck.pptx")));

        assert_eq!(
            strip_windows_verbatim(Path::new(r"\\?\C:\Users\dev\a.md")),
            PathBuf::from(r"C:\Users\dev\a.md")
        );
        assert_eq!(
            strip_windows_verbatim(Path::new(
                r"\\?\UNC\wsl.localhost\Ubuntu-24.04\home\dev\a.md"
            )),
            PathBuf::from(r"\\wsl.localhost\Ubuntu-24.04\home\dev\a.md")
        );
    }

    #[test]
    fn encodes_cf_hdrop_header_and_double_nul_utf16_path() {
        let bytes = encode_cf_hdrop_payload(Path::new(r"C:\temp\测试.md"));
        assert_eq!(&bytes[0..4], &20u32.to_le_bytes()); // pFiles = 20
        assert_eq!(&bytes[16..20], &1i32.to_le_bytes()); // fWide = TRUE
        let units: Vec<u16> = bytes[20..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        assert_eq!(&units[units.len() - 2..], &[0, 0]);
        let decoded = String::from_utf16(&units[..units.len() - 2]).unwrap();
        assert_eq!(decoded, r"C:\temp\测试.md");
    }

    #[test]
    fn encodes_file_uri_with_percent_escaping_for_spaces_and_cjk() {
        assert_eq!(
            encode_file_uri(Path::new("/tmp/my doc/汇报.pptx")),
            "file:///tmp/my%20doc/%E6%B1%87%E6%8A%A5.pptx"
        );
    }

    #[test]
    fn stages_file_preserving_exact_filename_and_reuses_identical_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("34-text-aigc-novel-check.md");
        fs::write(&src, b"hello world").unwrap();
        let meta = fs::metadata(&src).unwrap();
        let stage_root = tmp.path().join("stage");

        let staged1 = stage_file_preserving_name(&src, &meta, &stage_root).unwrap();
        assert_eq!(
            staged1.file_name().and_then(|n| n.to_str()),
            Some("34-text-aigc-novel-check.md")
        );
        assert_eq!(fs::read(&staged1).unwrap(), b"hello world");

        let staged2 = stage_file_preserving_name(&src, &meta, &stage_root).unwrap();
        assert_eq!(staged1, staged2);
    }

    #[test]
    fn encodes_bottom_up_cf_dib_with_alpha_composited_over_backdrop() {
        // 2x2 image: top-left opaque red, top-right transparent,
        // bottom-left 50% blue, bottom-right opaque green.
        let rgba = [
            255, 0, 0, 255, 0, 0, 0, 0, // row 0 (top)
            0, 0, 255, 128, 0, 255, 0, 255, // row 1 (bottom)
        ];
        let dib = encode_cf_dib_payload(2, 2, &rgba, (255, 255, 255)).unwrap();
        assert_eq!(dib.len(), 40 + 2 * 2 * 4);
        assert_eq!(&dib[0..4], &40u32.to_le_bytes()); // biSize
        assert_eq!(&dib[4..8], &2i32.to_le_bytes()); // biWidth
        assert_eq!(&dib[8..12], &2i32.to_le_bytes()); // biHeight (bottom-up)
        assert_eq!(&dib[14..16], &32u16.to_le_bytes()); // biBitCount
        // First written row in bottom-up DIB is row 1: [50% blue over white, opaque green]
        let row_bottom = &dib[40..48];
        // 50% blue (0,0,255,128) over white (255,255,255) -> r=127, g=127, b=255 -> BGRA [255,127,127,255]
        assert_eq!(row_bottom[0], 255);
        assert!((row_bottom[1] as i16 - 127).abs() <= 1);
        assert!((row_bottom[2] as i16 - 127).abs() <= 1);
        assert_eq!(row_bottom[3], 255);
        // Opaque green -> BGRA [0, 255, 0, 255]
        assert_eq!(&row_bottom[4..8], &[0, 255, 0, 255]);
        // Second written row is row 0: [opaque red, fully transparent -> white]
        let row_top = &dib[48..56];
        assert_eq!(&row_top[0..4], &[0, 0, 255, 255]);
        assert_eq!(&row_top[4..8], &[255, 255, 255, 255]);

        assert!(encode_cf_dib_payload(0, 2, &[], (255, 255, 255)).is_err());
        assert!(encode_cf_dib_payload(2, 2, &[0; 4], (255, 255, 255)).is_err());
    }
}
