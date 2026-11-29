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

/// Çalışan FM'nin klasörü (agent `fm_process`), yoksa None.
#[cfg(windows)]
pub fn running_fm_dir() -> Option<PathBuf> {
    let v = crate::agent::request(serde_json::json!({"cmd": "fm_process"})).ok()?;
    let exe = v.get("exe")?.as_str()?;
    fm_dir_from_exe(Path::new(exe))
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

    #[test]
    fn embedded_dll_is_a_pe_file() {
        assert!(!EMBEDDED_DLL.is_empty());
        assert!(EMBEDDED_DLL.starts_with(b"MZ"));
        assert_eq!(embedded_sha().len(), 64);
    }
}
