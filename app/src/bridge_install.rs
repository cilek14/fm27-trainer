//! Bridge DLL'inin (`FM27Trainer.Bridge.dll`) FM27'ye kurulması ve güncellenmesi.
//! Tasarım: docs/superpowers/specs/2026-11-29-installer-wizard-design.md.

use sha2::{Digest, Sha256};
use std::sync::OnceLock;

/// Bu uygulama sürümünün bridge'i: `bridge/dist/` (tools/build-bridge.ps1 üretir), derlemede exe'ye gömülür.
pub const EMBEDDED_DLL: &[u8] = include_bytes!("../../bridge/dist/FM27Trainer.Bridge.dll");

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Gömülü DLL'in kimliği (SHA-256): kurulu DLL bununla karşılaştırılır, sürüm numarasıyla değil.
pub fn embedded_sha() -> &'static str {
    static SHA: OnceLock<String> = OnceLock::new();
    SHA.get_or_init(|| sha256_hex(EMBEDDED_DLL))
}

/// Bridge kaynağının özeti (`bridge/dist/SOURCE.sha256`, tools/build-bridge.ps1 ile aynı kural): dosyalar
/// ada göre sıralı; her biri için `ad\n` + içerik (CRLF → LF) + `\n`; SHA-256, küçük harfli hex.
/// Satır sonları normalize edilir: git Windows'ta CRLF, başka yerde LF checkout edebilir.
#[cfg(test)]
pub fn bridge_source_hash(files: &[(String, Vec<u8>)]) -> String {
    let mut sorted: Vec<&(String, Vec<u8>)> = files.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut h = Sha256::new();
    for (name, content) in sorted {
        h.update(name.as_bytes());
        h.update(b"\n");
        let mut norm = Vec::with_capacity(content.len());
        let mut i = 0;
        while i < content.len() {
            if content[i] == b'\r' && content.get(i + 1) == Some(&b'\n') {
                i += 1;
                continue;
            }
            norm.push(content[i]);
            i += 1;
        }
        h.update(&norm);
        h.update(b"\n");
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

// ---- FM27 kurulumlarını bulmak -----------------------------------------------------------------

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FmSource {
    Running,
    Steam,
    #[cfg_attr(not(windows), allow(dead_code))]
    GamePass,
    Saved,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FmInstall {
    pub dir: PathBuf,
    pub source: FmSource,
}

/// FM27 klasörü: içinde hem `fm.exe` hem `fm_Data` var.
pub fn is_fm_dir(dir: &Path) -> bool {
    dir.join("fm.exe").is_file() && dir.join("fm_Data").is_dir()
}

/// `fm.exe`'nin klasörü, gerçekten bir FM27 klasörüyse.
pub fn fm_dir_from_exe(exe: &Path) -> Option<PathBuf> {
    exe.parent().filter(|d| is_fm_dir(d)).map(Path::to_path_buf)
}

/// Steam'in `libraryfolders.vdf` dosyasındaki kitaplık yolları (`"path"` değerleri; `\\` → `\`).
pub fn parse_library_folders(vdf: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in vdf.lines() {
        let parts: Vec<&str> = line.split('"').collect();
        // satır: <boşluk>"path"<boşluk>"<değer>"
        if parts.len() >= 5 && parts[1].eq_ignore_ascii_case("path") {
            out.push(PathBuf::from(parts[3].replace("\\\\", "\\")));
        }
    }
    out
}

/// Aynı klasör bir kez: Windows'ta yollar büyük/küçük harfe duyarsız, sondaki `\` önemsiz. İlk bulunan kalır.
pub fn dedup_installs(list: Vec<FmInstall>) -> Vec<FmInstall> {
    let key = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    let mut seen = std::collections::HashSet::new();
    list.into_iter().filter(|i| seen.insert(key(&i.dir))).collect()
}

/// Çalışan FM'nin klasörü (`fm27_agent::fm_exe`, kilitsiz), yoksa None.
#[cfg(windows)]
pub fn running_fm_dir() -> Option<PathBuf> {
    // agent'ın opdracht kilidini almadan: bu arayüz thread'inden çağrılır
    let exe = fm27_agent::fm_exe()?;
    fm_dir_from_exe(Path::new(&exe))
}

/// Linux (Proton): `/proc` içinde adı `fm.exe` olan süreç; klasörü komut satırındaki Windows yolundan
/// (`Z:\home\...\fm.exe`), olmazsa çalışma klasöründen (agent fm.exe yolunu bulamazsa).
#[cfg(target_os = "linux")]
pub fn running_fm_dir() -> Option<PathBuf> {
    // önce agent: eşlenen fm.exe dosyasının gerçek Linux yolu (argv `C:\` olsa da)
    if let Some(d) = fm27_agent::fm_exe().and_then(|exe| fm_dir_from_exe(Path::new(&exe))) {
        return Some(d);
    }
    for e in std::fs::read_dir("/proc").ok()?.flatten() {
        let name = e.file_name();
        if !name.to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let p = e.path();
        let comm = std::fs::read_to_string(p.join("comm")).unwrap_or_default();
        let cmdline = std::fs::read(p.join("cmdline")).unwrap_or_default();
        let argv0 = String::from_utf8_lossy(cmdline.split(|b| *b == 0).next().unwrap_or_default()).into_owned();
        let is_fm = comm.trim().eq_ignore_ascii_case("fm.exe") || wine_path_file_name(&argv0).is_some_and(|n| n.eq_ignore_ascii_case("fm.exe"));
        if !is_fm {
            continue;
        }
        if let Some(d) = unix_path_from_wine(&argv0).and_then(|exe| fm_dir_from_exe(&exe)) {
            return Some(d);
        }
        if let Ok(cwd) = std::fs::read_link(p.join("cwd"))
            && is_fm_dir(&cwd)
        {
            return Some(cwd);
        }
    }
    None
}

/// Linux: bağlantılar çözülerek karşılaştırılır (`~/.steam/steam` → `~/.local/share/Steam`). FM çalışıyor ama
/// klasörü bulunamıyorsa güvenli taraf: çalışıyor say (DLL FM açıkken yazılmasın).
#[cfg(target_os = "linux")]
pub fn fm_running_from(dir: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    match running_fm_dir() {
        Some(r) => canon(&r) == canon(dir),
        None => fm27_agent::fm_pid().is_some(),
    }
}

/// Wine/Proton yolunun dosya adı (`\` ya da `/` ayraçlı).
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn wine_path_file_name(p: &str) -> Option<&str> {
    p.rsplit(['\\', '/']).next().filter(|n| !n.is_empty())
}

/// Wine'ın `Z:\` sürücüsü kök dizindir: `Z:\home\u\fm.exe` → `/home/u/fm.exe`. Zaten Unix yoluysa olduğu gibi.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn unix_path_from_wine(p: &str) -> Option<PathBuf> {
    if p.starts_with('/') {
        return Some(PathBuf::from(p));
    }
    let rest = p.strip_prefix("Z:").or_else(|| p.strip_prefix("z:"))?;
    Some(PathBuf::from(rest.replace('\\', "/")))
}

/// FM bu klasörden çalışıyor mu (kurulumdan hemen önce de sorulur).
#[cfg(windows)]
pub fn fm_running_from(dir: &Path) -> bool {
    running_fm_dir().is_some_and(|r| dedup_installs(vec![FmInstall { dir: r, source: FmSource::Running }, FmInstall { dir: dir.to_path_buf(), source: FmSource::Saved }]).len() == 1)
}

#[cfg(windows)]
fn steam_path() -> Option<PathBuf> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows::core::w;
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Valve\\Steam"), w!("SteamPath"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut len))
    };
    if r.is_err() {
        return None;
    }
    let n = (len as usize / 2).saturating_sub(1).min(buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..n]).replace('/', "\\")))
}

