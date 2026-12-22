use std::backtrace::Backtrace;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::panic::PanicHookInfo;
use std::path::PathBuf;
use std::sync::Once;
use tracing_subscriber::EnvFilter;

static INIT: Once = Once::new();

pub fn init_logging() {
    INIT.call_once(|| {
        let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            EnvFilter::new(
                "info,aio_platform=debug,aio_agent_agy=debug,aio_workbench=debug,aio_app=debug",
            )
        });
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_target(true)
            .try_init();

        install_panic_hook();
    });
}

/// Returns the persistent crash log path for the active profile
/// (e.g. `%LOCALAPPDATA%\all-in-one-dev\crash-panic.log`).
pub fn crash_panic_log_path() -> PathBuf {
    crate::profile::app_data_dir().join("crash-panic.log")
}

/// Installs a panic hook that persists panic payload, location, thread name, and a forced
/// backtrace to disk before chaining the default hook. On Windows GUI builds
/// (`windows_subsystem = "windows"`), panics inside Win32 `WndProc` callbacks abort before
/// stderr is visible, so writing directly to `crash-panic.log` preserves actionable diagnostics.
fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        record_panic_to_log(info);
        prev(info);
    }));
}

fn format_panic_payload(info: &PanicHookInfo<'_>) -> String {
    if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_owned()
    }
}

fn record_panic_to_log(info: &PanicHookInfo<'_>) {
    let ts = chrono::Local::now().to_rfc3339();
    let thread = std::thread::current();
    let thread_name = thread.name().unwrap_or("unnamed");
    let location = info
        .location()
        .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
        .unwrap_or_else(|| "<unknown>".to_owned());
    let payload = format_panic_payload(info);
    let backtrace = Backtrace::force_capture();

    let entry = format!(
        "=== PANIC [{ts}] thread={thread_name} location={location} ===\nmessage: {payload}\nbacktrace:\n{backtrace}\n"
    );

    tracing::error!(thread = thread_name, location = %location, "panic: {payload}");

    let log_path = crash_panic_log_path();
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = file.write_all(entry.as_bytes());
        let _ = file.flush();
    }
}
