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

/// Kurulumları bul ve seçileni incele (`saved` varsa o seçilir).
#[cfg(windows)]
pub fn scan(saved: Option<&Path>) -> BridgeView {
    let installs = find_fm_installs(saved);
    let key = |p: &Path| p.to_string_lossy().trim_end_matches('\\').to_lowercase();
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
