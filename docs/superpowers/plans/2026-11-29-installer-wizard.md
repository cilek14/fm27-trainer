# Kurulum sihirbazı ve otomatik bridge kurulumu — uygulama planı

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Windows'ta tek bir `Setup.exe` uygulamayı kursun. Uygulama, exe'ye gömülü bridge DLL'ini FM27'nin
`BepInEx\plugins\FM27Trainer.Bridge\` klasörüne kendiliğinden kursun ve güncellesin.

**Architecture:**
- Derlenmiş DLL depoda `bridge/dist/` altında durur ve `include_bytes!` ile exe'ye gömülür.
- Yeni `app/src/bridge_install.rs` modülü şunları yapar: FM'yi bulur, BepInEx'i ve kurulu DLL'i inceler,
  DLL'i güvenle yazar.
- Uygulamanın mevcut kurulum ekranına bir "Oyun eklentisi" kartı eklenir. Uygulama her açılışta kurulu DLL'i
  kontrol eder.
- Inno Setup betiği CI'da `Setup.exe` üretir.

**Tech Stack:**
- Rust 2024 / egui 0.31 (mevcut).
- Yeni crate'ler: `sha2 0.10`, `rfd 0.15` (yalnızca Windows).
- `windows 0.62`'ye `Win32_System_Registry` özelliği.
- Inno Setup 6, GitHub Actions (`windows-latest`).

**Spec:** `docs/superpowers/specs/2026-11-29-installer-wizard-design.md`

## Global Constraints

- **Yalnızca Windows.** Yeni kod `#[cfg(windows)]` arkasında durur; macOS derlemesi ve DMG akışı değişmez.
- **Yazma yolu sınırlı:** Yalnızca `<FM>\BepInEx\plugins\FM27Trainer.Bridge\FM27Trainer.Bridge.dll` yazılır.
  Tek istisna: `plugins\` altında başka yerdeki aynı adlı dosyalar `.disabled` uzantısıyla yeniden adlandırılır.
  Başka hiçbir dosyaya dokunulmaz.
- **FM açıkken yazma yok.** O klasörden çalışan bir `fm.exe` varsa `install` hiçbir şey yazmaz.
- **DLL indirilmez:** DLL yalnızca exe'nin içinden gelir.
- **BepInEx kurulmaz.** Tespit dosyası `BepInEx\core\BepInEx.Unity.IL2CPP.dll`. Yoksa yalnızca bildirilir.
- **FM klasörü tanımı:** İçinde hem `fm.exe` hem `fm_Data` olan klasör.
- **Bridge kimliği:** Dosyanın SHA-256 özeti; sürüm numarası kullanılmaz.
- **Kaynak özeti:**
  - Kapsam: `bridge/*.cs` ve `bridge/*.csproj`, dosya adına göre sıralı, satır sonları LF'e normalize edilmiş.
  - Biçim: her dosya için `ad\n` + içerik + `\n` birleştirilir; SHA-256 küçük harfli hex olarak alınır.
- **Eski DLL'in yedeği:** `FM27Trainer.Bridge.dll.bak` (üzerine yazılır).
- **Kurulum yeri ve izin:** `%LOCALAPPDATA%\Programs\FM27 Training Assistant\`, `PrivilegesRequired=lowest`.
- **Release dosya adları:** `FM27-Training-Assistant-Setup.exe`. Mevcut `FM27-Training-Assistant-Windows.zip`
  aynı kalır.
- **Yeni ayarlar:**
  - `fm_dir: Option<PathBuf>`, `#[serde(default)]`.
  - `auto_update_bridge: bool`, `#[serde(default = "yes")]`, varsayılan `true`.
- **Arayüz metinleri** `t!("nl", "en", "tr")` ile yazılır, Türkçe zorunlu.

## Review Focus

1. **FM tam kurulum anında açılıyor.** `install` yazmadan hemen önce bir kez daha kontrol eder; FM açıksa
   `FmRunning` döner. Test: `install_refuses_when_running` (Task 3).
2. **Elle `plugins\` köküne kopyalanmış eski DLL.** `.disabled` olur, doğru yere yeni DLL yazılır; iki kopya
   kalmaz. Test: `install_disables_stray_copies` (Task 3).
3. **Git'in satır sonu çevirisi.** CRLF ile checkout edilmiş kaynakta da özet aynı çıkar. Test:
   `source_hash_ignores_line_endings` (Task 1).
4. **Game Pass ve birden fazla Steam kitaplığı.** Hepsi bulunur, aynı klasör iki kez listelenmez. Test:
   `library_folders_are_parsed_and_deduplicated` (Task 2).
5. **Otomatik güncelleme kapalı.** Geliştiricinin kendi DLL'i ezilmez. Test:
   `auto_install_respects_setting_and_fm_running` (Task 4).

---

### Task 1: Bridge DLL'i depoda, exe'de gömülü, kaynak özeti

**Files:**
- Create: `tools/build-bridge.ps1`
- Create: `bridge/dist/FM27Trainer.Bridge.dll`, `bridge/dist/SOURCE.sha256` (betiğin çıktısı)
- Create: `app/src/bridge_install.rs` (bu task'ta yalnızca gömülü DLL ve özet fonksiyonları)
- Modify: `app/src/main.rs` (`mod bridge_install;`)
- Modify: `app/Cargo.toml` (`sha2 = "0.10"` genel bağımlılık)

**Interfaces:**
- Produces:
  - `pub const EMBEDDED_DLL: &[u8]`: `include_bytes!("../../bridge/dist/FM27Trainer.Bridge.dll")`.
  - `pub fn sha256_hex(bytes: &[u8]) -> String`.
  - `pub fn embedded_sha() -> &'static str` (bir kez hesaplanıp `OnceLock`'ta tutulur).
  - `pub fn bridge_source_hash(files: &[(String, Vec<u8>)]) -> String`.
  - Bu üçü ve sabit Windows dışında da derlenir. Testler bunlara dayanıyor.

- [ ] **Step 1: `tools/build-bridge.ps1`'i yaz.**
  - `FM27Dir` parametresi; varsayılan `C:\Program Files (x86)\Steam\steamapps\common\Football Manager 27`.
  - `dotnet build bridge/FM27Trainer.Bridge.csproj -c Release -p:FM27Dir=$FM27Dir -o bridge/bin/dist-build`
    çalıştırır.
  - DLL'i `bridge/dist/FM27Trainer.Bridge.dll`'e kopyalar.
  - Global Constraints'teki kurala göre kaynak özetini hesaplayıp `bridge/dist/SOURCE.sha256`'ya yazar: tek
    satır, küçük harfli hex.
- [ ] **Step 2: Betiği çalıştır.** `pwsh tools/build-bridge.ps1 -FM27Dir "D:\Steam\steamapps\common\Football Manager 27"`.
  Beklenen: iki dosya oluşur, DLL ~55 KB.
- [ ] **Step 3: Testleri yaz** (`bridge_install.rs`, `#[cfg(test)]`):
  - `source_hash_ignores_line_endings`: `[("a.cs", b"x\r\ny".to_vec())]` ile `[("a.cs", b"x\ny".to_vec())]` aynı
    özeti verir.
  - `source_hash_depends_on_name_and_order_independent_input`: aynı içerik, farklı ad → farklı özet; liste
    karışık sırada verilse de özet aynı.
  - `bridge_dist_matches_source`:
    - `CARGO_MANIFEST_DIR/../bridge` içindeki `*.cs` ve `*.csproj` okunur, `bridge_source_hash` hesaplanır.
    - Sonuç `bridge/dist/SOURCE.sha256`'nın (trim) içeriğine eşit olmalı.
    - Hata mesajı: `"bridge kaynağı değişti: pwsh tools/build-bridge.ps1 çalıştırıp bridge/dist'i commit et"`.
  - `embedded_dll_is_a_pe_file`: `EMBEDDED_DLL` boş değil ve `b"MZ"` ile başlıyor.
- [ ] **Step 4: Testleri çalıştır.** `cargo test -p fm27-trainer bridge_install`. Beklenen: dördü de PASS.
- [ ] **Step 5: Testin gerçekten koruduğunu göster.** `bridge/Probe.cs`'e geçici bir boş satır ekle →
  `bridge_dist_matches_source` FAIL. Geri al → PASS.
- [ ] **Step 6: Commit.** `bridge/dist/`, `tools/build-bridge.ps1`, `app/src/bridge_install.rs`, `app/src/main.rs`,
  `app/Cargo.toml`, `Cargo.lock`. Mesaj: `feat(bridge): DLL depoda ve exe'de gömülü, kaynak özeti kontrolü`.

### Task 2: FM kurulumlarını bulmak

**Files:**
- Modify: `agent/src/lib.rs`, `agent/src/mem.rs` (yeni salt okuma komutu `fm_process`)
- Modify: `agent/src/tests.rs`
- Modify: `app/src/bridge_install.rs`
- Modify: `app/Cargo.toml` (`windows` özelliklerine `"Win32_System_Registry"`)

**Interfaces:**
- Produces (agent):
  - `fm_process` komutu: `{"running": bool, "exe": string|null}`.
  - Windows'ta `find_fm()` ve `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` +
    `QueryFullProcessImageNameW` kullanır. Diğer platformlarda `{"running": false, "exe": null}`.
- Produces (app):
  - `pub struct FmInstall { pub dir: PathBuf, pub source: FmSource }`.
  - `pub enum FmSource { Running, Steam, GamePass, Saved }`.
  - `pub fn is_fm_dir(dir: &Path) -> bool`.
  - `pub fn fm_dir_from_exe(exe: &Path) -> Option<PathBuf>`: `fm.exe`'nin klasörü; `is_fm_dir` değilse None.
  - `pub fn parse_library_folders(vdf: &str) -> Vec<PathBuf>`: `"path"` değerleri; `\\` → `\`.
  - `pub fn find_fm_installs(saved: Option<&Path>) -> Vec<FmInstall>` (yalnızca Windows):
    - Sıra: Running → Steam → GamePass → Saved.
    - Steam yolu: `HKCU\Software\Valve\Steam\SteamPath` → `steamapps\libraryfolders.vdf`.
    - Game Pass yolu: `A:`–`Z:` sürücülerinde `\XboxGames\Football Manager 27\Content`.
    - Aynı klasör `dir`'in küçük harfli kanonik yoluna göre tekilleştirilir.
  - `pub fn fm_running_from(dir: &Path) -> bool`: agent `fm_process`'in `exe`'si bu klasörde mi.

- [ ] **Step 1: Agent testi.** `fm_process_reports_not_running_without_fm`: simülasyonda `call(json!({"cmd":"fm_process"}))`
  → `running == false`, `exe == null`. Çalıştır → FAIL ("onbekende opdracht").
- [ ] **Step 2: Agent komutunu uygula.** Çalıştır `cargo test -p fm27-agent fm_process` → PASS.
- [ ] **Step 3: App testleri** (geçici klasörlerle: `std::env::temp_dir()/fm27-test-<rastgele>`):
  - `is_fm_dir_requires_exe_and_data`: yalnızca `fm.exe` → false; `fm.exe` + `fm_Data/` → true.
  - `fm_dir_from_exe_returns_parent`.
  - `library_folders_are_parsed_and_deduplicated`:
    - Örnek vdf'te `"path" "C:\\Program Files (x86)\\Steam"` ve `"path" "D:\\Steam"` var.
    - İki yol beklenir.
    - Ayrıca iki aynı klasör, kaynakları ne olursa olsun, birleştirme fonksiyonundan tek kayıt olarak çıkar.
      Birleştirmeyi yapan iç fonksiyon `dedup_installs(Vec<FmInstall>) -> Vec<FmInstall>` olarak test edilir.
  - Çalıştır → FAIL.
- [ ] **Step 4: Fonksiyonları uygula.** Çalıştır `cargo test -p fm27-trainer bridge_install` → PASS.
- [ ] **Step 5: Bu makinede elle doğrula.** Debug derlemesinde geçici bir `#[test] #[ignore]`
  `print_found_installs` çalıştır: `cargo test -p fm27-trainer print_found_installs -- --ignored --nocapture`.
  Beklenen: `D:\Steam\steamapps\common\Football Manager 27` (Steam) listede.
- [ ] **Step 6: Commit.** Mesaj: `feat(bridge-install): FM27 kurulumlarını bul (çalışan FM, Steam, Game Pass)`.

### Task 3: İnceleme ve güvenli kurulum

**Files:**
- Modify: `app/src/bridge_install.rs`

**Interfaces:**
- Consumes: `EMBEDDED_DLL`, `embedded_sha()`, `sha256_hex()` (Task 1).
- Produces:
  - `pub enum BridgeState { NoBepInEx, NotInstalled, Outdated { installed_sha: String }, UpToDate }`.
  - `pub struct Inspection { pub state: BridgeState, pub strays: Vec<PathBuf> }`.
  - `pub fn inspect(dir: &Path, embedded_sha: &str) -> Inspection`:
    - `strays` = `BepInEx\plugins\` altında yinelemeli bulunan, adı `FM27Trainer.Bridge.dll` olan ve hedef
      dosya olmayan dosyalar.
  - `pub enum InstallError { FmRunning, NoBepInEx, Io(String), Verify }`, `Display`'i `t!` ile.
  - `pub fn install(dir: &Path, dll: &[u8], fm_running: &dyn Fn(&Path) -> bool) -> Result<(), InstallError>`:
    1. Kontroller: `fm_running(dir)` → `FmRunning`; BepInEx yok → `NoBepInEx`.
    2. Başıboş kopyalar: hepsini `<ad>.disabled` olarak yeniden adlandır (hedef varsa üzerine).
    3. Klasör: `plugins\FM27Trainer.Bridge\` oluştur.
    4. Yedek: hedef dosya varsa `.bak` olarak kopyala.
    5. Yazma: `FM27Trainer.Bridge.dll.tmp` dosyasına yaz, sonra `std::fs::rename` ile değiştir.
    6. Doğrulama: geri oku ve özeti karşılaştır; tutmazsa `Verify`.

- [ ] **Step 1: Testleri yaz** (geçici klasörde sahte FM: `fm.exe`, `fm_Data/`, `BepInEx/core/BepInEx.Unity.IL2CPP.dll`):
  - `inspect_reports_each_state`: BepInEx yok → `NoBepInEx`; DLL yok → `NotInstalled`; farklı içerik →
    `Outdated` ve doğru `installed_sha`; aynı içerik → `UpToDate`.
  - `install_writes_dll_and_keeps_backup`: eski içerik `b"old"` → kurulumdan sonra hedef `== dll`,
    `.bak == b"old"`, `.tmp` yok.
  - `install_refuses_when_running`: `fm_running` true döner → `Err(FmRunning)`, hedef dosya değişmemiş.
  - `install_refuses_without_bepinex`: `Err(NoBepInEx)`, `plugins` klasörü oluşturulmamış.
  - `install_disables_stray_copies`: `BepInEx/plugins/FM27Trainer.Bridge.dll` (kökte) var → kurulumdan sonra
    `…/plugins/FM27Trainer.Bridge.dll.disabled` var, kökte DLL yok, doğru yerde DLL var.
  - `install_touches_nothing_else`: `plugins/OtherMod/OtherMod.dll` ve `BepInEx/config/x.cfg` kurulumdan önce ve
    sonra bayt bayt aynı.
- [ ] **Step 2: Çalıştır.** Beklenen: FAIL.
- [ ] **Step 3: `inspect` ve `install`'u uygula.**
- [ ] **Step 4: Çalıştır** `cargo test -p fm27-trainer bridge_install` → hepsi PASS.
- [ ] **Step 5: Commit.** Mesaj: `feat(bridge-install): durum incelemesi ve güvenli kurulum (yedek, başıboş kopyalar, FM açıkken yok)`.

### Task 4: Ayarlar, açılış kontrolü ve otomatik güncelleme

**Files:**
- Modify: `app/src/gui.rs` (`Settings`, `App` alanları, açılış ve tick)
- Modify: `app/src/bridge_install.rs` (karar fonksiyonu)
- Modify: `app/src/updater.rs` (eski DLL kopyalama kodu ve testi kaldırılır)

**Interfaces:**
- Consumes: `find_fm_installs`, `inspect`, `install`, `fm_running_from` (Task 2–3).
- Produces:
  - `pub fn should_auto_install(state: &BridgeState, fm_running: bool, auto: bool) -> bool`: yalnızca
    `NotInstalled | Outdated` ve `!fm_running` ve `auto` iken true.
  - `App` alanları:
    - `bridge: Option<BridgeView>`, `struct BridgeView { pub installs: Vec<FmInstall>, pub selected: usize, pub inspection: Inspection, pub fm_running: bool, pub last_error: Option<String> }`.
    - `fn refresh_bridge(&mut self)`: bul + incele.
    - `fn apply_bridge_auto(&mut self)`: `should_auto_install` true ise kur, sonucu `set_status`'a yaz.

- [ ] **Step 1: Testler.**
  - `auto_install_respects_setting_and_fm_running`, tüm durum/bayrak birleşimleri:
    `(NotInstalled, false, true) → true`; `(Outdated, false, true) → true`; `(Outdated, true, true) → false`;
    `(Outdated, false, false) → false`; `(UpToDate, false, true) → false`; `(NoBepInEx, false, true) → false`.
  - `settings_bridge_fields_default`: `Settings::default().auto_update_bridge == true`, `fm_dir == None`. Alanları
    olmayan eski bir ayar dosyası `auto_update_bridge == true` ile açılır.
- [ ] **Step 2: Çalıştır** → FAIL.
- [ ] **Step 3: Uygula.**
  - Açılışta (Windows) `refresh_bridge` ve `apply_bridge_auto` çalışır.
  - `live.connected` true'dan false'a geçtiğinde, yani FM kapandığında, ikisi bir kez daha çalışır.
  - Seçilen klasör değişince `settings.fm_dir` kaydedilir.
  - Durum mesajı:
    - Başarı: `t!("Spelplugin bijgewerkt.", "Game plugin updated.", "Oyun eklentisi güncellendi.")`.
    - FM açık: `t!(…, "Close FM27 to update the game plugin.", "Oyun eklentisini güncellemek için FM27'yi kapatın.")`.
  - `updater.rs`'teki `bridge_dir` kopyalama bloğu ve `find_extracted_files`'ın DLL dönüşü kaldırılır. İlgili
    updater testi, artık yalnızca exe'yi doğrulayacak şekilde güncellenir.
- [ ] **Step 4: Çalıştır** `cargo test -p fm27-trainer` → hepsi PASS. `cargo clippy -p fm27-trainer`: değişen
  satırlarda yeni uyarı yok.
- [ ] **Step 5: Commit.** Mesaj: `feat(bridge-install): açılışta kontrol ve otomatik güncelleme; güncelleyicinin eski DLL kopyası kaldırıldı`.

### Task 5: "Oyun eklentisi" kartı ve `--setup`

**Files:**
- Modify: `app/src/gui.rs` (`render_setup_flow` içine ilk kart; Ayarlar sayfasına aynı kart; `show_setup` başlangıcı)
- Modify: `app/Cargo.toml` (`[target.'cfg(windows)'.dependencies] rfd = "0.15"`)
- Modify: `app/src/i18n_de.rs`, `i18n_es.rs`, `i18n_fr.rs`, `i18n_it.rs` (yeni İngilizce anahtarların çevirileri)

**Interfaces:**
- Consumes: `App::bridge`, `refresh_bridge`, `install` (Task 3–4).
- Produces: `fn render_bridge_card(&mut self, ui: &mut Ui)`: kurulum ekranında ve Ayarlar'da kullanılır.

- [ ] **Step 1: Kartı uygula.** `theme::step_card_status` kullan. Spec'teki tabloya göre durum ve düğme:
  - FM bulunamadı: "FM klasörünü seç". `rfd::FileDialog::new().pick_folder()` çağrılır; seçilen klasör
    `is_fm_dir` değilse hata gösterilir.
  - BepInEx yok: açıklama ve README kurulum bölümüne bağlantı, düğme yok.
  - Kurulu değil / eski: "Kur" / "Güncelle".
  - Güncel: ✓.
  - FM açık: düğme devre dışı ve "FM'yi kapatınca kurulacak".
  - Diğerleri:
    - Birden fazla kurulum varsa `egui::ComboBox` gösterilir.
    - Başıboş kopya varsa bir satırla bildirilir.
    - Ayarlar kartında ayrıca `auto_update_bridge` anahtarı bulunur.
- [ ] **Step 2: `--setup`.** `show_setup` başlangıcı: `FM27_SETUP` ortam değişkeni varsa, ya da
  `std::env::args().any(|a| a == "--setup")`, ya da (Windows) bridge durumu `NotInstalled | Outdated` ise true.
  `main.rs`'teki `cli()` `--setup`'ı tanımadığı için GUI'ye düşer (değişiklik yok).
- [ ] **Step 3: Görsel kontrol.** `FM27_LANG=tr FM27_WINDOW=1320x880 FM27_PAGE=home FM27_SETUP=1 FM27_SNAPSHOT=<scratchpad>/setup.png`
  ile ekran görüntüsü al; kartın göründüğünü kontrol et. Aynısını `FM27_PAGE=settings` için yap.
- [ ] **Step 4: Testleri ve clippy'yi çalıştır.** `cargo test -p fm27-trainer` → PASS; değişen satırlarda yeni
  uyarı yok.
- [ ] **Step 5: Commit.** Mesaj: `feat(setup): kurulum ekranında ve Ayarlar'da Oyun eklentisi kartı, --setup`.

### Task 6: Setup.exe, CI, belgeler

**Files:**
- Create: `installer/fm27-trainer.iss`
- Modify: `.github/workflows/release.yml` (Windows işi)
- Modify: `docs/RELEASING.md`, `README.md`, `README.tr.md` (kurulum bölümleri), `CLAUDE.md` (kısa not)

**Interfaces:**
- Consumes: `target/release/fm27-trainer.exe`; sürüm `app/Cargo.toml`'dan.
- Produces: `dist/FM27-Training-Assistant-Setup.exe`.

- [ ] **Step 1: `installer/fm27-trainer.iss`.**
  - Temel ayarlar: `AppName=FM27 Training Assistant`, `AppVersion` `/DAppVersion=` ile gelir,
    `DefaultDirName={localappdata}\Programs\FM27 Training Assistant`, `PrivilegesRequired=lowest`,
    `DisableProgramGroupPage=yes`.
  - Diller: `Languages` = English + Turkish.
  - Dosya: `FM27 Training Assistant.exe`.
  - Kısayollar: `[Icons]` Başlat menüsü; masaüstü `Tasks: desktopicon` ile ve `Flags: unchecked`.
  - Son ekran: `[Run]` `Parameters: "--setup"`, `Flags: nowait postinstall skipifsilent`.
  - Kaldırma ekranı: bridge'e dokunulmadığını söyleyen satır `[Messages]`/`[CustomMessages]` ile EN/TR.
- [ ] **Step 2: Yerel derleme.** Inno Setup kuruluysa
  `iscc /DAppVersion=1.5.1 /O dist installer\fm27-trainer.iss` çalıştır. Beklenen: `dist\FM27-Training-Assistant-Setup.exe`.
  Kurulu değilse bu adım CI'da (Step 3) doğrulanır.
- [ ] **Step 3: `release.yml`.**
  - Windows işi:
    - Bridge'i Actions'ta derleme adımı kaldırılır.
    - `cargo test -p fm27-trainer bridge_install::tests::bridge_dist_matches_source` eklenir.
    - Inno Setup kurulur: `choco install innosetup -y`.
    - `iscc` ile Setup.exe üretilir. Sürüm `app/Cargo.toml`'dan okunur.
    - `SHA256SUMS-windows.txt`'ye Setup.exe satırı eklenir.
    - Release dosyalarına Setup.exe eklenir.
  - Zip adımı aynı kalır.
- [ ] **Step 4: Belgeler.**
  - `docs/RELEASING.md`:
    1. `pwsh tools/build-bridge.ps1` ve `bridge/dist`'i commit et.
    2. Sürümü artır.
    3. Etiket.

    "DLL'i elle yükle" bölümü kaldırılır.
  - `README.md`/`README.tr.md`: Kurulum = "Setup.exe'yi çalıştır; BepInEx 6 kuruluysa bridge kendiliğinden
    kurulur". Zip "kurulumsuz kullanım" olarak kalır. Elle kopyalama adımları kaldırılır. SmartScreen notu
    eklenir.
- [ ] **Step 5: Commit.** Mesaj: `feat(installer): Inno Setup Setup.exe, CI ve kurulum belgeleri`.

### Task 7: Bu makinede uçtan uca doğrulama

**Files:** yok (yalnızca doğrulama; FM'ye yazma, kullanıcının onayıyla)

- [ ] **Step 1: Yedek.** Kurulu DLL'i yedek klasörüne kopyala ve özetini not et:
  `%USERPROFILE%\Documents\FM27Trainer-backups\bridge-<tarih>`.
- [ ] **Step 2: FM kapalıyken açılış.** Uygulamayı FM kapalıyken aç. Kurulu DLL'in özeti gömülü olandan farklı
  olmalı: kurulu olan `3ce807…`, gömülü olanın özeti sürüm damgası yüzünden farklı.
  - Beklenen: "Oyun eklentisi güncellendi".
  - Kurulu DLL'in özeti `embedded_sha()`'ya eşit.
  - `.bak` var.
- [ ] **Step 3: FM açıkken açılış.** Önce kurulu DLL'in yerine eski bir kopyayı koy, sonra FM'yi aç ve uygulamayı aç.
  - Beklenen: kart "FM'yi kapatınca kurulacak" der, dosya değişmez.
  - FM kapatılınca uygulama DLL'i günceller.
- [ ] **Step 4: Bridge FM'de çalışıyor.** FM'de BepInEx log'unda `FM27 Training Assistant Bridge 0.9.2 loaded`
  görülür. Uygulamada ekransız okuma `bepinex-read-result.json`'a yazılır.
- [ ] **Step 5: Setup.exe** (Task 6 Step 2 yerelde üretildiyse).
  - Kurulum: `%LOCALAPPDATA%\Programs\FM27 Training Assistant` oluşur, Başlat menüsü kısayolu oluşur,
    uygulama kurulum ekranıyla açılır.
  - Kaldırma: kaldırınca bridge DLL'i yerinde kalır.
