//! Otomatik sürüm denetimi ve platforma özgü kendi kendini güncelleme (GitHub Releases).

use crate::t;
use eframe::egui;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES_API: &str = "https://api.github.com/repos/cilek14/fm27-trainer/releases/latest";
pub const RELEASES_PAGE: &str = "https://github.com/cilek14/fm27-trainer/releases/latest";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub notes: String,
    pub html_url: String,
    pub asset: Option<ReleaseAsset>,
}

#[derive(Clone, Debug)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Downloading { version: String },
    Applying { version: String },
    InstalledManual { message: String },
    Error(String),
}

pub enum InstallOutcome {
    Restarting,
    Manual { message: String },
}

pub struct UpdaterState {
    pub status: UpdateStatus,
    pub last_install_failed: bool,
    startup_checked: bool,
    rx_check: Option<mpsc::Receiver<Result<Option<ReleaseInfo>, String>>>,
    rx_install: Option<mpsc::Receiver<Result<InstallOutcome, String>>>,
}

impl Default for UpdaterState {
    fn default() -> Self {
        Self {
            status: UpdateStatus::Idle,
            last_install_failed: false,
            startup_checked: false,
            rx_check: None,
            rx_install: None,
        }
    }
}

pub(crate) fn append_update_log(updates_dir: &Path, msg: &str) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(updates_dir);
    let log_path = updates_dir.join("update.log");
    let truncate = std::fs::metadata(&log_path)
        .map(|m| m.len() > 65_536)
        .unwrap_or(false);
    let file_res = if truncate {
        std::fs::File::create(&log_path)
    } else {
        std::fs::OpenOptions::new().create(true).append(true).open(&log_path)
    };
    if let Ok(mut f) = file_res {
        let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let _ = writeln!(f, "[{ts}] {msg}");
    }
}

pub(crate) fn should_skip_auto_install(updates_dir: &Path, target_version: &str) -> bool {
    let marker = updates_dir.join("last_auto_attempt.txt");
    std::fs::read_to_string(marker)
        .map(|s| s.trim() == target_version.trim())
        .unwrap_or(false)
}

pub(crate) fn record_auto_attempt(updates_dir: &Path, target_version: &str) {
    if std::fs::create_dir_all(updates_dir).is_ok() {
        let _ = std::fs::write(updates_dir.join("last_auto_attempt.txt"), target_version.trim());
    }
}

pub(crate) fn clear_auto_attempt(updates_dir: &Path) {
    let _ = std::fs::remove_file(updates_dir.join("last_auto_attempt.txt"));
}

#[cfg(windows)]
fn cleanup_stale_old_exe() {
    let Ok(raw_exe) = std::env::current_exe() else { return };
    let exe = strip_verbatim_prefix(raw_exe);
    let Some(parent) = exe.parent() else { return };
    let Some(name) = exe.file_name().and_then(|n| n.to_str()) else { return };
    let prefix = format!("{name}.old");
    let Ok(entries) = std::fs::read_dir(parent) else { return };
    let stale: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n == prefix || n.starts_with(&format!("{prefix}.")))
        })
        .collect();
    if stale.is_empty() {
        return;
    }
    for _ in 0..20 {
        let mut all_gone = true;
        for p in &stale {
            if p.exists() && std::fs::remove_file(p).is_err() {
                all_gone = false;
            }
        }
        if all_gone {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

impl UpdaterState {
    pub fn busy(&self) -> bool {
        self.rx_check.is_some() || self.rx_install.is_some()
    }

    pub fn available_version(&self) -> Option<&str> {
        match &self.status {
            UpdateStatus::Available(info) => Some(info.version.as_str()),
            _ => None,
        }
    }

    pub fn start_check(&mut self, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        self.last_install_failed = false;
        self.status = UpdateStatus::Checking;
        let (tx, rx) = mpsc::channel();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let res = fetch_latest_release();
            let _ = tx.send(res);
            ctx2.request_repaint();
        });
        self.rx_check = Some(rx);
    }

    pub fn start_install(&mut self, ctx: &egui::Context, info: ReleaseInfo) {
        if self.rx_install.is_some() {
            return;
        }
        self.last_install_failed = false;
        self.status = UpdateStatus::Downloading {
            version: info.version.clone(),
        };
        let (tx, rx) = mpsc::channel();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let res = download_and_install(&info);
            let _ = tx.send(res);
            ctx2.request_repaint();
        });
        self.rx_install = Some(rx);
    }

    pub fn tick(&mut self, ctx: &egui::Context, auto_update: bool) {
        if !self.startup_checked {
            self.startup_checked = true;
            if std::env::var_os("FM27_SNAPSHOT").is_none() {
                #[cfg(windows)]
                std::thread::spawn(cleanup_stale_old_exe);
                self.start_check(ctx);
            }
        }

        if let Some(res) = self.rx_check.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.rx_check = None;
            match res {
                Ok(Some(info)) => {
                    let has_asset = info.asset.is_some();
                    self.status = UpdateStatus::Available(info.clone());
                    if auto_update && has_asset {
                        let updates_dir = crate::data_dir().join("updates");
                        if should_skip_auto_install(&updates_dir, &info.version) {
                            append_update_log(
                                &updates_dir,
                                &format!(
                                    "Skipping automatic update to v{} (previous attempt did not complete); manual install remains available.",
                                    info.version
                                ),
                            );
                        } else {
                            record_auto_attempt(&updates_dir, &info.version);
                            self.start_install(ctx, info);
                        }
                    }
                }
                Ok(None) => {
                    clear_auto_attempt(&crate::data_dir().join("updates"));
                    self.status = UpdateStatus::UpToDate;
                }
                Err(e) => {
                    self.status = UpdateStatus::Error(e);
                }
            }
        }

        if let Some(res) = self.rx_install.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.rx_install = None;
            match res {
                Ok(InstallOutcome::Restarting) => {
                    let version = match &self.status {
                        UpdateStatus::Downloading { version } | UpdateStatus::Applying { version } => {
                            version.clone()
                        }
                        _ => CURRENT_VERSION.to_string(),
                    };
                    self.status = UpdateStatus::Applying { version };
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Ok(InstallOutcome::Manual { message }) => {
                    self.status = UpdateStatus::InstalledManual { message };
                }
                Err(e) => {
                    self.last_install_failed = true;
                    append_update_log(&crate::data_dir().join("updates"), &format!("Install error: {e}"));
                    self.status = UpdateStatus::Error(e);
                }
            }
        }
    }
}