/// FM27'nin Steam uygulama numarası (`app/src/agent.rs` `STEAM_APP_ID` ile aynı): Proton öneki
/// `steamapps/compatdata/<appid>/pfx` altında.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub const FM27_STEAM_APP_ID: &str = "4530370";

/// Linux'ta Steam'in olası kökleri: yerel paket (`~/.steam/steam`, `~/.local/share/Steam`) ve Flatpak.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub fn linux_steam_roots(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".steam").join("steam"),
        home.join(".local").join("share").join("Steam"),
        home.join(".var").join("app").join("com.valvesoftware.Steam").join(".local").join("share").join("Steam"),
    ]
}

/// Steam köklerinin kitaplıkları: her kök ve `libraryfolders.vdf`'teki yollar. Aynı klasör (bağlantılar
/// çözülerek) bir kez.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub fn steam_libraries(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut libs = Vec::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        libs.push(root.clone());
        for vdf in [root.join("steamapps").join("libraryfolders.vdf"), root.join("config").join("libraryfolders.vdf")] {
            if let Ok(text) = std::fs::read_to_string(vdf) {
                libs.extend(parse_library_folders(&text));
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    libs.into_iter().filter(|l| seen.insert(std::fs::canonicalize(l).unwrap_or_else(|_| l.clone()))).collect()
}

/// Kitaplıktaki FM27 klasörü (`steamapps/common/Football Manager 27`), gerçekten oradaysa.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn steam_fm_dir(lib: &Path) -> Option<PathBuf> {
    Some(lib.join("steamapps").join("common").join("Football Manager 27")).filter(|d| is_fm_dir(d))
}

/// FM klasörünün kitaplığı: `<lib>/steamapps/common/Football Manager 27` → `<lib>`.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn library_of_fm_dir(fm: &Path) -> Option<PathBuf> {
    let common = fm.parent()?;
    let steamapps = common.parent()?;
    (common.file_name()?.eq_ignore_ascii_case("common") && steamapps.file_name()?.eq_ignore_ascii_case("steamapps"))
        .then(|| steamapps.parent().map(Path::to_path_buf))
        .flatten()
}

