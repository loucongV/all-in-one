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
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result, bail};

use crate::env::resolve_wsl_symlink_host_path;

/// Maximum WSL file size copied into local Windows temp staging (200 MiB). Larger files are
/// passed through directly via their UNC path to avoid multi-second copies.
const MAX_WSL_STAGE_BYTES: u64 = 200 * 1024 * 1024;
/// Maximum cached staged-file buckets kept under `<temp>/aio-share`.
const MAX_STAGED_BUCKETS: usize = 64;

/// Strips Windows verbatim extended-length prefixes (`\\?\`, `\\?\UNC\`) so Shell & Clipboard
/// APIs receive standard paths (`C:\...` or `\\server\share\...`).
pub fn strip_windows_verbatim(path: &Path) -> PathBuf {
    let Some(raw) = path.to_str() else {
        return path.to_path_buf();
    };
    if let Some(unc) = raw
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| raw.strip_prefix(r"\\?\unc\"))
    {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

/// Returns `true` when `path` points into a WSL 9P UNC share (`\\wsl.localhost\...` or `\\wsl$\...`).
pub fn is_wsl_unc_path(path: &Path) -> bool {
    let Some(raw) = path.to_str() else {
        return false;
    };
    let clean = raw
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| raw.strip_prefix(r"\\?\unc\"))
        .map(|u| format!(r"\\{u}"))
        .unwrap_or_else(|| raw.to_owned());
    let lower = clean.to_ascii_lowercase();
    lower.starts_with(r"\\wsl.localhost\") || lower.starts_with(r"\\wsl$\")
}

/// Prepares a clean Windows-shareable path for OLE drag-and-drop or `CF_HDROP` clipboard transfer.
///
/// - Resolves WSL symlinks and strips `\\?\` / `\\?\UNC\` verbatim prefixes.
/// - For regular files residing on a WSL UNC share (`\\wsl.localhost\...` / `\\wsl$\...`), copies
///   the file into `<temp>/aio-share/<hash>/<original_filename>` (with mtime/size deduplication)
///   so apps like WeChat and DingTalk receive a local drive path with the exact original filename.
/// - Local drive files (`C:\...`) and directories are returned directly with zero copy.
pub fn prepare_windows_shareable_path(path: &Path, is_dir: bool) -> Result<PathBuf> {
    let resolved = resolve_wsl_symlink_host_path(path);
    let clean = strip_windows_verbatim(&resolved);
    let meta =
        fs::metadata(&clean).with_context(|| format!("无法访问目标路径: {}", clean.display()))?;

    if is_dir || meta.is_dir() || !is_wsl_unc_path(&clean) || meta.len() > MAX_WSL_STAGE_BYTES {
        return Ok(clean);
    }

    stage_file_preserving_name(&clean, &meta, &std::env::temp_dir().join("aio-share"))
}

fn stage_file_preserving_name(
    source: &Path,
    meta: &fs::Metadata,
    stage_root: &Path,
) -> Result<PathBuf> {
    let file_name = source
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && !n.contains(['/', '\\', '\0']))
        .unwrap_or("shared-file");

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
    let staged_path = bucket_dir.join(file_name);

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
    if let Err(err) = fs::copy(source, &tmp_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err)
            .with_context(|| format!("复制 WSL 文件到暂存目录失败: {}", source.display()));
    }
    let _ = fs::remove_file(&staged_path);
    if let Err(err) = fs::rename(&tmp_path, &staged_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).context("提交本地暂存文件失败");
    }
    prune_staged_buckets(stage_root, &bucket_name, MAX_STAGED_BUCKETS);
    Ok(staged_path)
}

fn prune_staged_buckets(stage_root: &Path, keep_name: &str, max_buckets: usize) {
    let Ok(rd) = fs::read_dir(stage_root) else {
        return;
    };
    let mut dirs: Vec<(std::time::SystemTime, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .filter_map(|entry| {
            let p = entry.path();
            if !p.is_dir() {
                return None;
            }
            if p.file_name().and_then(|n| n.to_str()) == Some(keep_name) {
                return None;
            }
            let modified = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(UNIX_EPOCH);
            Some((modified, p))
        })
        .collect();
    if dirs.len() < max_buckets {
        return;
    }
    dirs.sort_by_key(|(mtime, _)| *mtime);
    let remove_count = dirs.len().saturating_sub(max_buckets.saturating_sub(1));
    for (_, old_dir) in dirs.into_iter().take(remove_count) {
        let _ = fs::remove_dir_all(old_dir);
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
#[cfg_attr(target_os = "windows", allow(dead_code))]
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

    if !path.exists() {
        bail!("无法访问目标路径: {}", path.display());
    }
    let uri_list = format!("{}\r\n", encode_file_uri(path));

    let candidates: &[(&str, &[&str])] = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        &[
            ("wl-copy", &["--type", "text/uri-list"]),
            ("xclip", &["-selection", "clipboard", "-t", "text/uri-list"]),
            ("xsel", &["--clipboard", "--input"]),
        ]
    } else {
        &[
            ("xclip", &["-selection", "clipboard", "-t", "text/uri-list"]),
            ("wl-copy", &["--type", "text/uri-list"]),
            ("xsel", &["--clipboard", "--input"]),
        ]
    };

    for (bin, args) in candidates {
        let Ok(mut child) = Command::new(bin)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(uri_list.as_bytes());
        }
        if child.wait().is_ok_and(|s| s.success()) {
            return Ok(());
        }
    }
    bail!("未找到可用的剪贴板工具（请安装 wl-copy 或 xclip）")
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
    use windows::Win32::System::Ole::{DROPEFFECT_COPY, IDropSource};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, ReleaseCapture, VK_LBUTTON,
    };
    use windows::Win32::UI::Shell::{
        BHID_DataObject, IShellItem, SHCreateItemFromParsingName, SHDoDragDrop,
    };
    use windows::core::HSTRING;

    // Abort cleanly if the user already released the left button while staging finished.
    let left_down = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 };
    if !left_down {
        return Ok(false);
    }

    let wide_path = HSTRING::from(prepared_path.as_os_str());
    let shell_item: IShellItem = unsafe {
        SHCreateItemFromParsingName(&wide_path, None)
            .with_context(|| format!("创建 Shell 拖拽对象失败: {}", prepared_path.display()))?
    };
    let data_object: IDataObject = unsafe {
        shell_item
            .BindToHandler(None, &BHID_DataObject)
            .context("绑定 Windows Shell IDataObject 失败")?
    };

    // Hand mouse capture cleanly from GPUI's Win32 window to Shell's OLE drag modal loop.
    unsafe {
        let _ = ReleaseCapture();
    }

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
}