/// `"v1.2.0"` veya `"1.2.0-beta.1"` biçimindeki sürüm dizgesini ayrıştırır.
pub fn parse_semver(s: &str) -> Option<(u64, u64, u64, bool)> {
    let trimmed = s.trim().trim_start_matches(['v', 'V']);
    if trimmed.is_empty() {
        return None;
    }
    let (core, is_pre) = match trimmed.split_once('-') {
        Some((c, _)) => (c, true),
        None => (trimmed, false),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = match parts.next() {
        Some(p) => p.parse::<u64>().ok()?,
        None => 0,
    };
    Some((major, minor, patch, is_pre))
}

pub fn is_newer(remote: &str, current: &str) -> bool {
    let (Some(r), Some(c)) = (parse_semver(remote), parse_semver(current)) else {
        return false;
    };
    if (r.0, r.1, r.2) != (c.0, c.1, c.2) {
        return (r.0, r.1, r.2) > (c.0, c.1, c.2);
    }
    !r.3 && c.3
}

/// Güncelleme paketinin seçildiği sistem.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Windows,
    MacOs,
    /// Linux: `FM27-Training-Assistant-Linux-<arch>.tar.gz`, `arch` = `std::env::consts::ARCH` (ör. x86_64)
    Linux { arch: &'static str },
    Other,
}

impl Platform {
    pub const CURRENT: Platform = if cfg!(windows) {
        Platform::Windows
    } else if cfg!(target_os = "macos") {
        Platform::MacOs
    } else if cfg!(target_os = "linux") {
        Platform::Linux { arch: std::env::consts::ARCH }
    } else {
        Platform::Other
    };
}

/// Linux paketi: adında "linux" geçen `.tar.gz`/`.tgz`. Mimari adda varsa (x86_64/amd64, aarch64/arm64)
/// bu sistemle uyuşmalı; mimarisiz ad da kabul edilir ama uyuşan mimari önce gelir.
fn pick_linux_asset(assets: &[ReleaseAsset], arch: &str) -> Option<ReleaseAsset> {
    const ARCHES: [(&str, &[&str]); 2] = [("x86_64", &["x86_64", "amd64", "x64"]), ("aarch64", &["aarch64", "arm64"])];
    let mut best: Option<(u8, &ReleaseAsset)> = None;
    for a in assets {
        let lower = a.name.to_ascii_lowercase();
        if !lower.contains("linux") || !(lower.ends_with(".tar.gz") || lower.ends_with(".tgz")) {
            continue;
        }
        let named: Vec<&str> = ARCHES.iter().filter(|(_, alias)| alias.iter().any(|x| lower.contains(x))).map(|(k, _)| *k).collect();
        let score = if named.is_empty() {
            1
        } else if named.contains(&arch) {
            2
        } else {
            continue;
        };
        if best.is_none_or(|(bs, _)| score > bs) {
            best = Some((score, a));
        }
    }
    best.map(|(_, a)| a.clone())
}

pub fn pick_asset_for_platform(assets: &[ReleaseAsset], platform: Platform) -> Option<ReleaseAsset> {
    if let Platform::Linux { arch } = platform {
        return pick_linux_asset(assets, arch);
    }
    if platform == Platform::Windows {
        let mut best_zip: Option<(u8, &ReleaseAsset)> = None;
        let mut best_exe: Option<(u8, &ReleaseAsset)> = None;
        for a in assets {
            let lower = a.name.to_ascii_lowercase();
            if lower.contains("macos") || lower.contains("darwin") || lower.ends_with(".dmg") {
                continue;
            }
            if lower.ends_with(".zip") {
                let score = if lower.contains("windows") {
                    3
                } else if lower.contains("assistant") || lower.contains("trainer") {
                    2
                } else {
                    1
                };
                if best_zip.is_none_or(|(bs, _)| score > bs) {
                    best_zip = Some((score, a));
                }
            } else if lower.ends_with(".exe") {
                let score = if lower.contains("assistant") || lower.contains("trainer") { 2 } else { 1 };
                if best_exe.as_ref().is_none_or(|(bs, _)| score > *bs) {
                    best_exe = Some((score, a));
                }
            }
        }
        return best_zip.map(|(_, a)| a.clone()).or_else(|| best_exe.map(|(_, a)| a.clone()));
    }

    if platform == Platform::MacOs {
        let mut best_dmg: Option<(u8, &ReleaseAsset)> = None;
        let mut best_zip: Option<(u8, &ReleaseAsset)> = None;
        for a in assets {
            let lower = a.name.to_ascii_lowercase();
            if lower.ends_with(".dmg") {
                let score = if lower.contains("assistant") || lower.contains("trainer") { 2 } else { 1 };
                if best_dmg.is_none_or(|(bs, _)| score > bs) {
                    best_dmg = Some((score, a));
                }
            } else if lower.ends_with(".zip") && (lower.contains("macos") || lower.contains("darwin")) {
                let score = if lower.contains("assistant") || lower.contains("trainer") { 2 } else { 1 };
                if best_zip.is_none_or(|(bs, _)| score > bs) {
                    best_zip = Some((score, a));
                }
            }
        }
        return best_dmg.map(|(_, a)| a.clone()).or_else(|| best_zip.map(|(_, a)| a.clone()));
    }

    None
}

pub fn parse_release_json(raw: &str, platform: Platform) -> Result<ReleaseInfo, String> {
    let v: Value = serde_json::from_str(raw).map_err(|e| {
        t!(
            format!("JSON-fout: {e}"),
            format!("JSON error: {e}"),
            format!("JSON hatası: {e}")
        )
    })?;
    if v.get("draft").and_then(|d| d.as_bool()) == Some(true) {
        return Err(t!(
            "Conceptversie overgeslagen.",
            "Draft release skipped.",
            "Taslak sürüm atlandı."
        )
        .into());
    }
    let tag = v
        .get("tag_name")
        .and_then(|s| s.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            t!(
                "Geen versietag gevonden.",
                "Release tag not found.",
                "Sürüm etiketi bulunamadı."
            )
            .to_string()
        })?
        .to_string();
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    if parse_semver(&version).is_none() {
        return Err(t!(
            format!("Ongeldig versienummer: {tag}"),
            format!("Invalid version format: {tag}"),
            format!("Geçersiz sürüm biçimi: {tag}")
        ));
    }
    let notes = v
        .get("body")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let html_url = v
        .get("html_url")
        .and_then(|s| s.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(RELEASES_PAGE)
        .to_string();

    let mut assets = Vec::new();
    if let Some(arr) = v.get("assets").and_then(|a| a.as_array()) {
        for item in arr {
            let Some(name) = item.get("name").and_then(|s| s.as_str()) else { continue };
            let Some(url) = item.get("browser_download_url").and_then(|s| s.as_str()) else { continue };
            let size = item.get("size").and_then(|n| n.as_u64()).unwrap_or(0);
            assets.push(ReleaseAsset {
                name: name.to_string(),
                url: url.to_string(),
                size,
            });
        }
    }

    let asset = pick_asset_for_platform(&assets, platform);
    Ok(ReleaseInfo {
        tag,
        version,
        notes,
        html_url,
        asset,
    })
}

fn new_curl_cmd() -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn fetch_latest_release() -> Result<Option<ReleaseInfo>, String> {
    let out = new_curl_cmd()
        .args([
            "-fsSL",
            "--max-time",
            "15",
            "-H",
            "Accept: application/vnd.github+json",
            "-A",
            "FM27-Training-Assistant",
            RELEASES_API,
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            t!(
                format!("Kon curl niet starten: {e}"),
                format!("Failed to start curl: {e}"),
                format!("curl başlatılamadı: {e}")
            )
        })?;

    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            t!(
                format!("Updatecheck mislukt (code {:?})", out.status.code()),
                format!("Update check failed (code {:?})", out.status.code()),
                format!("Güncelleme denetimi başarısız (kod {:?})", out.status.code())
            )
        } else {
            err
        });
    }

    let body = String::from_utf8_lossy(&out.stdout);
    let info = parse_release_json(&body, Platform::CURRENT)?;
    if is_newer(&info.version, CURRENT_VERSION) {
        Ok(Some(info))
    } else {
        Ok(None)
    }
}

