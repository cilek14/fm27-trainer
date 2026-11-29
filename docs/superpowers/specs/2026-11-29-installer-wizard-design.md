# Kurulum sihirbazı ve bridge'in otomatik kurulumu/güncellenmesi — tasarım

Tarih: 29 Kasım 2026 · Durum: taslak, onay bekliyor · Kapsam: yalnızca Windows

## Neden

Kullanıcılar bridge DLL'ini (`FM27Trainer.Bridge.dll`) FM27'nin `BepInEx\plugins\FM27Trainer.Bridge\` klasörüne
elle kopyalarken zorlanıyor. Ayrıca uygulama güncellemelerinde DLL şimdiye kadar **hiç** güncellenmiyordu:
- Release zip'inde yalnızca exe var.
- Güncelleyici DLL'i yalnızca uygulama klasörünün yanında `BepInEx\plugins\FM27Trainer.Bridge` varsa
  kopyalıyor (`app/src/updater.rs`, `install_windows`).

Sonuç olarak kullanıcılarda eski bridge'ler kalıyor. Uygulama ile bridge'in sürümü birbirinden kopuyor.

## Hedefler

1. **Tek tıkla kurulum:** `Setup.exe` uygulamayı kurar, kısayol oluşturur ve uygulamayı açar. Uygulama
   bridge'i FM klasörüne kendiliğinden kurar.
2. **Güncellemede bridge de güncellenir:** Her uygulama sürümü kendi bridge'ini taşır. Kurulu bridge farklıysa
   uygulama onu yeniler.
3. **Kullanıcı ne olduğunu görür:** FM bulundu mu, BepInEx var mı, bridge kurulu ve güncel mi; hepsi tek bir
   yerde ve anlaşılır biçimde görünür.

## Hedef olmayanlar

- **BepInEx'in kendisini kurmak.** Kullanıcının kararı (seçenek A): BepInEx yoksa sihirbaz bunu söyler ve
  kurulum talimatına bağlantı verir, kendisi kurmaz.
- **macOS.** Mac DMG akışı değişmez.
- **Uygulamayı Program Files'a kurmak, yönetici izni istemek.**

## Kaçınılacaklar (çalışsa bile başarısızlık sayılır)

- **FM açıkken DLL'i değiştirmeye çalışmak.** Dosya kilitlidir ve yarım yazılmış bir eklenti FM'yi bozabilir.
- **Kullanıcının başka modlarına, BepInEx yapılandırmasına ya da `BepInEx\plugins` içindeki başka klasörlere
  dokunmak.** Yalnızca `plugins\FM27Trainer.Bridge\FM27Trainer.Bridge.dll` yazılır.
- **Yanlış FM klasörüne yazmak.** FM27 olduğundan emin olunmayan bir klasöre DLL yazılmaz.
- **Kullanıcıya sormadan ağdan bir şey indirip oyun klasörüne yazmak.** DLL uygulamanın içinden gelir,
  indirilmez.
- **Mevcut zip ile güncelleme akışını bozmak.** Zip ile kullanan herkes de bridge güncellemesini almalı.

## Kısıtlar

- Bridge DLL'i GitHub Actions'ta derlenemiyor: yerel FM27 ve BepInEx interop dosyalarına ihtiyaç duyuyor
  (`docs/RELEASING.md`).
- .NET SDK, sürüm bilgisine o anki git commit'ini yazıyor. Kaynak aynı olsa da commit değişince DLL'in
  özeti değişir.
- FM kurulumu Steam'de herhangi bir kitaplıkta (`<kitaplık>\steamapps\common\Football Manager 27`) ya da Game
  Pass'te (`…\XboxGames\Football Manager 27\Content`) olabilir.
- Uygulamanın güncelleyicisi Windows'ta zip'i indirip exe'yi yerinde değiştiriyor. Exe'nin bulunduğu klasör
  kullanıcı tarafından yazılabilir olmalı.

## Yaklaşımlar

1. **Klasik kurulum programı (Inno Setup).** FM'yi bulma, BepInEx'i kontrol etme ve DLL'i kopyalama kurulum
   programında; DLL release'ten indirilir. Elendi:
   - Güncellemede DLL'i yenilemek için aynı mantığın uygulamada ikinci kez yazılması gerekir.
   - DLL'i release'e elle yüklemek unutulursa kurulum DLL'siz kalır.
2. **Sihirbaz yalnızca uygulamanın içinde.** Ayrı kurulum programı yok. Elendi: "programı kuran" bir şey yok
   (kullanıcı zip'i kendisi açar, kısayol yok). Kullanıcı programın da kurulmasını istedi.
3. **İkisinin birleşimi, DLL exe'ye gömülü — seçilen (kullanıcı kararı).** Gerekçe:
   - Kurulum ve güncellemenin ikisi de tek bir kodla çözülür.
   - Her uygulama sürümü kendi bridge'ini taşıdığı için sürümler birbirine kilitlenir.
   - Elle yapılan adım "release'ten önce derleyip depoya koy"a iner.

## Tasarım

### 1. Bridge DLL'i depoda ve exe'nin içinde

- Derlenmiş DLL depoda **`bridge/dist/FM27Trainer.Bridge.dll`** yolunda tutulur (`bridge/bin` git'te yok sayılır,
  `dist` değil).
- Yanına bir **`bridge/dist/SOURCE.sha256`** dosyası konur. Bu dosya, DLL'in derlendiği kaynak dosyaların
  (`bridge/*.cs`, `bridge/*.csproj`) birleşik SHA-256 özetini tutar.
- Uygulama derlenirken DLL `include_bytes!` ile exe'ye gömülür. Gömülü DLL'in özeti derleme sırasında
  hesaplanır ve sabit olarak saklanır.
- **Gömülü DLL'in kimliği** dosyanın SHA-256 özetidir. Kurulu DLL'le karşılaştırma bu özetle yapılır; sürüm
  numarasıyla yapılmaz (sürüm bilgisi her commit'te değişir).
- **Güvence:**
  - Bir `cargo test`, `SOURCE.sha256`'nın şimdiki bridge kaynağıyla eşleştiğini kontrol eder. Kaynak değişip
    DLL yeniden derlenmediyse test düşer ve "bridge/dist'i yeniden derle" der.
  - CI aynı testi çalıştırır.
- **Yeniden derleme betiği** `tools/build-bridge.ps1`:
  - DLL'i derleyip `bridge/dist/`'e kopyalar.
  - `SOURCE.sha256`'yı yazar.
- `docs/RELEASING.md` adımı buna göre güncellenir: release'ten önce betiği çalıştır ve commit et.

### 2. Bridge yöneticisi (yeni modül `app/src/bridge_install.rs`, yalnızca Windows)

Saf işlevler, test edilebilir:

- **`find_fm_installs() -> Vec<FmInstall>`**: FM27 kurulumlarını arar, sırayla:
  1. Çalışan `fm.exe`'nin yolu (agent `mem.rs` zaten pid'i buluyor; yolu `QueryFullProcessImageNameW` ile).
  2. Steam: kayıt defterindeki `HKCU\Software\Valve\Steam\SteamPath` →
     `steamapps\libraryfolders.vdf`'teki her kitaplık → `steamapps\common\Football Manager 27`.
  3. Game Pass: her sürücüde `\XboxGames\Football Manager 27\Content`.
  4. Kullanıcının daha önce seçtiği klasör (ayarlarda `fm_dir`).

  Bir klasör FM27 sayılır ancak içinde `fm.exe` ve `fm_Data` varsa. Aynı klasör tekrar sayılmaz.
- **`inspect(dir) -> BridgeState`**:
  - `NoBepInEx`: `BepInEx\core\BepInEx.Unity.IL2CPP.dll` yok.
  - `NotInstalled`: BepInEx var, DLL yok.
  - `Outdated { installed_sha }`: DLL var, özeti gömülü olandan farklı.
  - `UpToDate`.
- **`install(dir) -> Result<(), InstallError>`**:
  - FM o klasörden çalışıyorsa `FmRunning` hatası verir, hiçbir şey yazmaz.
  - Aksi hâlde `BepInEx\plugins\FM27Trainer.Bridge\` klasörünü oluşturur ve DLL'i yazar: önce geçici bir
    dosyaya, sonra yeniden adlandırarak. Eski DLL varsa önce `FM27Trainer.Bridge.dll.bak` olarak saklanır.
  - Yazdıktan sonra okuyup özeti kontrol eder.
- **Başıboş kopyalar.** `inspect`, `BepInEx\plugins\` altında başka bir yerde aynı adlı bir
  `FM27Trainer.Bridge.dll` daha var mı diye bakar (örneğin elle doğrudan `plugins\` içine kopyalanmış).
  BepInEx ikisini de yüklerse eklenti iki kez çalışır ve komutlar iki kez gider.
  - `install`, bu kopyaları silmez; yanlarına `.disabled` uzantısıyla yeniden adlandırır. Sadece bu adı
    taşıyan dosyaya dokunur.
  - Kart bunu bir satırla bildirir.
- Bu modül yalnızca `BepInEx\plugins\FM27Trainer.Bridge\` altına yazar; tek istisna yukarıdaki yeniden
  adlandırmadır.

### 3. Uygulama içi sihirbaz

- **Yeri:** Mevcut "Nasıl bağlanırım" kurulum ekranı (`gui.rs`, `render_setup_flow`). İlk adım olarak yeni bir
  **"Oyun eklentisi"** kartı eklenir; mevcut 3 adım ardından gelir.
- **Kartın gösterdiği:** Bulunan FM klasörü, durum ve tek bir düğme.

  | Durum | Gösterilen | Düğme |
  |---|---|---|
  | FM bulunamadı | Açıklama | "FM klasörünü seç" (klasör seçme penceresi) |
  | BepInEx yok | Açıklama ve kurulum talimatı bağlantısı (README) | — |
  | Kurulu değil / eski | Durum | "Kur" / "Güncelle" |
  | Güncel | ✓ | — |
  | FM açık | "FM'yi kapatınca kurulacak" | Düğme devre dışı |

  Birden fazla FM kurulumu bulunursa bir seçim kutusu gösterilir. Seçim ayarlarda `fm_dir` olarak saklanır.
- **Ne zaman açılır:**
  - Uygulama `--setup` ile başlatılırsa (Setup.exe böyle açar).
  - Bridge durumu `NotInstalled` ya da `Outdated` ise ilk açılışta kurulum ekranı kendiliğinden açılır.
- **Ayarlar sayfası:** Aynı kart Ayarlar'da da durur, böylece kullanıcı istediği zaman tekrar kurabilir.

### 4. Güncellemede bridge'i yenilemek

- Uygulama her açılışta, kayıtlı ya da bulunan FM klasörü için `inspect` çalıştırır.
- Durum `Outdated` ise:
  - FM kapalıysa sormadan yeniler. Kullanıcı bunu kurulumda kabul etti; bridge uygulamanın parçası. Bir
    bildirim gösterilir: "Oyun eklentisi güncellendi".
  - FM açıksa kart "FM'yi kapatınca güncellenecek" der. Uygulama, FM kapandığında (bağlantı koptuğunda) bir kez
    daha dener.
- **Ayarlar → "Oyun eklentisini otomatik güncelle"** (varsayılan açık). Kapalıysa `Outdated` durumunda yalnızca
  kart ve "Güncelle" düğmesi gösterilir, kendiliğinden yazılmaz. Bu, bilerek farklı bir DLL kullananlar için
  (örneğin geliştirme sırasındaki deneme sürümleri); aksi hâlde her açılışta ezilirdi.
- Eski güncelleyici kodu (`updater.rs`'teki "zip'te DLL varsa uygulamanın yanına kopyala") kaldırılır; işi artık
  bridge yöneticisi yapar.

### 5. Setup.exe (Inno Setup)

- Kurulum yeri: `%LOCALAPPDATA%\Programs\FM27 Training Assistant\`. Yönetici izni yok (`PrivilegesRequired=lowest`).
  Bu klasör yazılabilir olduğu için güncelleyici çalışmaya devam eder.
- Yaptıkları:
  - Exe'yi kopyalar.
  - Başlat menüsü kısayolu oluşturur; isteğe bağlı olarak masaüstü kısayolu da.
  - Kaldırma kaydı oluşturur.
  - Son ekranda "FM27 Training Assistant'ı aç" seçeneği (varsayılan açık) uygulamayı `--setup` ile başlatır.
- **Kaldırma:** Uygulamayı ve kısayolları kaldırır. Bridge DLL'ine dokunmaz; FM klasörü kurulum programının
  değil, uygulamanın alanı. Kaldırma ekranında bunu söyleyen bir satır bulunur.
- **Dil:** Türkçe ve İngilizce (Inno Setup'ın hazır çevirileri).
- **İmza:** Exe gibi imzasız. Windows SmartScreen uyarısı olası; README'de belirtilir.

### 6. CI ve release

- `release.yml`'in Windows işi:
  - Bridge kaynak testini de çalıştırır.
  - Inno Setup'ı kurar (`choco install innosetup`) ve `installer/fm27-trainer.iss`'den
    `FM27-Training-Assistant-Setup.exe`'yi üretir.
  - Zip'e ek olarak Setup.exe'yi de release'e koyar ve `SHA256SUMS`'a ekler.
- Zip ve güncelleyicinin indirdiği dosya aynı kalır.
- "Bridge'i Actions'ta derle" adımı kaldırılır; DLL artık depodan geliyor.
- `docs/RELEASING.md`:
  1. `tools/build-bridge.ps1`.
  2. Sürümü artır.
  3. Commit ve etiket.

  "DLL'i elle yükle" adımı kalkar.
- README kurulum bölümleri (EN/TR) "Setup.exe'yi çalıştır" olarak yeniden yazılır. Elle kopyalama adımı
  kaldırılır; zip "kurulumsuz kullanım" olarak kalır.

## Kullanıcının kararları

- Yaklaşım 3 (Setup.exe ve uygulama içi sihirbaz, DLL exe'ye gömülü).
- BepInEx yoksa yalnızca tespit edip bildirmek; kurmamak (seçenek A).
- Neden: elle kopyalamayı ortadan kaldırmak ve güncellemelerde DLL'in de güncellenmesini sağlamak.

## Uygulayıcıya bırakılanlar ve benim kararlarım

Aşağıdakileri ben seçtim; kullanıcı okurken itiraz edebilir:

- Kurulum yeri `%LOCALAPPDATA%\Programs\…`, yönetici izni yok.
- Bridge'in kimliği sürüm numarası değil, dosya özeti.
- Güncel olmayan bridge FM kapalıysa sormadan yenilenir; eski DLL `.bak` olarak saklanır.
- Kaldırma bridge'e dokunmaz.
- Masaüstü kısayolu isteğe bağlı, Başlat menüsü kısayolu her zaman.
- `plugins\` altındaki başıboş bridge kopyaları silinmez, `.disabled` olarak yeniden adlandırılır.
- "Oyun eklentisini otomatik güncelle" ayarı varsayılan olarak açık.
- Uygulayıcıya: kart tasarımının ayrıntıları (mevcut `theme::step_card_status` kullanılır), kayıt defteri ve
  `libraryfolders.vdf` okuma kodu, Inno Setup betiğinin ayrıntıları, testlerin yapısı.
