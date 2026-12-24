//! Runtime profile & namespace isolation so development / sandbox builds never touch
//! production SQLite databases, OS keyring credentials, or temporary attachment directories.

use std::path::PathBuf;

const BASE_NAMESPACE: &str = "all-in-one";

/// Resolves the active application namespace:
/// - Explicit `AIO_PROFILE` env var (sanitized ASCII `[a-z0-9_-]`):
///   `"prod" | "release" | "default"` -> `"all-in-one"`; any other valid name -> `"all-in-one-<name>"`.
/// - Debug builds without `AIO_PROFILE`: `"all-in-one-dev"`.
/// - Release builds without `AIO_PROFILE`: `"all-in-one"`.
pub fn app_namespace() -> String {
    resolve_namespace(std::env::var("AIO_PROFILE").ok().as_deref(), cfg!(debug_assertions))
}

/// Returns a short uppercase badge label (`"DEV"`, `"SANDBOX"`, ...) when running in an
/// isolated non-production profile, or `None` for the production profile.
pub fn profile_badge() -> Option<String> {
    let ns = app_namespace();
    ns.strip_prefix("all-in-one-")
        .filter(|suffix| !suffix.is_empty())
        .map(|suffix| suffix.to_ascii_uppercase())
}

/// Root local data directory for the active profile (e.g. `%LOCALAPPDATA%\all-in-one`
/// in release or `%LOCALAPPDATA%\all-in-one-dev` in debug).
pub fn app_data_dir() -> PathBuf {
    dirs::data_local_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(app_namespace())
}

/// Namespaced OS keyring / DPAPI service identifier (e.g. `"all-in-one-dev.ssh"`).
pub fn keyring_service(component: &str) -> String {
    format!("{}.{component}", app_namespace())
}

fn resolve_namespace(env_profile: Option<&str>, is_debug: bool) -> String {
    if let Some(raw) = env_profile {
        let sanitized: String = raw
            .trim()
            .to_ascii_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .take(24)
            .collect();
        if matches!(sanitized.as_str(), "prod" | "release" | "default") {
            return BASE_NAMESPACE.to_owned();
        }
        if !sanitized.is_empty() {
            return format!("{BASE_NAMESPACE}-{sanitized}");
        }
    }
    if is_debug {
        format!("{BASE_NAMESPACE}-dev")
    } else {
        BASE_NAMESPACE.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolates_debug_and_custom_profiles_from_production_namespace() {
        assert_eq!(resolve_namespace(None, false), "all-in-one");
        assert_eq!(resolve_namespace(None, true), "all-in-one-dev");
        assert_eq!(resolve_namespace(Some("sandbox"), false), "all-in-one-sandbox");
        assert_eq!(resolve_namespace(Some("Dev"), false), "all-in-one-dev");
        assert_eq!(resolve_namespace(Some("prod"), true), "all-in-one");
        assert_eq!(resolve_namespace(Some("  ../bad! "), false), "all-in-one-bad");
        assert_eq!(resolve_namespace(Some("   "), true), "all-in-one-dev");
    }
}