fn download_and_install(info: &ReleaseInfo) -> Result<InstallOutcome, String> {
    let asset = info.asset.as_ref().ok_or_else(|| {
        t!(
            "Geen geschikt pakket gevonden voor dit platform.",
            "No suitable release package found for this platform.",
            "Bu platform için uygun sürüm dosyası bulunamadı."
        )
        .to_string()
    })?;

    let updates_dir = crate::data_dir().join("updates");
    std::fs::create_dir_all(&updates_dir).map_err(|e| {
        t!(
            format!("Kon updatemap niet maken: {e}"),
            format!("Could not create updates folder: {e}"),
            format!("Güncelleme klasörü oluşturulamadı: {e}")
        )
    })?;

    let safe_name: String = asset
        .name
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .collect();
    let dl_path = updates_dir.join(&safe_name);
    let tmp_path = updates_dir.join(format!("{safe_name}.part"));
    let _ = std::fs::remove_file(&tmp_path);

    let out = new_curl_cmd()
        .args([
            "-fsSL",
            "--max-time",
            "120",
            "-A",
            "FM27-Training-Assistant",
            "-o",
        ])
        .arg(&tmp_path)
        .arg(&asset.url)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            t!(
                format!("Kon download niet starten: {e}"),
                format!("Could not start download: {e}"),
                format!("İndirme başlatılamadı: {e}")
            )
        })?;

    if !out.status.success() {
        let _ = std::fs::remove_file(&tmp_path);
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            t!(
                "Updatebestand downloaden mislukt.",
                "Failed to download update file.",
                "Güncelleme dosyası indirilemedi."
            )
            .to_string()
        } else {
            err
        });
    }

    let meta = std::fs::metadata(&tmp_path).map_err(|e| {
        t!(
            format!("Kon gedownload bestand niet lezen: {e}"),
            format!("Could not read downloaded file: {e}"),
            format!("İndirilen dosya okunamadı: {e}")
        )
    })?;
    if meta.len() < 200_000 {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(t!(
            format!("Gedownload bestand te klein ({} bytes).", meta.len()),
            format!("Downloaded file smaller than expected ({} bytes).", meta.len()),
            format!("İndirilen dosya beklenenden küçük ({} bayt).", meta.len())
        ));
    }

    let mut hdr = [0u8; 4];
    {
        use std::io::Read;
        let mut f = std::fs::File::open(&tmp_path).map_err(|e| {
            t!(
                format!("Kon bestand niet controleren: {e}"),
                format!("Could not verify downloaded file: {e}"),
                format!("Dosya doğrulanamadı: {e}")
            )
        })?;
        let n = f.read(&mut hdr).map_err(|e| {
            t!(
                format!("Kon header niet lezen: {e}"),
                format!("Could not read file header: {e}"),
                format!("Başlık okunamadı: {e}")
            )
        })?;
        if n < 2 {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(t!(
                "Beschadigd updatepakket.",
                "Corrupted update package.",
                "Bozuk güncelleme paketi."
            )
            .into());
        }
    }

    let lower = safe_name.to_ascii_lowercase();
    if lower.ends_with(".zip") && hdr != [b'P', b'K', 0x03, 0x04] {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(t!(
            "Ongeldig ZIP-archief gedownload.",
            "Downloaded ZIP archive is invalid.",
            "İndirilen ZIP arşivi geçersiz."
        )
        .into());
    }
    if (lower.ends_with(".tar.gz") || lower.ends_with(".tgz")) && hdr[..2] != [0x1f, 0x8b] {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(t!(
            "Ongeldig tar.gz-archief gedownload.",
            "Downloaded tar.gz archive is invalid.",
            "İndirilen tar.gz arşivi geçersiz."
        )
        .into());
    }
    if lower.ends_with(".exe") && &hdr[..2] != b"MZ" {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(t!(
            "Ongeldig EXE-bestand gedownload.",
            "Downloaded EXE file is invalid.",
            "İndirilen EXE dosyası geçersiz."
        )
        .into());
    }

    let _ = std::fs::remove_file(&dl_path);
    std::fs::rename(&tmp_path, &dl_path).map_err(|e| {
        t!(
            format!("Kon bestand niet verplaatsen: {e}"),
            format!("Could not move downloaded file: {e}"),
            format!("Dosya taşınamadı: {e}")
        )
    })?;

    #[cfg(windows)]
    {
        install_windows(&dl_path, &updates_dir)
    }

    #[cfg(target_os = "macos")]
    {
        install_macos(&dl_path, &updates_dir)
    }

    #[cfg(target_os = "linux")]
    {
        install_linux(&dl_path, &updates_dir)
    }

    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = (dl_path, updates_dir);
        Err(t!(
            "Automatisch installeren wordt op dit systeem niet ondersteund.",
            "Automatic installation is not supported on this platform.",
            "Bu platformda otomatik yükleme desteklenmiyor."
        )
        .into())
    }
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn strip_verbatim_prefix(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\")
        && !rest.to_ascii_uppercase().starts_with(r"UNC\")
    {
        return PathBuf::from(rest);
    }
    p
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn old_exe_path(exe: &Path) -> PathBuf {
    let mut os = exe.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

#[cfg(windows)]
/// Güncelleme arşivindeki exe. Bridge DLL'i burada aranmaz: exe'ye gömülü olanı `bridge_install` kurar.
fn find_extracted_files(dir: &Path) -> Option<PathBuf> {
    let mut best_exe: Option<(u8, PathBuf)> = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&cur) else { continue };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".exe") && !lower.contains("unins") {
                let score = if lower.contains("assistant") || lower.contains("trainer") { 2 } else { 1 };
                if best_exe.as_ref().is_none_or(|(bs, _)| score > *bs) {
                    best_exe = Some((score, p));
                }
            }
        }
    }
    best_exe.map(|(_, p)| p)
}