/// Proton önekinde köprünün klasörü: C# eklentisi `ApplicationData\FM27 Trainer`'a yazar; Proton'da bu
/// `<lib>/steamapps/compatdata/<appid>/pfx/drive_c/users/steamuser/AppData/Roaming/FM27 Trainer`'dır.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub fn proton_out_dir(lib: &Path) -> PathBuf {
    lib.join("steamapps")
        .join("compatdata")
        .join(FM27_STEAM_APP_ID)
        .join("pfx")
        .join("drive_c")
        .join("users")
        .join("steamuser")
        .join("AppData")
        .join("Roaming")
        .join("FM27 Trainer")
}

/// Köprü klasörü olan ilk kitaplık; önce FM'nin kurulu olduğu kitaplıklar (önek orada açılır). Önek
/// (`pfx`) yoksa (FM Proton'la hiç çalışmadı) None.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub fn find_proton_out_dir(fm_dirs: &[PathBuf], libs: &[PathBuf]) -> Option<PathBuf> {
    let preferred = fm_dirs.iter().filter_map(|d| library_of_fm_dir(d));
    preferred.chain(libs.iter().cloned()).map(|l| proton_out_dir(&l)).find(|d| {
        // .../pfx/drive_c/users/steamuser/AppData/Roaming/FM27 Trainer → 6 üstü `pfx`
        d.ancestors().nth(6).is_some_and(Path::is_dir)
    })
}

/// Linux'ta kullanıcının kayıtlı FM klasörü (`settings.fm_dir`): `bridge_out_dir` önce onun kitaplığına bakar.
#[cfg(target_os = "linux")]
static SAVED_FM_DIR: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Linux: `bridge_out_dir`'in son sonucu ve zamanı.
#[cfg(target_os = "linux")]
static OUT_DIR_CACHE: std::sync::Mutex<Option<(std::time::Instant, Option<PathBuf>)>> = std::sync::Mutex::new(None);

/// Arayüz kayıtlı FM klasörünü bildirir (Linux'ta köprü klasörünü bulmak için; diğer sistemlerde etkisiz).
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
pub fn set_saved_fm_dir(_dir: Option<&Path>) {
    #[cfg(target_os = "linux")]
    if let Ok(mut g) = SAVED_FM_DIR.lock()
        && g.as_deref() != _dir
    {
        *g = _dir.map(Path::to_path_buf);
        if let Ok(mut c) = OUT_DIR_CACHE.lock() {
            *c = None;
        }
    }
}

/// Köprü dosyalarının (`bepinex-*.json`) klasörü. Windows/macOS: uygulama klasörü (`data_dir`). Linux: FM
/// Proton altında çalışır, köprü önekin içine yazar; bulunursa o klasör, yoksa `data_dir`. Sonuç 30 sn önbellekte.
pub fn bridge_out_dir() -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        use std::time::{Duration, Instant};
        if let Some(d) = std::env::var_os("FM27_BRIDGE_DIR").filter(|v| !v.is_empty()) {
            return PathBuf::from(d);
        }
        // kilit sırası set_saved_fm_dir ile aynı kalsın diye kayıtlı klasör önbellek kilidinden önce okunur
        let saved: Vec<PathBuf> = SAVED_FM_DIR.lock().ok().and_then(|g| g.clone()).into_iter().collect();
        if let Ok(mut c) = OUT_DIR_CACHE.lock() {
            if let Some((t, v)) = c.as_ref()
                && t.elapsed() < Duration::from_secs(30)
            {
                return v.clone().unwrap_or_else(crate::data_dir);
            }
            let libs = steam_libraries(&linux_steam_roots(&crate::home()));
            let mut fm_dirs = saved;
            fm_dirs.extend(libs.iter().filter_map(|l| steam_fm_dir(l)));
            let found = find_proton_out_dir(&fm_dirs, &libs);
            *c = Some((Instant::now(), found.clone()));
            return found.unwrap_or_else(crate::data_dir);
        }
    }
    crate::data_dir()
}

/// Proton'da BepInEx'in yüklenmesi için gereken Steam başlatma seçeneği.
pub const PROTON_LAUNCH_OPTION: &str = "WINEDLLOVERRIDES=\"winhttp=n,b\" %command%";

/// Linux klasör seçici: rfd Linux'ta bağımlılık değil, masaüstünün aracı kullanılır (zenity, yoksa kdialog).
/// Araç yoksa None; kullanıcı vazgeçerse `Some(None)`.
#[cfg(target_os = "linux")]
pub fn pick_folder_linux() -> Option<Option<PathBuf>> {
    let title = crate::t!("FM27-map kiezen", "Choose FM27 folder", "FM klasörünü seç");
    let tries: [(&str, Vec<String>); 2] = [
        ("zenity", vec!["--file-selection".into(), "--directory".into(), format!("--title={title}")]),
        ("kdialog", vec!["--getexistingdirectory".into(), crate::home().to_string_lossy().into_owned(), "--title".into(), title.into()]),
    ];
    for (tool, args) in tries {
        let Ok(out) = std::process::Command::new(tool).args(&args).stdin(std::process::Stdio::null()).output() else { continue };
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return Some((out.status.success() && !s.is_empty()).then(|| PathBuf::from(s)));
    }
    None
}

