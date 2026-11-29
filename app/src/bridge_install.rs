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

    #[test]
    fn embedded_dll_is_a_pe_file() {
        assert!(!EMBEDDED_DLL.is_empty());
        assert!(EMBEDDED_DLL.starts_with(b"MZ"));
        assert_eq!(embedded_sha().len(), 64);
    }
}