#[cfg(windows)]
pub(crate) fn extract_zip_windows(dl_path: &Path, staging: &Path, updates_dir: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let _ = std::fs::remove_dir_all(staging);
    std::fs::create_dir_all(staging).map_err(|e| {
        t!(
            format!("Tijdelijke map niet aangemaakt: {e}"),
            format!("Could not create temp folder: {e}"),
            format!("Geçici klasör oluşturulamadı: {e}")
        )
    })?;

    // tar.exe yol argümanlarını ANSI kod sayfasıyla alır: kullanıcı adında kod sayfası dışı bir harf varsa
    // (İngilizce Windows'ta "Şükrü") mutlak yolu açamaz. Aynı klasördeyse oradan çalıştır ve yalnızca adları ver;
    // çalışma klasörü Windows'a Unicode olarak gider.
    let mut cmd = Command::new("tar.exe");
    match (dl_path.parent(), staging.parent(), dl_path.file_name(), staging.file_name()) {
        (Some(a), Some(b), Some(zip), Some(out)) if a == b => {
            cmd.current_dir(a).arg("-xf").arg(zip).arg("-C").arg(out);
        }
        _ => {
            cmd.arg("-xf").arg(dl_path).arg("-C").arg(staging);
        }
    }
    let out = cmd
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            append_update_log(updates_dir, &format!("tar.exe failed to start: {e}"));
            t!(
                "ZIP-archief kon niet worden uitgepakt.",
                "Could not extract ZIP archive.",
                "ZIP arşivi açılamadı."
            )
            .to_string()
        })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        append_update_log(updates_dir, &format!("tar.exe extract failed ({:?}): {err}", out.status.code()));
        return Err(t!(
            "ZIP-archief kon niet worden uitgepakt.",
            "Could not extract ZIP archive.",
            "ZIP arşivi açılamadı."
        )
        .into());
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn verify_windows_exe_min(path: &Path, min_size: u64) -> Result<u64, String> {
    use std::io::Read;
    let meta = std::fs::metadata(path).map_err(|e| {
        t!(
            format!("Kon bestand niet controleren: {e}"),
            format!("Could not verify downloaded file: {e}"),
            format!("Dosya doğrulanamadı: {e}")
        )
    })?;
    if meta.len() < min_size {
        return Err(t!(
            format!("Gedownload bestand te klein ({} bytes).", meta.len()),
            format!("Downloaded file smaller than expected ({} bytes).", meta.len()),
            format!("İndirilen dosya beklenenden küçük ({} bayt).", meta.len())
        ));
    }
    let mut hdr = [0u8; 2];
    let mut f = std::fs::File::open(path).map_err(|e| {
        t!(
            format!("Kon bestand niet openen: {e}"),
            format!("Could not open update file: {e}"),
            format!("Güncelleme dosyası açılamadı: {e}")
        )
    })?;
    if f.read_exact(&mut hdr).is_err() || &hdr != b"MZ" {
        return Err(t!(
            "Ongeldig EXE-bestand gedownload.",
            "Downloaded EXE file is invalid.",
            "İndirilen EXE dosyası geçersiz."
        )
        .into());
    }
    Ok(meta.len())
}