/// Linux: bütün FM27 kurulumları, sırayla: çalışan FM (Proton), Steam kitaplıkları, kayıtlı klasör.
#[cfg(target_os = "linux")]
pub fn find_fm_installs(saved: Option<&Path>) -> Vec<FmInstall> {
    let mut list = Vec::new();
    if let Some(d) = running_fm_dir() {
        list.push(FmInstall { dir: d, source: FmSource::Running });
    }
    for lib in steam_libraries(&linux_steam_roots(&crate::home())) {
        if let Some(d) = steam_fm_dir(&lib) {
            list.push(FmInstall { dir: d, source: FmSource::Steam });
        }
    }
    if let Some(d) = saved.filter(|d| is_fm_dir(d)) {
        list.push(FmInstall { dir: d.to_path_buf(), source: FmSource::Saved });
    }
    dedup_installs_unix(list)
}

/// Linux'ta yollar büyük/küçük harfe duyarlı; aynı klasör (bağlantılar çözülerek, `~/.steam/steam` çoğu
/// zaman `~/.local/share/Steam`'e bağlantıdır) bir kez.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
fn dedup_installs_unix(list: Vec<FmInstall>) -> Vec<FmInstall> {
    let mut seen = std::collections::HashSet::new();
    list.into_iter().filter(|i| seen.insert(std::fs::canonicalize(&i.dir).unwrap_or_else(|_| i.dir.clone()))).collect()
}

/// Bilinen bütün FM27 kurulumları, sırayla: çalışan FM, Steam kitaplıkları, Game Pass, kayıtlı klasör.
#[cfg(windows)]
pub fn find_fm_installs(saved: Option<&Path>) -> Vec<FmInstall> {
    let mut list = Vec::new();
    if let Some(d) = running_fm_dir() {
        list.push(FmInstall { dir: d, source: FmSource::Running });
    }
    if let Some(steam) = steam_path() {
        let mut libs = vec![steam.clone()];
        if let Ok(vdf) = std::fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf")) {
            libs.extend(parse_library_folders(&vdf));
        }
        for lib in libs {
            let d = lib.join("steamapps").join("common").join("Football Manager 27");
            if is_fm_dir(&d) {
                list.push(FmInstall { dir: d, source: FmSource::Steam });
            }
        }
    }
    for letter in b'A'..=b'Z' {
        let d = PathBuf::from(format!("{}:\\XboxGames\\Football Manager 27\\Content", letter as char));
        if is_fm_dir(&d) {
            list.push(FmInstall { dir: d, source: FmSource::GamePass });
        }
    }
    if let Some(d) = saved.filter(|d| is_fm_dir(d)) {
        list.push(FmInstall { dir: d.to_path_buf(), source: FmSource::Saved });
    }
    dedup_installs(list)
}

// ---- inceleme ve kurulum -----------------------------------------------------------------------

const DLL_NAME: &str = "FM27Trainer.Bridge.dll";

fn plugins_dir(fm: &Path) -> PathBuf {
    fm.join("BepInEx").join("plugins")
}

/// Bridge'in yazıldığı tek yer: `<FM>\BepInEx\plugins\FM27Trainer.Bridge\FM27Trainer.Bridge.dll`.
pub fn target_path(fm: &Path) -> PathBuf {
    plugins_dir(fm).join("FM27Trainer.Bridge").join(DLL_NAME)
}

