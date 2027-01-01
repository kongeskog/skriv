//! Privacy-respecting, minisign-verified in-app updater powered by `gpui-updater`.
//!
//! Discovery uses the static signed manifest at GitHub Releases' `latest/download/latest.json`
//! (avoiding the unauthenticated GitHub REST API rate limit and sending zero device identifiers).

use std::path::PathBuf;

use gpui_kit::{AppContext as _, Context, Entity};
use gpui_updater::{
    EngineConfig, ErrorKind, StaticManifestSource, UpdateStatus, Updater, Verification, Version,
    VersionBinding,
};

use crate::i18n::{tr_fmt, tr_text};

/// Signed release manifest URL served directly from GitHub Releases (no REST API quota).
pub const MANIFEST_URL: &str =
    "https://github.com/kongeskog/skriv/releases/latest/download/latest.json";

/// Fallback GitHub Releases page for manual / package-manager-owned installs.
pub const RELEASES_URL: &str = "https://github.com/kongeskog/skriv/releases/latest";

/// Hardcoded minisign public key embedded in Skriv builds; private key lives only in release CI.
pub const MINISIGN_PUBLIC_KEY: &str = "RWQq1wtFvpMjR//KjLcx9GOl4A7J2WI6kyLFrQdu9YA1H0Y4x+iCLfpE";

pub const APP_ID: &str = "com.kongeskog.skriv";
pub const CHANNEL: &str = "stable";

/// Minimum 24 hours between background update checks.
pub const AUTO_CHECK_INTERVAL_MS: i64 = 24 * 60 * 60 * 1000;

/// Maximum download size allowed for a desktop release artifact (256 MiB).
const MAX_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;

pub const META_AUTO_UPDATE_CHECK: &str = "auto_update_check";
pub const META_LAST_UPDATE_CHECK_MS: &str = "last_update_check_ms";

/// Whether this build is allowed to replace itself in place.
/// Disabled in debug builds and when compiled without `--features self-update` (e.g. distro packages).
pub fn can_self_update() -> bool {
    cfg!(all(not(debug_assertions), feature = "self-update"))
}

fn target_os() -> &'static str {
    match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        _ => "linux",
    }
}

fn target_arch() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        other => other,
    }
}

fn target_format() -> &'static str {
    match std::env::consts::OS {
        "macos" => "dmg",
        "windows" => "exe",
        _ => "tar.gz",
    }
}

/// Construct the GPUI `Entity<Updater>` backed by Skriv's signed static manifest.
pub fn build_updater<T: 'static>(data_dir: PathBuf, cx: &mut Context<T>) -> Entity<Updater> {
    let current = Version::parse(env!("CARGO_PKG_VERSION"))
        .unwrap_or_else(|_| Version::new(0, 1, 0));

    let source = StaticManifestSource::new(MANIFEST_URL)
        .app_id(APP_ID)
        .channel(CHANNEL)
        .minisign_public_key(MINISIGN_PUBLIC_KEY)
        .os(target_os())
        .arch(target_arch())
        .format(target_format());

    let config = EngineConfig::new(current)
        .minisign_public_key(MINISIGN_PUBLIC_KEY)
        .verification(Verification::Strict)
        .version_binding(VersionBinding::Required)
        .max_download_size(MAX_DOWNLOAD_BYTES)
        .download_dir(data_dir.join("updates"));

    cx.new(|cx| Updater::new(source, config, cx))
}

/// Returns true if a background update check is due (at most once every 24h + deterministic jitter).
pub fn should_auto_check(last_check_ms: i64, now_ms: i64) -> bool {
    if last_check_ms <= 0 {
        return true;
    }
    now_ms.saturating_sub(last_check_ms) >= AUTO_CHECK_INTERVAL_MS
}

/// True when an error means the user should download/update manually (e.g. read-only install,
/// package-manager owned, or macOS App Translocation).
pub fn requires_manual_download(status: &UpdateStatus) -> bool {
    matches!(
        status,
        UpdateStatus::Errored(err)
            if matches!(
                err.kind(),
                ErrorKind::Location | ErrorKind::Permission | ErrorKind::Unsupported
            )
    )
}

/// Percentage (0–100) when total byte length is known.
pub fn progress_percent(downloaded: u64, total: Option<u64>) -> Option<u64> {
    total
        .filter(|t| *t > 0)
        .map(|tot| (downloaded.saturating_mul(100) / tot).min(100))
}

/// Concise, user-friendly status summary for the Settings Updates row.
pub fn status_summary(status: &UpdateStatus, current_ver: &str) -> String {
    match status {
        UpdateStatus::Idle | UpdateStatus::Checking => format!("v{current_ver}"),
        UpdateStatus::UpToDate => tr_fmt("v{} · Up to date", &[&current_ver]),
        UpdateStatus::Available(v) => tr_fmt("v{} available", &[&v]),
        UpdateStatus::Downloading { downloaded, total } => match total {
            Some(tot) if *tot > 0 => {
                let pct = ((*downloaded).saturating_mul(100) / *tot).min(100);
                let dl_mb = format!("{:.1}", *downloaded as f64 / (1024.0 * 1024.0));
                let tot_mb = format!("{:.1}", *tot as f64 / (1024.0 * 1024.0));
                tr_fmt(
                    "Downloading… {}% ({} / {} MB)",
                    &[&pct, &dl_mb, &tot_mb],
                )
            }
            _ => {
                let dl_mb = format!("{:.1}", *downloaded as f64 / (1024.0 * 1024.0));
                tr_fmt("Downloading… {} MB", &[&dl_mb])
            }
        },
        UpdateStatus::Installing => tr_text("Verifying signature & installing…").to_string(),
        UpdateStatus::Staged(v) => tr_fmt("v{} ready — restart to finish", &[&v]),
        UpdateStatus::Errored(err) => match err.kind() {
            ErrorKind::Location | ErrorKind::Permission | ErrorKind::Unsupported => {
                tr_text("Install manually from GitHub").to_string()
            }
            ErrorKind::Verification => tr_text("Signature verification failed").to_string(),
            ErrorKind::Network => {
                if err.message().contains("404") {
                    tr_text("No update manifest published yet").to_string()
                } else {
                    tr_text("Could not reach GitHub").to_string()
                }
            }
            ErrorKind::Metadata => tr_text("No update manifest published yet").to_string(),
            _ => err.message().to_string(),
        },
        _ => format!("v{current_ver}"),
    }
}