#[cfg(windows)]
pub(crate) fn replace_running_exe_windows(current_exe: &Path, new_exe: &Path, min_size: u64) -> Result<PathBuf, String> {
    let expected_len = verify_windows_exe_min(new_exe, min_size)?;

    let mut old_exe = old_exe_path(current_exe);
    if old_exe.exists() && std::fs::remove_file(&old_exe).is_err() {
        let mut alt = current_exe.as_os_str().to_os_string();
        alt.push(format!(".old.{}", std::process::id()));
        old_exe = PathBuf::from(alt);
    }

    std::fs::rename(current_exe, &old_exe).map_err(|e| format!("rename failed: {e}"))?;

    let mut copy_err: Option<String> = None;
    for attempt in 0..10 {
        match std::fs::copy(new_exe, current_exe) {
            Ok(written) if written == expected_len && verify_windows_exe_min(current_exe, min_size).is_ok() => {
                return Ok(old_exe);
            }
            Ok(written) => {
                copy_err = Some(format!("incomplete copy ({written} != {expected_len} bytes)"));
            }
            Err(e) => {
                copy_err = Some(e.to_string());
            }
        }
        if attempt < 9 {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
    }

    let _ = std::fs::remove_file(current_exe);
    let _ = std::fs::rename(&old_exe, current_exe);
    let reason = copy_err.unwrap_or_else(|| "unknown copy error".to_string());
    Err(t!(
        format!("Kon update niet kopiëren: {reason}"),
        format!("Could not copy update executable: {reason}"),
        format!("Güncelleme dosyası kopyalanamadı: {reason}")
    ))
}

#[cfg(windows)]
fn install_windows(dl_path: &Path, updates_dir: &Path) -> Result<InstallOutcome, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

    let raw_exe = std::env::current_exe().map_err(|e| {
        t!(
            format!("App-pad niet gevonden: {e}"),
            format!("Could not locate current executable: {e}"),
            format!("Uygulama yolu alınamadı: {e}")
        )
    })?;
    let current_exe = strip_verbatim_prefix(raw_exe);
    let parent = current_exe.parent().unwrap_or_else(|| Path::new("."));
    {
        let probe = parent.join(".fm27_update_probe");
        if std::fs::write(&probe, b"").is_ok() {
            let _ = std::fs::remove_file(&probe);
        } else {
            append_update_log(updates_dir, &format!("Folder not writable: {}", parent.display()));
            let _ = Command::new("explorer.exe")
                .arg(format!("/select,{}", dl_path.display()))
                .spawn();
            return Ok(InstallOutcome::Manual {
                message: t!(
                    format!("Geen schrijfrechten in deze map; updatepakket gedownload: {}", dl_path.display()),
                    format!("No write permission in this folder; update downloaded and opened: {}", dl_path.display()),
                    format!("Bu klasöre yazma izni yok; güncelleme paketi indirildi ve açıldı: {}", dl_path.display())
                ),
            });
        }
    }

    let staging = updates_dir.join("staging");
    let lower = dl_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let is_zip = lower.ends_with(".zip");

    let src_exe = if is_zip {
        extract_zip_windows(dl_path, &staging, updates_dir)?;
        find_extracted_files(&staging).ok_or_else(|| {
            t!(
                "Geen .exe gevonden in het update-archief.",
                "No .exe found inside the update archive.",
                "Güncelleme arşivinde .exe bulunamadı."
            )
            .to_string()
        })?
    } else {
        dl_path.to_path_buf()
    };

    append_update_log(
        updates_dir,
        &format!("Applying Windows update from {} -> {}", src_exe.display(), current_exe.display()),
    );

    match replace_running_exe_windows(&current_exe, &src_exe, 200_000) {
        Ok(old_exe) => {
            // bridge DLL'ini yeni exe ilk açılışta kendisi günceller (bridge_install, gömülü DLL)
            if is_zip {
                let _ = std::fs::remove_dir_all(&staging);
            }
            let _ = std::fs::remove_file(dl_path);

            let mut child = match Command::new(&current_exe)
                .current_dir(parent)
                .creation_flags(CREATE_NEW_PROCESS_GROUP)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(c) => c,
                Err(e) => {
                    append_update_log(updates_dir, &format!("Direct relaunch spawn failed: {e}"));
                    let _ = std::fs::remove_file(&current_exe);
                    let _ = std::fs::rename(&old_exe, &current_exe);
                    return Err(t!(
                        format!("Kon nieuwe versie niet starten: {e}"),
                        format!("Could not launch new version: {e}"),
                        format!("Yeni sürüm başlatılamadı: {e}")
                    ));
                }
            };

            std::thread::sleep(std::time::Duration::from_millis(250));
            if let Ok(Some(status)) = child.try_wait()
                && !status.success()
            {
                append_update_log(updates_dir, &format!("New executable exited immediately: {status}"));
                let _ = std::fs::remove_file(&current_exe);
                let _ = std::fs::rename(&old_exe, &current_exe);
                return Err(t!(
                    format!("Nieuwe versie sloot direct af ({status})."),
                    format!("New version exited immediately ({status})."),
                    format!("Yeni sürüm hemen kapandı ({status}).")
                ));
            }

            append_update_log(
                updates_dir,
                &format!("New executable launched (pid={}); closing old instance.", child.id()),
            );
            Ok(InstallOutcome::Restarting)
        }
        Err(err) if err.starts_with("rename failed:") && current_exe.exists() => {
            append_update_log(updates_dir, &format!("In-place rename unavailable ({err}); opening downloaded package."));
            let _ = Command::new("explorer.exe")
                .arg(format!("/select,{}", dl_path.display()))
                .spawn();
            Ok(InstallOutcome::Manual {
                message: t!(
                    format!("Update gedownload en geopend: {}", dl_path.display()),
                    format!("Update downloaded and opened: {}", dl_path.display()),
                    format!("Güncelleme indirildi ve açıldı: {}", dl_path.display())
                ),
            })
        }
        Err(err) => {
            append_update_log(updates_dir, &format!("In-place replacement failed: {err}"));
            Err(err)
        }
    }
}

#[cfg(target_os = "macos")]
fn sh_escape(p: &Path) -> String {
    format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"))
}