fn has_bepinex(fm: &Path) -> bool {
    fm.join("BepInEx").join("core").join("BepInEx.Unity.IL2CPP.dll").is_file()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BridgeState {
    NoBepInEx,
    NotInstalled,
    Outdated { installed_sha: String },
    UpToDate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inspection {
    pub state: BridgeState,
    /// `plugins\` altında başka yerde duran aynı adlı kopyalar (BepInEx onları da yükler)
    pub strays: Vec<PathBuf>,
}

fn find_strays(fm: &Path) -> Vec<PathBuf> {
    let target = target_path(fm);
    let mut out = Vec::new();
    let mut stack = vec![plugins_dir(fm)];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(DLL_NAME)) && p != target {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

pub fn inspect(dir: &Path, embedded_sha: &str) -> Inspection {
    let state = if !has_bepinex(dir) {
        BridgeState::NoBepInEx
    } else {
        match std::fs::read(target_path(dir)) {
            Err(_) => BridgeState::NotInstalled,
            Ok(b) => {
                let sha = sha256_hex(&b);
                if sha == embedded_sha { BridgeState::UpToDate } else { BridgeState::Outdated { installed_sha: sha } }
            }
        }
    };
    Inspection { state, strays: find_strays(dir) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallError {
    FmRunning,
    NoBepInEx,
    Io(String),
    Verify,
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FmRunning => f.write_str(crate::t!(
                "Sluit FM27 om de spelplugin te installeren.",
                "Close FM27 to install the game plugin.",
                "Oyun eklentisini kurmak için FM27'yi kapatın."
            )),
            Self::NoBepInEx => f.write_str(crate::t!(
                "BepInEx 6 (IL2CPP) is niet geïnstalleerd in deze FM27-map.",
                "BepInEx 6 (IL2CPP) is not installed in this FM27 folder.",
                "Bu FM27 klasöründe BepInEx 6 (IL2CPP) kurulu değil."
            )),
            Self::Io(e) => write!(f, "{}: {e}", crate::t!("Schrijven mislukt", "Write failed", "Yazma başarısız")),
            Self::Verify => f.write_str(crate::t!(
                "De geschreven plugin klopt niet; probeer het opnieuw.",
                "The written plugin does not match; please try again.",
                "Yazılan eklenti doğrulanamadı; tekrar deneyin."
            )),
        }
    }
}

/// Bridge'i kurar ya da günceller. FM bu klasörden çalışıyorsa ya da BepInEx yoksa hiçbir şey yazmaz.
/// Başıboş kopyalar `.disabled` olur; eski DLL `.bak` olarak saklanır; önce geçici dosyaya yazılır, sonra
/// yeniden adlandırılır ve geri okunup doğrulanır. `<FM>\BepInEx\plugins\` dışında hiçbir şeye dokunmaz.
pub fn install(dir: &Path, dll: &[u8], fm_running: &dyn Fn(&Path) -> bool) -> Result<(), InstallError> {
    if fm_running(dir) {
        return Err(InstallError::FmRunning);
    }
    if !has_bepinex(dir) {
        return Err(InstallError::NoBepInEx);
    }
    let io = |e: std::io::Error| InstallError::Io(e.to_string());
    for stray in find_strays(dir) {
        let mut disabled = stray.clone().into_os_string();
        disabled.push(".disabled");
        std::fs::rename(&stray, PathBuf::from(disabled)).map_err(io)?;
    }
    let target = target_path(dir);
    std::fs::create_dir_all(target.parent().unwrap_or(dir)).map_err(io)?;
    if target.exists() {
        std::fs::copy(&target, target.with_extension("dll.bak")).map_err(io)?;
    }
    let tmp = target.with_extension("dll.tmp");
    std::fs::write(&tmp, dll).map_err(io)?;
    std::fs::rename(&tmp, &target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io(e)
    })?;
    match std::fs::read(&target) {
        Ok(b) if b == dll => Ok(()),
        _ => Err(InstallError::Verify),
    }
}

/// Arayüzün gösterdiği durum: bulunan kurulumlar, seçili olanın incelemesi, FM açık mı, son hata.
#[derive(Clone, Debug)]
pub struct BridgeView {
    pub installs: Vec<FmInstall>,
    pub selected: usize,
    pub inspection: Inspection,
    pub fm_running: bool,
    pub last_error: Option<String>,
}

impl BridgeView {
    pub fn selected_dir(&self) -> Option<&Path> {
        self.installs.get(self.selected).map(|i| i.dir.as_path())
    }
}

/// Köprünün desteklendiği sistemler: Windows ve Linux (FM Proton altında). macOS'ta modül kullanılır.
pub const BRIDGE_SUPPORTED: bool = cfg!(any(windows, target_os = "linux"));

/// Kurulumları bul ve seçileni incele (`saved` varsa o seçilir).
#[cfg(any(windows, target_os = "linux"))]
pub fn scan(saved: Option<&Path>) -> BridgeView {
    set_saved_fm_dir(saved);
    let installs = find_fm_installs(saved);
    let key = |p: &Path| {
        let s = p.to_string_lossy();
        if cfg!(windows) { s.trim_end_matches('\\').to_lowercase() } else { s.trim_end_matches('/').to_string() }
    };
    let selected = saved.and_then(|s| installs.iter().position(|i| key(&i.dir) == key(s))).unwrap_or(0);
    let (inspection, fm_running) = match installs.get(selected) {
        Some(i) => (inspect(&i.dir, embedded_sha()), fm_running_from(&i.dir)),
        None => (Inspection { state: BridgeState::NotInstalled, strays: Vec::new() }, false),
    };
    BridgeView { installs, selected, inspection, fm_running, last_error: None }
}

/// Kurulum FM'nin kapanmasını beklerken yeniden kontrol aralığı (saniye).
pub const RECHECK_SECS: u64 = 5;

/// Bridge durumu şimdi yeniden taransın mı. İlk karede ve FM bağlantısı koptuğunda her zaman; ayrıca kurulum
/// FM'nin kapanmasını bekliyorsa `RECHECK_SECS`'te bir. Gerekçe (29 Kas 2026 canlı deneme): FM kapanırken
/// önce save boşalır ve bağlantı kopar, `fm.exe` ise birkaç saniye daha yaşar; tek seferlik kontrol o anı
/// "FM açık" görüp kurulumu bir daha denemiyordu.
pub fn bridge_recheck_due(first: bool, fm_closed: bool, waiting_for_fm_exit: bool, secs_since_check: u64) -> bool {
    first || fm_closed || (waiting_for_fm_exit && secs_since_check >= RECHECK_SECS)
}

/// Açılışta (ve FM kapanınca) sormadan kurulsun mu: yalnızca kurulu değilken ya da eskiyken, FM kapalıyken
/// ve "Oyun eklentisini otomatik güncelle" açıkken.
pub fn should_auto_install(state: &BridgeState, fm_running: bool, auto: bool) -> bool {
    auto && !fm_running && matches!(state, BridgeState::NotInstalled | BridgeState::Outdated { .. })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_hash_ignores_line_endings() {
        let crlf = vec![("a.cs".to_string(), b"x\r\ny".to_vec())];
        let lf = vec![("a.cs".to_string(), b"x\ny".to_vec())];
        assert_eq!(bridge_source_hash(&crlf), bridge_source_hash(&lf));
    }

    #[test]
    fn source_hash_depends_on_name_and_order_independent_input() {
        let a = vec![("a.cs".to_string(), b"x".to_vec())];
        let b = vec![("b.cs".to_string(), b"x".to_vec())];
        assert_ne!(bridge_source_hash(&a), bridge_source_hash(&b), "ad özete girer");
        let one = vec![("a.cs".to_string(), b"1".to_vec()), ("b.cs".to_string(), b"2".to_vec())];
        let two = vec![("b.cs".to_string(), b"2".to_vec()), ("a.cs".to_string(), b"1".to_vec())];
        assert_eq!(bridge_source_hash(&one), bridge_source_hash(&two), "sıra özeti değiştirmez");
    }

    #[test]
    fn bridge_dist_matches_source() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../bridge");
        let mut files = Vec::new();
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("");
            if p.is_file() && (ext == "cs" || ext == "csproj") {
                files.push((p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read(&p).unwrap()));
            }
        }
        let expected = std::fs::read_to_string(dir.join("dist/SOURCE.sha256")).unwrap();
        assert_eq!(
            bridge_source_hash(&files),
            expected.trim(),
            "bridge kaynağı değişti: pwsh tools/build-bridge.ps1 çalıştırıp bridge/dist'i commit et"
        );
    }

    /// Testlere özel geçici klasör; testten sonra silinir.
    pub(super) struct TempDir(pub std::path::PathBuf);
    impl TempDir {
        pub fn new(tag: &str) -> Self {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            let p = std::env::temp_dir().join(format!("fm27-test-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn is_fm_dir_requires_exe_and_data() {
        let t = TempDir::new("fmdir");
        std::fs::write(t.0.join("fm.exe"), b"x").unwrap();
        assert!(!is_fm_dir(&t.0), "fm_Data olmadan FM değil");
        std::fs::create_dir(t.0.join("fm_Data")).unwrap();
        assert!(is_fm_dir(&t.0));
    }

    #[test]
    fn fm_dir_from_exe_returns_parent() {
        let t = TempDir::new("fromexe");
        std::fs::write(t.0.join("fm.exe"), b"x").unwrap();
        std::fs::create_dir(t.0.join("fm_Data")).unwrap();
        assert_eq!(fm_dir_from_exe(&t.0.join("fm.exe")), Some(t.0.clone()));
        let other = TempDir::new("fromexe-other");
        assert_eq!(fm_dir_from_exe(&other.0.join("fm.exe")), None, "FM klasörü olmayan yer");
    }

    #[test]
    fn library_folders_are_parsed_and_deduplicated() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t\t\"label\"\t\t\"\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\Steam\"\n\t}\n}\n";
        assert_eq!(
            parse_library_folders(vdf),
            vec![std::path::PathBuf::from(r"C:\Program Files (x86)\Steam"), std::path::PathBuf::from(r"D:\Steam")]
        );
        let a = std::path::PathBuf::from(r"D:\Steam\steamapps\common\Football Manager 27");
        let b = std::path::PathBuf::from(r"d:\steam\steamapps\common\football manager 27\");
        let out = dedup_installs(vec![
            FmInstall { dir: a.clone(), source: FmSource::Running },
            FmInstall { dir: b, source: FmSource::Steam },
            FmInstall { dir: std::path::PathBuf::from(r"E:\XboxGames\Football Manager 27\Content"), source: FmSource::GamePass },
        ]);
        assert_eq!(out.len(), 2, "aynı klasör (büyük/küçük harf, sondaki \\) tek kayıt");
        assert_eq!(out[0].dir, a);
        assert_eq!(out[0].source, FmSource::Running, "ilk bulunan kalır");
    }

    #[test]
    fn wine_paths_map_to_unix() {
        assert_eq!(unix_path_from_wine(r"Z:\home\u\Steam\fm.exe"), Some(std::path::PathBuf::from("/home/u/Steam/fm.exe")));
        assert_eq!(unix_path_from_wine("/home/u/fm.exe"), Some(std::path::PathBuf::from("/home/u/fm.exe")));
        assert_eq!(unix_path_from_wine(r"C:\windows\fm.exe"), None, "önek içi sürücü: çalışma klasörüne düşülür");
        assert_eq!(wine_path_file_name(r"Z:\a\b\fm.exe"), Some("fm.exe"));
        assert_eq!(wine_path_file_name("/a/b/FM.EXE"), Some("FM.EXE"));
    }

    #[test]
    fn linux_steam_libraries_and_proton_prefix() {
        let home = TempDir::new("linux-home");
        let roots = linux_steam_roots(&home.0);
        assert_eq!(roots.len(), 3);
        assert!(roots[2].ends_with(".var/app/com.valvesoftware.Steam/.local/share/Steam"), "Flatpak");
        // kök: ~/.local/share/Steam; ikinci kitaplık vdf'te (Linux yolu, `\\` yok)
        let root = &roots[1];
        let extra = home.0.join("games/SteamLibrary");
        std::fs::create_dir_all(root.join("steamapps")).unwrap();
        std::fs::write(
            root.join("steamapps/libraryfolders.vdf"),
            format!("\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n", root.display(), extra.display()),
        )
        .unwrap();
        let libs = steam_libraries(&roots);
        assert_eq!(libs, vec![root.clone(), extra.clone()], "kök bir kez, olmayan kökler atlanır");

        // FM ikinci kitaplıkta; önek henüz yok → None
        let fm = extra.join("steamapps/common/Football Manager 27");
        std::fs::create_dir_all(fm.join("fm_Data")).unwrap();
        std::fs::write(fm.join("fm.exe"), b"exe").unwrap();
        assert_eq!(steam_fm_dir(&extra), Some(fm.clone()));
        assert_eq!(steam_fm_dir(root), None);
        assert_eq!(library_of_fm_dir(&fm), Some(extra.clone()));
        assert_eq!(library_of_fm_dir(&home.0.join("x/Football Manager 27")), None);
        assert_eq!(find_proton_out_dir(std::slice::from_ref(&fm), &libs), None, "pfx yoksa yok");

        // önek hem kökte hem FM'nin kitaplığında: FM'nin kitaplığı önce
        for lib in [root, &extra] {
            std::fs::create_dir_all(lib.join("steamapps/compatdata/4530370/pfx")).unwrap();
        }
        let want = extra.join("steamapps/compatdata/4530370/pfx/drive_c/users/steamuser/AppData/Roaming/FM27 Trainer");
        assert_eq!(proton_out_dir(&extra), want);
        assert_eq!(find_proton_out_dir(std::slice::from_ref(&fm), &libs), Some(want));
        assert_eq!(find_proton_out_dir(&[], &libs), Some(proton_out_dir(root)), "FM bilinmiyorsa kitaplık sırası");
    }

    #[test]
    fn unix_dedup_resolves_symlinks() {
        let t = TempDir::new("dedup-unix");
        let real = t.0.join("real");
        std::fs::create_dir_all(&real).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, t.0.join("link")).unwrap();
        #[cfg(not(unix))]
        std::fs::create_dir_all(t.0.join("link")).unwrap();
        let out = dedup_installs_unix(vec![
            FmInstall { dir: t.0.join("link"), source: FmSource::Steam },
            FmInstall { dir: real.clone(), source: FmSource::Steam },
        ]);
        assert_eq!(out.len(), if cfg!(unix) { 1 } else { 2 });
    }

    /// Elle: bu makinede bulunan FM kurulumlarını yazdırır.
    /// `cargo test -p fm27-trainer print_found_installs -- --ignored --nocapture`
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn print_found_installs() {
        println!("SteamPath = {:?}", steam_path());
        if let Some(s) = steam_path() {
            let vdf = std::fs::read_to_string(s.join("steamapps").join("libraryfolders.vdf")).unwrap_or_default();
            println!("kitaplıklar = {:?}", parse_library_folders(&vdf));
        }
        for i in find_fm_installs(None) {
            println!("{:?}  {}", i.source, i.dir.display());
        }
    }

    /// Sahte FM klasörü: fm.exe, fm_Data, (isteğe bağlı) BepInEx 6 IL2CPP.
    fn fake_fm(tag: &str, bepinex: bool) -> TempDir {
        let t = TempDir::new(tag);
        std::fs::write(t.0.join("fm.exe"), b"exe").unwrap();
        std::fs::create_dir(t.0.join("fm_Data")).unwrap();
        if bepinex {
            std::fs::create_dir_all(t.0.join("BepInEx/core")).unwrap();
            std::fs::write(t.0.join("BepInEx/core/BepInEx.Unity.IL2CPP.dll"), b"bie").unwrap();
        }
        t
    }

    fn target(dir: &std::path::Path) -> std::path::PathBuf {
        dir.join("BepInEx/plugins/FM27Trainer.Bridge/FM27Trainer.Bridge.dll")
    }

    const NEW: &[u8] = b"MZ-new-bridge";
    fn not_running(_: &std::path::Path) -> bool {
        false
    }

    #[test]
    fn inspect_reports_each_state() {
        let sha = sha256_hex(NEW);
        let none = fake_fm("insp-none", false);
        assert_eq!(inspect(&none.0, &sha).state, BridgeState::NoBepInEx);
        let t = fake_fm("insp", true);
        assert_eq!(inspect(&t.0, &sha).state, BridgeState::NotInstalled);
        std::fs::create_dir_all(target(&t.0).parent().unwrap()).unwrap();
        std::fs::write(target(&t.0), b"old").unwrap();
        assert_eq!(inspect(&t.0, &sha).state, BridgeState::Outdated { installed_sha: sha256_hex(b"old") });
        std::fs::write(target(&t.0), NEW).unwrap();
        assert_eq!(inspect(&t.0, &sha).state, BridgeState::UpToDate);
    }

    #[test]
    fn install_writes_dll_and_keeps_backup() {
        let t = fake_fm("inst", true);
        std::fs::create_dir_all(target(&t.0).parent().unwrap()).unwrap();
        std::fs::write(target(&t.0), b"old").unwrap();
        install(&t.0, NEW, &not_running).unwrap();
        assert_eq!(std::fs::read(target(&t.0)).unwrap(), NEW);
        assert_eq!(std::fs::read(target(&t.0).with_extension("dll.bak")).unwrap(), b"old");
        assert!(!target(&t.0).with_extension("dll.tmp").exists());
    }

    #[test]
    fn install_refuses_when_running() {
        let t = fake_fm("inst-run", true);
        std::fs::create_dir_all(target(&t.0).parent().unwrap()).unwrap();
        std::fs::write(target(&t.0), b"old").unwrap();
        let running = |_: &std::path::Path| true;
        assert_eq!(install(&t.0, NEW, &running), Err(InstallError::FmRunning));
        assert_eq!(std::fs::read(target(&t.0)).unwrap(), b"old", "FM açıkken hiçbir şey yazılmaz");
    }

    #[test]
    fn install_refuses_without_bepinex() {
        let t = fake_fm("inst-nobie", false);
        assert_eq!(install(&t.0, NEW, &not_running), Err(InstallError::NoBepInEx));
        assert!(!t.0.join("BepInEx/plugins").exists(), "plugins klasörü oluşturulmaz");
    }

    #[test]
    fn install_disables_stray_copies() {
        let t = fake_fm("inst-stray", true);
        let stray = t.0.join("BepInEx/plugins/FM27Trainer.Bridge.dll");
        std::fs::create_dir_all(stray.parent().unwrap()).unwrap();
        std::fs::write(&stray, b"stray").unwrap();
        assert_eq!(inspect(&t.0, &sha256_hex(NEW)).strays, vec![stray.clone()]);
        install(&t.0, NEW, &not_running).unwrap();
        assert!(!stray.exists(), "kökteki kopya kalmaz");
        assert_eq!(std::fs::read(stray.with_extension("dll.disabled")).unwrap(), b"stray");
        assert_eq!(std::fs::read(target(&t.0)).unwrap(), NEW);
        assert!(inspect(&t.0, &sha256_hex(NEW)).strays.is_empty());
    }

    #[test]
    fn install_touches_nothing_else() {
        let t = fake_fm("inst-other", true);
        let other = t.0.join("BepInEx/plugins/OtherMod/OtherMod.dll");
        let cfg = t.0.join("BepInEx/config/x.cfg");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        std::fs::write(&other, b"other").unwrap();
        std::fs::write(&cfg, b"cfg").unwrap();
        install(&t.0, NEW, &not_running).unwrap();
        assert_eq!(std::fs::read(&other).unwrap(), b"other");
        assert_eq!(std::fs::read(&cfg).unwrap(), b"cfg");
    }

    #[test]
    fn recheck_keeps_polling_while_waiting_for_fm_to_exit() {
        // ilk açılış ve "bağlantı koptu" anı her zaman kontrol
        assert!(bridge_recheck_due(true, false, false, 0));
        assert!(bridge_recheck_due(false, true, false, 0));
        // FM kapanırken bağlantı kopar ama fm.exe birkaç saniye daha yaşar: kurulum bekliyorsa yeniden dene
        assert!(bridge_recheck_due(false, false, true, RECHECK_SECS));
        assert!(!bridge_recheck_due(false, false, true, RECHECK_SECS - 1), "çok sık değil");
        // bekleyen bir şey yoksa tekrar tekrar taramaz
        assert!(!bridge_recheck_due(false, false, false, 3600));
    }

    #[test]
    fn auto_install_respects_setting_and_fm_running() {
        let out = BridgeState::Outdated { installed_sha: "x".into() };
        assert!(should_auto_install(&BridgeState::NotInstalled, false, true));
        assert!(should_auto_install(&out, false, true));
        assert!(!should_auto_install(&out, true, true), "FM açıkken yazılmaz");
        assert!(!should_auto_install(&out, false, false), "otomatik güncelleme kapalı");
        assert!(!should_auto_install(&BridgeState::UpToDate, false, true));
        assert!(!should_auto_install(&BridgeState::NoBepInEx, false, true));
    }

    #[test]
    fn embedded_dll_is_a_pe_file() {
        assert!(!EMBEDDED_DLL.is_empty());
        assert!(EMBEDDED_DLL.starts_with(b"MZ"));
        assert_eq!(embedded_sha().len(), 64);
    }
}