#[cfg(target_os = "macos")]
fn install_macos(dl_path: &Path, updates_dir: &Path) -> Result<InstallOutcome, String> {
    use std::os::unix::process::CommandExt;

    let current_exe = std::env::current_exe().ok();
    let app_bundle = current_exe.as_ref().and_then(|exe| {
        exe.ancestors()
            .find(|p| p.extension().and_then(|e| e.to_str()) == Some("app"))
            .map(Path::to_path_buf)
    });
    let is_dmg = dl_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("dmg"));

    if is_dmg {
        if let Some(target_app) = app_bundle {
            if target_app.to_string_lossy().contains("/AppTranslocation/") {
                append_update_log(
                    updates_dir,
                    &format!("App is running under AppTranslocation ({}); opening DMG manually.", target_app.display()),
                );
            } else if let Some(parent) = target_app.parent() {
                let probe = parent.join(".fm27_update_probe");
                if std::fs::write(&probe, b"").is_ok() {
                    let _ = std::fs::remove_file(&probe);
                    let mnt = updates_dir.join("dmg_mount");
                    let sh = updates_dir.join("apply_update.sh");
                    let log_path = updates_dir.join("update.log");
                    let pid = std::process::id();
                    let script = format!(
                        "#!/bin/sh\n\
                         PID={pid}\n\
                         LOG={log}\n\
                         log() {{ printf '[%s] %s\\n' \"$(date '+%Y-%m-%d %H:%M:%S')\" \"$1\" >> \"$LOG\"; }}\n\
                         i=0\n\
                         while kill -0 $PID 2>/dev/null && [ $i -lt 60 ]; do\n\
                           sleep 0.25\n\
                           i=$((i+1))\n\
                         done\n\
                         sleep 0.2\n\
                         MNT={mnt}\n\
                         DMG={dmg}\n\
                         TARGET={target}\n\
                         NEW_APP=\"$TARGET.new\"\n\
                         OLD_APP=\"$TARGET.old\"\n\
                         rm -rf \"$MNT\" \"$NEW_APP\"\n\
                         mkdir -p \"$MNT\"\n\
                         COPIED=0\n\
                         if hdiutil attach -nobrowse -quiet -mountpoint \"$MNT\" \"$DMG\"; then\n\
                           SRC_APP=$(find \"$MNT\" -maxdepth 1 -name '*.app' | head -n 1)\n\
                           if [ -n \"$SRC_APP\" ] && cp -R \"$SRC_APP\" \"$NEW_APP\"; then\n\
                             rm -rf \"$OLD_APP\"\n\
                             if [ ! -e \"$TARGET\" ] || mv \"$TARGET\" \"$OLD_APP\"; then\n\
                               if mv \"$NEW_APP\" \"$TARGET\"; then\n\
                                 rm -rf \"$OLD_APP\"\n\
                                 xattr -cr \"$TARGET\" 2>/dev/null || true\n\
                                 COPIED=1\n\
                               else\n\
                                 log \"Failed to move new app into place\"\n\
                                 mv \"$OLD_APP\" \"$TARGET\" 2>/dev/null || true\n\
                               fi\n\
                             else\n\
                               log \"Failed to back up existing app bundle\"\n\
                               rm -rf \"$NEW_APP\"\n\
                             fi\n\
                           else\n\
                             log \"Failed to copy app bundle from DMG\"\n\
                             rm -rf \"$NEW_APP\"\n\
                           fi\n\
                           hdiutil detach -quiet \"$MNT\" 2>/dev/null || true\n\
                         else\n\
                           log \"hdiutil attach failed\"\n\
                         fi\n\
                         rm -rf \"$MNT\"\n\
                         if [ $COPIED -eq 1 ]; then\n\
                           rm -f \"$DMG\"\n\
                         fi\n\
                         open -n \"$TARGET\" || open \"$TARGET\"\n\
                         rm -f \"$0\"\n",
                        pid = pid,
                        log = sh_escape(&log_path),
                        mnt = sh_escape(&mnt),
                        dmg = sh_escape(dl_path),
                        target = sh_escape(&target_app),
                    );
                    if std::fs::write(&sh, script).is_ok() {
                        if Command::new("/bin/sh")
                            .arg(&sh)
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .process_group(0)
                            .spawn()
                            .is_ok()
                        {
                            return Ok(InstallOutcome::Restarting);
                        }
                    }
                }
            }
        }
    }

    let _ = Command::new("open").arg(dl_path).spawn();
    Ok(InstallOutcome::Manual {
        message: t!(
            format!("Update gedownload en geopend: {}", dl_path.display()),
            format!("Update downloaded and opened: {}", dl_path.display()),
            format!("Güncelleme indirildi ve açıldı: {}", dl_path.display())
        ),
    })
}

/// tar.gz paketindeki uygulama: adı `fm27-trainer` olan ELF dosyası, yoksa ilk ELF dosyası.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn find_extracted_elf(dir: &Path) -> Option<PathBuf> {
    use std::io::Read;
    let is_elf = |p: &Path| {
        let mut h = [0u8; 4];
        std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut h)).is_ok() && h == *b"\x7fELF"
    };
    let mut best: Option<(u8, PathBuf)> = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&cur) else { continue };
        for entry in entries.flatten() {
            let p = entry.path();
            // bağlantılar izlenmez: arşivdeki bir symlink döngü ya da arşiv dışı bir dosya olabilir
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                stack.push(p);
                continue;
            }
            if !ft.is_file() || !is_elf(&p) {
                continue;
            }
            let score = if p.file_name().is_some_and(|n| n == "fm27-trainer") { 2 } else { 1 };
            if best.as_ref().is_none_or(|(bs, _)| score > *bs) {
                best = Some((score, p));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// Çalışan ikiliyi yenisiyle değiştirir: aynı klasöre `.new` olarak kopyalar, çalıştırılabilir yapar ve
/// üzerine taşır (Linux'ta çalışan dosyanın yerine atomik `rename` serbesttir; eski süreç eski inode'u tutar).
#[cfg(unix)]
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) fn replace_running_binary_unix(current_exe: &Path, new_exe: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mut staged = current_exe.as_os_str().to_os_string();
    staged.push(".new");
    let staged = PathBuf::from(staged);
    let _ = std::fs::remove_file(&staged);
    std::fs::copy(new_exe, &staged).map_err(|e| format!("copy failed: {e}"))?;
    let undo = |e: String| {
        let _ = std::fs::remove_file(&staged);
        e
    };
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).map_err(|e| undo(format!("chmod failed: {e}")))?;
    std::fs::rename(&staged, current_exe).map_err(|e| undo(format!("rename failed: {e}")))
}

#[cfg(target_os = "linux")]
fn install_linux(dl_path: &Path, updates_dir: &Path) -> Result<InstallOutcome, String> {
    use std::os::unix::process::CommandExt;
    let manual = |why: &str| {
        append_update_log(updates_dir, why);
        let _ = Command::new("xdg-open").arg(updates_dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        Ok(InstallOutcome::Manual {
            message: t!(
                format!("Update gedownload: {}", dl_path.display()),
                format!("Update downloaded: {}", dl_path.display()),
                format!("Güncelleme indirildi: {}", dl_path.display())
            ),
        })
    };
    let Ok(current_exe) = std::env::current_exe() else { return manual("current_exe unavailable") };
    // /proc/self/exe: ikili bu oturumda zaten değiştirildiyse yolun sonunda " (deleted)" olur
    let current_exe = match current_exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        Some(s) => PathBuf::from(s),
        None => current_exe,
    };
    // AppImage vb. salt okunur bağlamalar: yerinde değiştirilemez
    if std::env::var_os("APPIMAGE").is_some() {
        return manual("Running as AppImage; not replacing in place.");
    }
    let parent = current_exe.parent().unwrap_or_else(|| Path::new("."));
    let probe = parent.join(".fm27_update_probe");
    if std::fs::write(&probe, b"").is_err() {
        return manual(&format!("Folder not writable: {}", parent.display()));
    }
    let _ = std::fs::remove_file(&probe);

    let staging = updates_dir.join("staging");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| {
        t!(
            format!("Tijdelijke map niet aangemaakt: {e}"),
            format!("Could not create temp folder: {e}"),
            format!("Geçici klasör oluşturulamadı: {e}")
        )
    })?;
    let out = Command::new("tar").arg("-xzf").arg(dl_path).arg("-C").arg(&staging).stdin(Stdio::null()).output();
    if !out.as_ref().is_ok_and(|o| o.status.success()) {
        let err = out.map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string()).unwrap_or_else(|e| e.to_string());
        append_update_log(updates_dir, &format!("tar extract failed: {err}"));
        return Err(t!("Archief kon niet worden uitgepakt.", "Could not extract the archive.", "Arşiv açılamadı.").into());
    }
    let Some(src) = find_extracted_elf(&staging) else {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(t!(
            "Geen programma gevonden in het update-archief.",
            "No executable found inside the update archive.",
            "Güncelleme arşivinde çalıştırılabilir dosya bulunamadı."
        )
        .into());
    };
    append_update_log(updates_dir, &format!("Applying Linux update from {} -> {}", src.display(), current_exe.display()));
    replace_running_binary_unix(&current_exe, &src).map_err(|e| {
        append_update_log(updates_dir, &format!("In-place replacement failed: {e}"));
        t!(
            format!("Kon update niet installeren: {e}"),
            format!("Could not install the update: {e}"),
            format!("Güncelleme yüklenemedi: {e}")
        )
    })?;
    let _ = std::fs::remove_dir_all(&staging);
    let _ = std::fs::remove_file(dl_path);
    match Command::new(&current_exe).current_dir(parent).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn() {
        Ok(child) => {
            append_update_log(updates_dir, &format!("New executable launched (pid={}); closing old instance.", child.id()));
            Ok(InstallOutcome::Restarting)
        }
        Err(e) => {
            append_update_log(updates_dir, &format!("Relaunch failed: {e}"));
            Ok(InstallOutcome::Manual {
                message: t!(
                    "Update geïnstalleerd; start de app opnieuw.",
                    "Update installed; please restart the app.",
                    "Güncelleme yüklendi; uygulamayı yeniden başlatın."
                )
                .into(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "fm27_updater_test_{tag}_{}_{}",
            std::process::id(),
            chrono::Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn parses_and_compares_semver_versions() {
        assert_eq!(parse_semver("v1.2.0"), Some((1, 2, 0, false)));
        assert_eq!(parse_semver("1.3.2"), Some((1, 3, 2, false)));
        assert_eq!(parse_semver("v1.3.0-rc.1"), Some((1, 3, 0, true)));
        assert!(is_newer("1.2.1", "1.2.0"));
        assert!(is_newer("v1.3.0", "1.2.0"));
        assert!(is_newer("2.0.0", "1.9.9"));
        assert!(is_newer("1.2.0", "1.2.0-beta.1"));
        assert!(!is_newer("1.2.0", "1.2.0"));
        assert!(!is_newer("1.1.9", "1.2.0"));
    }

    #[test]
    fn picks_expected_windows_and_macos_assets() {
        let json = r#"{
            "tag_name": "v1.3.0",
            "html_url": "https://github.com/cilek14/fm27-trainer/releases/tag/v1.3.0",
            "body": "Otomatik güncelleme ve performans iyileştirmeleri.",
            "assets": [
                {
                    "name": "FM27-Training-Assistant-macOS.dmg",
                    "browser_download_url": "https://example.com/mac.dmg",
                    "size": 10985325
                },
                {
                    "name": "FM27-Training-Assistant-v1.3.0.zip",
                    "browser_download_url": "https://example.com/win.zip",
                    "size": 4338074
                }
            ]
        }"#;

        let win = parse_release_json(json, Platform::Windows).unwrap();
        assert_eq!(win.version, "1.3.0");
        assert_eq!(win.asset.as_ref().map(|a| a.name.as_str()), Some("FM27-Training-Assistant-v1.3.0.zip"));

        let mac = parse_release_json(json, Platform::MacOs).unwrap();
        assert_eq!(mac.asset.as_ref().map(|a| a.name.as_str()), Some("FM27-Training-Assistant-macOS.dmg"));

        let legacy = vec![ReleaseAsset {
            name: "Fm.27.Training.Assistant.zip".into(),
            url: "https://example.com/legacy.zip".into(),
            size: 2993956,
        }];
        assert_eq!(
            pick_asset_for_platform(&legacy, Platform::Windows).map(|a| a.name),
            Some("Fm.27.Training.Assistant.zip".into())
        );
    }

    #[test]
    fn picks_linux_asset_by_arch_and_ignores_other_platforms() {
        let a = |name: &str| ReleaseAsset { name: name.into(), url: format!("https://example.com/{name}"), size: 1 };
        let assets = vec![
            a("FM27-Training-Assistant-macOS.dmg"),
            a("FM27-Training-Assistant-Windows.zip"),
            a("FM27-Training-Assistant-Setup.exe"),
            a("FM27-Training-Assistant-Linux-aarch64.tar.gz"),
            a("FM27-Training-Assistant-Linux-x86_64.tar.gz"),
            a("SHA256SUMS.txt"),
        ];
        let pick = |p| pick_asset_for_platform(&assets, p).map(|a| a.name);
        assert_eq!(pick(Platform::Linux { arch: "x86_64" }).as_deref(), Some("FM27-Training-Assistant-Linux-x86_64.tar.gz"));
        assert_eq!(pick(Platform::Linux { arch: "aarch64" }).as_deref(), Some("FM27-Training-Assistant-Linux-aarch64.tar.gz"));
        assert_eq!(pick(Platform::Linux { arch: "riscv64" }), None, "yabancı mimari seçilmez");
        // Linux paketi Windows/macOS tarafını etkilemez
        assert_eq!(pick(Platform::Windows).as_deref(), Some("FM27-Training-Assistant-Windows.zip"));
        assert_eq!(pick(Platform::MacOs).as_deref(), Some("FM27-Training-Assistant-macOS.dmg"));
        assert_eq!(pick(Platform::Other), None);
        // mimarisiz ad kabul, mimarili uyuşan önce; Linux sürümü yoksa hiçbir şey (sayfa açılır)
        let plain = vec![a("fm27-trainer-linux.tar.gz"), a("fm27-trainer-linux-amd64.tgz")];
        assert_eq!(pick_asset_for_platform(&plain, Platform::Linux { arch: "x86_64" }).map(|a| a.name).as_deref(), Some("fm27-trainer-linux-amd64.tgz"));
        assert_eq!(pick_asset_for_platform(&plain[..1], Platform::Linux { arch: "x86_64" }).map(|a| a.name).as_deref(), Some("fm27-trainer-linux.tar.gz"));
        assert_eq!(pick_asset_for_platform(&assets[..3], Platform::Linux { arch: "x86_64" }), None);
    }

    #[test]
    fn finds_elf_in_extracted_tree() {
        let dir = temp_test_dir("elf");
        let sub = dir.join("FM27 Training Assistant");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("README.txt"), b"hello").unwrap();
        std::fs::write(sub.join("helper"), b"\x7fELFhelper").unwrap();
        assert_eq!(find_extracted_elf(&dir), Some(sub.join("helper")), "tek ELF");
        std::fs::write(sub.join("fm27-trainer"), b"\x7fELFmain").unwrap();
        assert_eq!(find_extracted_elf(&dir), Some(sub.join("fm27-trainer")), "adı uyuşan önce");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn replaces_binary_in_place_with_exec_bit() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_test_dir("unix_swap");
        let cur = dir.join("fm27-trainer");
        let new = dir.join("new-bin");
        std::fs::write(&cur, b"old").unwrap();
        std::fs::write(&new, b"new").unwrap();
        replace_running_binary_unix(&cur, &new).unwrap();
        assert_eq!(std::fs::read(&cur).unwrap(), b"new");
        assert_eq!(std::fs::metadata(&cur).unwrap().permissions().mode() & 0o777, 0o755);
        assert!(!dir.join("fm27-trainer.new").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn anti_loop_attempt_marker_skips_same_version_only() {
        let dir = temp_test_dir("antiloop");
        assert!(!should_skip_auto_install(&dir, "1.4.3"));
        record_auto_attempt(&dir, "1.4.3");
        assert!(should_skip_auto_install(&dir, "1.4.3"));
        assert!(!should_skip_auto_install(&dir, "1.4.4"));
        clear_auto_attempt(&dir);
        assert!(!should_skip_auto_install(&dir, "1.4.3"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn strip_verbatim_and_old_exe_path_work() {
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\C:\Games\FM27 Training Assistant.exe")),
            PathBuf::from(r"C:\Games\FM27 Training Assistant.exe")
        );
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\UNC\server\share\app.exe")),
            PathBuf::from(r"\\?\UNC\server\share\app.exe")
        );
        assert_eq!(
            old_exe_path(Path::new(r"C:\Games\FM27 Training Assistant.exe")),
            PathBuf::from(r"C:\Games\FM27 Training Assistant.exe.old")
        );
    }

    #[cfg(windows)]
    #[test]
    fn extract_zip_handles_spaces_unicode_and_brackets() {
        let dir = temp_test_dir("zip_unicode");
        let sub = dir.join("Şükrü Ümit Gőz [v1]");
        std::fs::create_dir_all(&sub).unwrap();
        let src_dir = sub.join("payload");
        let dll_dir = src_dir.join("BepInEx").join("plugins").join("FM27Trainer.Bridge");
        std::fs::create_dir_all(&dll_dir).unwrap();
        std::fs::write(src_dir.join("FM27 Training Assistant.exe"), b"MZ_FAKE_EXE").unwrap();
        std::fs::write(dll_dir.join("FM27Trainer.Bridge.dll"), b"MZ_FAKE_DLL").unwrap();

        // tar.exe yol argümanlarını ANSI kod sayfasıyla alır: kod sayfasında olmayan harfleri (CI'da Ş, Ü; burada ő)
        // açamaz. Arşivi ASCII bir yolda kur, sonra Unicode klasöre taşı; sınanan şey zip'in açılması.
        let ascii_src = dir.join("payload_ascii");
        std::fs::rename(&src_dir, &ascii_src).unwrap();
        let ascii_zip = dir.join("update.zip");
        let status = Command::new("tar.exe")
            .args(["-a", "-cf"])
            .arg(&ascii_zip)
            .arg("-C")
            .arg(&ascii_src)
            .arg(".")
            .status()
            .unwrap();
        assert!(status.success());
        let zip_path = sub.join("update [1.4.3].zip");
        std::fs::rename(&ascii_zip, &zip_path).unwrap();

        let staging = sub.join("staging [out]");
        extract_zip_windows(&zip_path, &staging, &sub).unwrap();
        // arşivde bir bridge DLL'i olsa da güncelleyici yalnızca exe'yi alır; bridge'i bridge_install kurar
        let exe = find_extracted_files(&staging);
        assert_eq!(
            exe.as_deref().and_then(|p| p.file_name()).and_then(|n| n.to_str()),
            Some("FM27 Training Assistant.exe")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn replace_running_exe_swaps_locked_binary_and_rolls_back_on_bad_source() {
        let dir = temp_test_dir("swap_running");
        let current = dir.join("FM27 Training Assistant.exe");
        let new_ok = dir.join("new_ok.exe");
        let bad_src = dir.join("bad_src.exe");
        let cmd_sys = Path::new(r"C:\Windows\System32\cmd.exe");

        std::fs::copy(cmd_sys, &current).unwrap();
        std::fs::copy(cmd_sys, &new_ok).unwrap();
        std::fs::write(&bad_src, vec![b'X'; 4096]).unwrap();

        // Corrupt source must fail before touching current
        let err = replace_running_exe_windows(&current, &bad_src, 1024).unwrap_err();
        assert!(!err.is_empty());
        assert!(current.exists());
        assert!(!old_exe_path(&current).exists());

        // Spawn running binary and swap while running
        let mut child = Command::new(&current)
            .args(["/c", "ping -n 3 127.0.0.1 >nul"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));

        let old = replace_running_exe_windows(&current, &new_ok, 1024).unwrap();
        assert!(old.exists());
        assert!(current.exists());
        assert_eq!(
            std::fs::metadata(&current).unwrap().len(),
            std::fs::metadata(&new_ok).unwrap().len()
        );

        let _ = child.wait();
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
