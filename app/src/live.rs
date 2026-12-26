//! Toestand van de verbinding met FM27 (via de module): club, selectie en training.
//! Alle opdrachten lopen in de achtergrond; de UI leest alleen deze toestand.

use chrono::{Duration, NaiveDate};
use eframe::egui;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::time::Instant;

use crate::agent;
use crate::live_training::{self, Outcome};
use crate::model::Effectiveness;
use crate::planner::PlannerSettings;
use crate::t;

#[derive(Default)]
struct Snapshot {
    club: Option<Value>,
    squad: Option<Vec<Value>>,
    club_squads: Option<Vec<Value>>,
    teams: Option<Value>,
    message: String,
    error: bool,
    untested: Option<bool>,
    /// hangi manager/takım için okundu: takım bu arada değiştiyse kadro atılır (eski takımın kadrosu
    /// yeni takımın listesine karışmasın)
    choice: Option<(Option<u32>, Option<usize>)>,
    /// `select` başarılı oldu (agent artık `choice`'ta)
    selected: bool,
    /// `ping`'in pid'i (FM süreci)
    pid: Option<u64>,
}

/// Bir manager/takımın son okunan verisi: takım değişince saklanır, geri dönünce hemen gösterilir
/// (arka planda tazelenir), boş ekran yerine.
#[derive(Default)]
struct TeamCache {
    squad: Vec<Value>,
    training: Option<Outcome>,
    fm_had: HashMap<NaiveDate, [u16; 3]>,
    reverted_days: HashSet<NaiveDate>,
    keep: KeepState,
}

/// Otomatik korumanın takım başına hafızası.
#[derive(Default)]
struct KeepState {
    /// uygulamanın 301 yazdığı (gün, slot): FM orada 300 yaparsa kabul edilir
    app_recovery: HashSet<(NaiveDate, usize)>,
    /// gün → uygulamanın o güne en son yazdığı kodlar: FM'nin gerçekten değiştirip değiştirmediği buna göre
    last_written: HashMap<NaiveDate, [u16; 3]>,
    /// gün → (sayıldığı oyun günü, geri alma sayısı); yalnızca FM'nin gerçek değişiklikleri sayılır
    revert_counts: HashMap<NaiveDate, (NaiveDate, u32)>,
    /// FM'nin ısrarla değiştirdiği, otomatik korunmayan günler → bırakıldığı oyun günü (o oyun günü boyunca)
    given_up: HashMap<NaiveDate, NaiveDate>,
    /// son otomatik okumanın takvim özeti (hızlı modda değişmediyse planlama/yazma yok)
    calendar_hash: Option<u64>,
    /// planlayıcı ayarları + TE özeti: değişince sayaç ve bırakılan günler sıfırlanır
    plan_key: Option<u64>,
}

/// Bir yazmada değişen bir gün (`KeepState::note_written`).
#[derive(Debug, PartialEq)]
struct WrittenDay {
    date: NaiveDate,
    weekday: usize,
    /// FM'nin o gündeki hâli
    fm_had: [u16; 3],
    /// uygulamanın son yazdığına göre FM değiştirmiş mi (None: bu gün daha önce yazılmadı, bilinmiyor)
    fm_changed: Option<bool>,
    /// bu yazmayla otomatik koruma günü bıraktı
    gave_up: bool,
}

impl KeepState {
    /// Geçmiş günleri ve önceki oyun günlerinde bırakılanları unut.
    fn prune(&mut self, today: NaiveDate) {
        self.app_recovery.retain(|(d, _)| *d > today);
        self.last_written.retain(|d, _| *d > today);
        self.revert_counts.retain(|d, _| *d > today);
        self.given_up.retain(|d, on| *d > today && *on == today);
    }

    /// Otomatik korumanın bırakacağı günler (bugünün oyun gününde bırakılanlar).
    fn leave(&self) -> HashSet<NaiveDate> {
        self.given_up.keys().copied().collect()
    }

    /// Ayarlar ya da TE değişti: plan değişeceği için yazmalar FM'ye değil plana bağlı; sayaçları sıfırla.
    fn set_plan_key(&mut self, key: u64) {
        if self.plan_key != Some(key) {
            self.plan_key = Some(key);
            self.revert_counts.clear();
            self.given_up.clear();
        }
    }

    /// Bir yazmanın sonucunu kaydet: uygulamanın yazdığı 301'ler ve günlerin son yazılan kodları. Otomatik
    /// yazmada yalnızca FM'nin uygulamanın yazdığını gerçekten değiştirdiği günler sayılır (planın kendisi
    /// değiştiyse değil); elle yazma yazdığı günleri bırakılanlardan çıkarır.
    fn note_written(&mut self, o: &Outcome, auto: bool) -> Vec<WrittenDay> {
        let mut out = Vec::new();
        for w in o.weeks.iter().filter(|w| w.written > 0) {
            self.app_recovery.extend(live_training::recovery_written(w));
            for d in 0..7.min(w.current.len()).min(w.planned.len()) {
                if !w.editable[d] || w.current[d] == w.planned[d] {
                    continue;
                }
                let date = w.start + Duration::days(d as i64);
                let fm_changed = self.last_written.get(&date).map(|x| *x != w.current[d]);
                self.last_written.insert(date, w.planned[d]);
                let mut gave_up = false;
                if !auto {
                    self.given_up.remove(&date);
                    self.revert_counts.remove(&date);
                } else if fm_changed == Some(true) {
                    let game_day = o.today.unwrap_or(date);
                    if live_training::note_revert(&mut self.revert_counts, date, game_day) && !self.given_up.contains_key(&date) {
                        self.given_up.insert(date, game_day);
                        gave_up = true;
                    }
                }
                out.push(WrittenDay { date, weekday: d, fm_had: w.current[d], fm_changed, gave_up });
            }
        }
        out
    }
}

/// Planı etkileyen girdilerin özeti (TE değerleri + planlayıcı ayarları; TE'nin kaynağı/tarihi hariç).
fn plan_key(eff: &Effectiveness, settings: &PlannerSettings) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(&(&eff.factors, &eff.components, &eff.overall, settings)).unwrap_or_default().hash(&mut h);
    h.finish()
}

type Choice = (Option<u32>, Option<usize>);

/// Sonuç: takvim okundu/yazıldı. `choice` = işin başladığı manager/takım; takım bu arada değiştiyse
/// sonuç (eski takımın takvimi) gösterilmez.
struct TrainResult {
    write: bool,
    auto: bool,
    choice: (Option<u32>, Option<usize>),
    /// `select` bu işte başarıyla gönderildi ya da gerekmedi (agent zaten bu takımda)
    selected: bool,
    /// agent'ın gördüğü FM süreci (`ping` pid'i)
    pid: Option<u64>,
    result: Result<Outcome, String>,
}

/// Regel in het logboek van de trainingspagina.
#[derive(Clone)]
pub struct LogEntry {
    pub at: chrono::DateTime<chrono::Local>,
    #[allow(dead_code)]
    pub text: String,
    #[allow(dead_code)]
    pub auto: bool,
}

/// Otomatik geri alma etkinlik kaydı (son 20 kayıt, bellek içi).
#[derive(Clone, Debug)]
pub struct AutoEvent {
    #[allow(dead_code)]
    pub at: chrono::DateTime<chrono::Local>,
    pub text: String,
}

pub struct LiveState {
    pub connected: bool,
    /// Wat er de laatste keer gebeurde met de training (nieuwste eerst).
    pub log: Vec<LogEntry>,
    pub auto_events: Vec<AutoEvent>,
    pub reverted_days: HashSet<NaiveDate>,
    pub last_check: Option<chrono::DateTime<chrono::Local>>,
    /// Dagen die deze sessie zijn (terug)gezet.
    pub fixed_total: usize,
    /// Per dag: wat FM had ingepland voordat de app het terugzette.
    pub fm_had: HashMap<NaiveDate, [u16; 3]>,
    pub club: Option<Value>,
    pub squad: Vec<Value>,
    pub club_squads: Vec<Value>,
    pub training: Option<Outcome>,
    pub status: String,
    pub status_error: bool,
    pub train_status: String,
    pub train_error: bool,
    /// `train_error` bir yazma işinden mi (arka plandaki okuma hatası değil).
    train_error_write: bool,
    /// Elle yazmadan sonra kalıcı not (Ana ekran / Takvim): FM'nin açık antrenman ekranı yenilenmez; pazar günü
    /// otomatik takip kapalıysa FM o gece yazılanın üzerine yazar (`train_note_warn`). Oyun günü değişince silinir.
    pub train_note: String,
    pub train_note_warn: bool,
    /// Aanpassen op een FM-build die nog niet live getest is (instelling van de gebruiker).
    pub allow_untested: bool,
    /// De build van FM is niet getest: de module staat op alleen lezen (tenzij toegestaan).
    pub untested_build: bool,
    /// tactieken en attributen van de selectie, voor de tactiekhulp (op verzoek opgehaald)
    pub tactics: Option<crate::tactics::Data>,
    pub tactics_error: String,
    /// managers in de save en teams van de club (opdracht `select`; None bij een oudere module)
    pub teams: Option<Value>,
    /// keuze van de gebruiker: (UID van de club van de manager, plek van het team voor de training)
    pub choice: (Option<u32>, Option<usize>),
    /// Altyapı takımlarında Akademi Gelişim Modu (gelişim seansları + genç oyuncular için çift yoğunluk).
    pub youth_dev_mode: bool,
    tactics_rx: Option<mpsc::Receiver<Result<Value, String>>>,
    rx: Option<mpsc::Receiver<Snapshot>>,
    train_rx: Option<mpsc::Receiver<TrainResult>>,
    /// "Fikstürü FM'den oku": FM takviminden okunan sezon takvimi (oyun tarihi, haftalar)
    fixtures_rx: Option<mpsc::Receiver<FixturesResult>>,
    last_auto: Option<Instant>,
    /// takvimi yalnızca okumak için son deneme ("Bu hafta" ve Takvim, otomatik takip kapalıyken de)
    last_overview: Option<Instant>,
    /// FM'nin son okunan oyun tarihi; takım değişince takvim boşalır ama bu kalır ("Bu hafta" yedeği)
    pub game_today: Option<NaiveDate>,
    /// diğer takımların son okunan kadro ve takvimi
    team_cache: HashMap<Choice, TeamCache>,
    /// gösterilen takvim önbellekten geldi: arka planda bir kez salt okuyarak tazele
    training_stale: bool,
    last_poll: Option<Instant>,
    /// oyun tarihi son okumada değişti: otomatik koruma 8 sn beklemeden hemen çalışır
    date_changed: bool,
    /// otomatik korumanın bu takım için hafızası (takım değişince `team_cache`'e gider)
    keep: KeepState,
    /// agent'ta en son başarıyla seçilen manager/takım; aynıysa her işte yeniden `select` yok
    /// (bağlantı kopunca ve takım değişince sıfırlanır)
    agent_choice: Option<Choice>,
    /// `agent_choice`'ın geçerli olduğu FM süreci (ping pid'i): FM yeniden başlarsa modül seçimi unutur
    agent_pid: Option<u64>,
    /// son tam (planlayan) otomatik çalışma: hızlı modda da en az 8 sn'de bir tam çalışılır
    last_full_auto: Option<Instant>,
}

/// Otomatik korumanın aralığı. FM takvimi haftada bir, pazar günü (pazartesiye geçmeden ~6 sn önce)
/// yeniden kurar; o an 1 sn'de bir okuyup yazılır ki tarih dönmeden plan geri gelsin. Bu yalnızca
/// yarın başlayan haftada düzenlenebilir gün varsa (`next_week_open`; dinlenme haftası değil).
/// Tarih değişince hemen çalışır (hızlı ilerlemede salı da kaybolmasın). Diğer durumlarda 8 sn.
pub fn auto_interval(game_date: Option<NaiveDate>, date_changed: bool, next_week_open: bool) -> std::time::Duration {
    use chrono::Datelike;
    if date_changed {
        std::time::Duration::ZERO
    } else if next_week_open && game_date.is_some_and(|d| d.weekday() == chrono::Weekday::Sun) {
        std::time::Duration::from_secs(1)
    } else {
        std::time::Duration::from_secs(8)
    }
}

/// Elle yazma pazar günü yapıldı, otomatik takip kapalı ve yazılan haftalardan biri FM'nin o gece yeniden
/// kurduğu iki haftadan (yarın başlayan hafta ve sonraki) biri mi? O zaman FM yazılanın üzerine yazar.
pub fn sunday_rebuild_overwrites(today: Option<NaiveDate>, written_weeks: impl IntoIterator<Item = NaiveDate>, auto_keep: bool) -> bool {
    use chrono::Datelike;
    let Some(today) = today.filter(|d| d.weekday() == chrono::Weekday::Sun) else {
        return false;
    };
    if auto_keep {
        return false;
    }
    let (first, last) = (today + Duration::days(1), today + Duration::days(13));
    written_weeks.into_iter().any(|start| start <= last && start + Duration::days(6) >= first)
}

/// FM'nin açık antrenman ekranı bellekteki değişikliği hemen göstermez.
pub fn training_screen_hint() -> &'static str {
    t!(
        "Staat het trainingsscherm van FM open, dan toont het de wijziging niet meteen: ga naar een ander scherm en terug, of speel één dag door.",
        "If FM's Training screen is open, it won't show the change right away: switch to another screen and back, or continue one day.",
        "FM'nin antrenman ekranı açıksa değişiklik hemen görünmez: başka bir ekrana geçip geri dönün ya da bir gün ilerletin."
    )
}

/// Pazar günü elle yazma, otomatik takip kapalı: FM bu gece iki haftayı yeniden kurar.
pub fn sunday_rebuild_warning() -> &'static str {
    t!(
        "Het is zondag in FM: vannacht plant FM de komende twee weken opnieuw in en overschrijft deze wijziging. Zet \"Automatisch bijhouden\" aan of schrijf maandag opnieuw.",
        "It's Sunday in FM: tonight FM re-plans the next two weeks and overwrites this change. Turn on \"Auto-keep on plan\" or write again on Monday.",
        "FM'de bugün pazar: FM bu gece önümüzdeki iki haftayı yeniden planlar ve bu değişikliğin üzerine yazar. \"Otomatik takip\" ayarını açın ya da pazartesi yeniden yazın."
    )
}

type FixturesResult = Result<(Choice, NaiveDate, Vec<crate::planner::CalendarWeek>), String>;

/// Hızlı modda tam (planlayan) çalışmalar arası en uzun süre; arada yalnızca takvim özeti karşılaştırılır.
const FULL_AUTO_EVERY: std::time::Duration = std::time::Duration::from_secs(8);

impl Default for LiveState {
    fn default() -> Self {
        LiveState {
            connected: false,
            log: Vec::new(),
            auto_events: Vec::new(),
            reverted_days: HashSet::new(),
            last_check: None,
            fixed_total: 0,
            fm_had: HashMap::new(),
            club: None,
            squad: Vec::new(),
            club_squads: Vec::new(),
            training: None,
            status: String::new(),
            status_error: false,
            train_status: String::new(),
            train_error: false,
            train_error_write: false,
            train_note: String::new(),
            train_note_warn: false,
            allow_untested: false,
            untested_build: false,
            tactics: None,
            tactics_error: String::new(),
            teams: None,
            choice: (None, None),
            date_changed: false,
            keep: KeepState::default(),
            agent_choice: None,
            agent_pid: None,
            last_full_auto: None,
            youth_dev_mode: true,
            tactics_rx: None,
            rx: None,
            train_rx: None,
            fixtures_rx: None,
            last_auto: None,
            last_overview: None,
            game_today: None,
            team_cache: HashMap::new(),
            training_stale: false,
            last_poll: None,
        }
    }
}

impl LiveState {
    pub fn effective_choice(&self) -> (Option<u32>, Option<usize>) {
        self.choice
    }

    pub fn is_youth_team_active(&self) -> bool {
        self.choice.1.is_some()
    }
}

/// Geeft de keuze van manager en team door aan de module; het antwoord is de lijst van managers en teams.
fn select(choice: (Option<u32>, Option<usize>)) -> anyhow::Result<Value> {
    agent::request(json!({"cmd": "select", "club": choice.0, "team": choice.1}))
}

fn short_result(v: &Value) -> String {
    match v {
        Value::Object(m) if m.contains_key("added") => {
            let mut s = t!(
                format!("({} spelers, {} waarden naar 100 %, {} toegevoegd", m["players"], m["items"], m["added"]),
                format!("({} players, {} values to 100%, {} added", m["players"], m["items"], m["added"]),
                format!("({} oyuncu, {} değer %100'e, {} eklendi", m["players"], m["items"], m["added"])
            );
            if m.get("no_room").and_then(|v| v.as_u64()).unwrap_or(0) > 0 {
                s += &t!(
                    format!("; bij {} spelers is de lijst vol: train een week en probeer opnieuw", m["no_room"]),
                    format!("; {} players have a full list: train a week and try again", m["no_room"]),
                    format!("; {} oyuncunun listesi dolu: bir hafta antrenman yapıp tekrar deneyin", m["no_room"])
                );
            }
            s + ")"
        }
        Value::Object(m) if m.contains_key("players") => format!("({} {})", m["players"], t!("spelers", "players")),
        Value::Object(m) if m.contains_key("bans") => format!("({} {})", m["bans"], t!("schorsingen", "bans")),
        Value::Object(m) if m.contains_key("undone") => format!("({})", m["undone"].as_str().unwrap_or("")),
        _ => String::new(),
    }
}

impl LiveState {
    /// Kullanıcının elle yazma düğmeleri: bağlı, boşta ve yazma kilidi yok.
    pub fn can_write(&self) -> bool {
        self.connected && !self.busy() && !crate::individual::writes_locked(self)
    }

    /// Son yazma işinin hatası (Ana ekran gösterir).
    pub fn write_error(&self) -> Option<&str> {
        (self.train_error && self.train_error_write).then_some(self.train_status.as_str())
    }

    /// "Test edilmemiş sürümde yazma" ayarı. Açılınca kilitliyken kalmış yazma hatası silinir.
    pub fn set_allow_untested(&mut self, on: bool) {
        if on && !self.allow_untested {
            self.clear_train_error();
        }
        self.allow_untested = on;
    }

    /// Eski yazma hatasını siler; metni de gider, yoksa başarı bildirimi sanılır.
    fn clear_train_error(&mut self) {
        if self.train_error {
            self.train_error = false;
            self.train_status.clear();
        }
    }

    /// Yarın başlayan hafta (FM'nin pazar yeniden kurulumu) düzenlenebilir mi: dinlenme haftası değil ve
    /// en az bir gün düzenlenebilir. Takvim bilinmiyorsa hayır.
    fn next_week_open(&self) -> bool {
        let Some(today) = self.game_today else { return false };
        let tomorrow = today + Duration::days(1);
        self.training
            .as_ref()
            .is_some_and(|o| o.weeks.iter().any(|w| w.start == tomorrow && !w.rest && w.editable.iter().any(|e| *e)))
    }

    /// Otomatik koruma şu an yazabilir mi (bağlı, yazma kilidi yok, ekran görüntüsü modu değil).
    fn auto_can_run(&self) -> bool {
        let snapshot = std::env::var_os("FM27_SNAPSHOT").is_some();
        let read_only = self.untested_build && !self.allow_untested;
        self.connected && !read_only && !snapshot
    }

    fn auto_every(&self) -> std::time::Duration {
        auto_interval(self.game_today, self.date_changed, self.next_week_open())
    }

    /// Otomatik koruma hızlı modda mı (pazar ya da tarih yeni değişti). Bu durumda arayüz, bir sonraki
    /// otomatik çalışmanın zamanında yenilenmeli: `Some(bekleme)`. Yazamıyorsa (salt okuma, ekran
    /// görüntüsü modu) hızlı mod yok.
    pub fn fast_auto_wait(&self) -> Option<std::time::Duration> {
        let every = self.auto_every();
        if !self.auto_can_run() || every >= std::time::Duration::from_secs(8) {
            return None;
        }
        let left = self.last_auto.map_or(std::time::Duration::ZERO, |t| every.saturating_sub(t.elapsed()));
        Some(left.max(std::time::Duration::from_millis(100)))
    }

    pub fn busy(&self) -> bool {
        self.rx.is_some() || self.train_rx.is_some() || self.fixtures_rx.is_some()
    }

    /// FM'nin antrenman takviminden fikstürü okur (yalnızca okuma, arka planda). Sonuç `take_fixtures` ile alınır.
    pub fn read_fixtures(&mut self, ctx: &egui::Context) {
        if self.busy() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx2 = ctx.clone();
        let choice = self.effective_choice();
        std::thread::spawn(move || {
            // seçili takımın takvimi okunsun (seçim agent'ta başka bir takımda kalmış olabilir)
            let r = select(choice)
                .and_then(|_| live_training::read_fixtures())
                .map(|(today, weeks)| (choice, today, weeks))
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(r);
            ctx2.request_repaint();
        });
        self.fixtures_rx = Some(rx);
        self.agent_choice = None; // `select` burada gönderildi; sonraki iş pid/seçimi yeniden doğrulasın
    }

    pub fn fixtures_busy(&self) -> bool {
        self.fixtures_rx.is_some()
    }

    /// Biten fikstür okuması: `Ok(haftalar)` ya da hata. Okuma sırasında takım değiştiyse sonuç atılır.
    pub fn take_fixtures(&mut self) -> Option<Result<(NaiveDate, Vec<crate::planner::CalendarWeek>), String>> {
        let r = self.fixtures_rx.as_ref()?.try_recv().ok()?;
        self.fixtures_rx = None;
        Some(match r {
            Ok((choice, _, _)) if choice != self.effective_choice() => {
                Err(t!("Ander team gekozen tijdens het lezen", "Team changed while reading", "Okuma sırasında takım değişti").into())
            }
            Ok((_, today, weeks)) => {
                self.game_today = Some(today);
                Ok((today, weeks))
            }
            Err(e) => Err(e),
        })
    }

    /// Antrenman planlama/yazma işi sürüyor mu (`train_status` o sırada ilerleme mesajıdır).
    pub fn training_busy(&self) -> bool {
        self.train_rx.is_some()
    }

    /// De tactieken en de attributen van de selectie ophalen (alleen lezen).
    pub fn load_tactics(&mut self, ctx: &egui::Context) {
        if self.tactics_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(agent::request(json!({"cmd": "tactics"})).map_err(|e| format!("{e:#}")));
            ctx2.request_repaint();
        });
        self.tactics_rx = Some(rx);
    }

    pub fn tactics_busy(&self) -> bool {
        self.tactics_rx.is_some()
    }

    /// Een andere manager of een ander team. Het vorige team gaat in de cache; van het nieuwe team wordt
    /// meteen de laatst gelezen kadro/takvim getoond (geen leeg scherm) en op de achtergrond ververst.
    pub fn choose(&mut self, ctx: &egui::Context, choice: (Option<u32>, Option<usize>)) {
        if self.choice != choice {
            let old = TeamCache {
                squad: std::mem::take(&mut self.squad),
                training: self.training.take(),
                fm_had: std::mem::take(&mut self.fm_had),
                reverted_days: std::mem::take(&mut self.reverted_days),
                keep: std::mem::take(&mut self.keep),
            };
            self.team_cache.insert(self.choice, old);
            if let Some(c) = self.team_cache.remove(&choice) {
                self.squad = c.squad;
                self.training = c.training;
                self.fm_had = c.fm_had;
                self.reverted_days = c.reverted_days;
                self.keep = c.keep;
            }
            // önbellekteki özet eski olabilir; yeni takımda ilk otomatik çalışma tam olsun
            self.keep.calendar_hash = None;
            self.last_full_auto = None;
            self.agent_choice = None;
            self.tactics_error.clear();
        }
        if self.choice.0 != choice.0 {
            // başka bir kulübün menajeri: kulübe ait taktik ve takımlar artık geçmez
            self.club_squads.clear();
            self.tactics = None;
        }
        self.choice = choice;
        self.training_stale = self.training.is_some();
        self.last_auto = Some(Instant::now());
        // yeni takımın takvimini otomatik işten (8 sn sonra, yazar) önce salt okuyarak yükle
        self.last_overview = None;
        self.last_poll = None;
        // loopt er nog een opdracht voor het vorige team, dan volgt de verversing daarna vanzelf
        if !self.busy() {
            self.refresh(ctx, "", None);
        }
    }

    /// Bir takımın (kulübün takım listesindeki yer; None = kendi takım) son okunan takvimi: seçili takım
    /// için güncel takvim, diğerleri için önbellekteki. Bilinmiyorsa None.
    pub fn training_for(&self, slot: Option<usize>) -> Option<&Outcome> {
        if slot == self.choice.1 {
            self.training.as_ref()
        } else {
            self.team_cache.get(&(self.choice.0, slot)).and_then(|c| c.training.as_ref())
        }
    }

    /// "Kadroyu yenile": şimdi yenile, bir iş sürüyorsa o biter bitmez (sıradaki bağlantı kontrolünde).
    pub fn request_refresh(&mut self, ctx: &egui::Context) {
        if self.busy() {
            self.last_poll = None;
        } else {
            self.refresh(ctx, t!("verversen", "refresh", "yenile"), None);
        }
    }

    pub fn club_name(&self) -> Option<String> {
        self.club.as_ref()?.get("name")?.as_str().map(str::to_string)
    }

    /// Sağlıklı oyuncuların ortalama kondisyonu (0–100 %).
    pub fn record_auto_revert(&mut self, day_label: &str, at: chrono::DateTime<chrono::Local>) {
        let hhmm = at.format("%H:%M").to_string();
        let text = t!(
            format!("{hhmm} · FM-assistent wijzigde {day_label}, teruggezet"),
            format!("{hhmm} · FM assistant changed {day_label}, reverted"),
            format!("{hhmm} · FM asistanı {day_label} gününü değiştirdi, geri alındı")
        );
        self.auto_events.insert(0, AutoEvent { at, text });
        self.auto_events.truncate(20);
    }

    /// FM bir günü bir oyun gününde `MAX_REVERTS_PER_DAY`'den fazla değiştirdi: otomatik koruma o günü bırakır.
    fn record_give_up(&mut self, day_label: &str, at: chrono::DateTime<chrono::Local>) {
        let hhmm = at.format("%H:%M").to_string();
        let text = t!(
            format!("FM blijft {day_label} wijzigen: dag blijft zoals FM hem heeft"),
            format!("FM keeps overriding {day_label}: left as FM has it"),
            format!("FM {day_label} gününü sürekli değiştiriyor: gün FM'deki gibi bırakıldı")
        );
        self.auto_events.insert(0, AutoEvent { at, text: format!("{hhmm} · {text}") });
        self.auto_events.truncate(20);
        self.log.insert(0, LogEntry { at, text, auto: true });
        self.log.truncate(40);
    }

    pub fn avg_condition(&self) -> Option<f32> {
        let mut sum = 0.0_f32;
        let mut cnt = 0_usize;
        for p in &self.squad {
            let injured = p.get("injuries").and_then(|v| v.as_array()).is_some_and(|a| !a.is_empty());
            if injured {
                continue;
            }
            if let Some(c) = p.get("condition").and_then(|v| v.as_u64()) {
                if c > 0 {
                    sum += (c as f32 / 100.0).clamp(0.0, 100.0);
                    cnt += 1;
                }
            }
        }
        (cnt > 0).then(|| sum / cnt as f32)
    }

    /// Kadro kondisyonu eşiğin altındaysa yük profilini otomatik `Light` (Daha fazla dinlenme) yapar;
    /// altyapıda Akademi Gelişim Modu açıksa oyuncu gelişimine öncelik verir.
    pub fn effective_planner(&self, settings: &PlannerSettings) -> PlannerSettings {
        let mut s = settings.clone();
        if self.is_youth_team_active() && self.youth_dev_mode {
            if s.auto_dev_above > 0.0 {
                s.auto_dev_above = s.auto_dev_above.min(72.0);
            }
            if s.camp_mode == crate::planner::CampMode::Auto {
                s.camp_mode = crate::planner::CampMode::PlayerDevelopment;
            }
        }
        s.squad_condition = self.avg_condition();
        s
    }

    /// Voert (optioneel) een opdracht uit en haalt daarna club + selectie op.
    pub fn refresh(&mut self, ctx: &egui::Context, label: &str, action: Option<Value>) {
        if self.rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx2 = ctx.clone();
        let label = label.to_string();
        let allow = self.allow_untested;
        let choice = self.effective_choice();
        std::thread::spawn(move || {
            let mut snap = Snapshot { choice: Some(choice), ..Default::default() };
            // eerst de keuze van de gebruiker doorgeven (oudere modules kennen dit niet: geen probleem)
            let _ = agent::request(json!({"cmd": "allow_untested", "on": allow}));
            // welke manager en welk team: vóór al het andere, zodat club en selectie erbij horen
            snap.teams = select(choice).ok();
            snap.selected = snap.teams.is_some();
            if let Some(req) = action {
                match agent::request(req) {
                    Ok(v) => snap.message = format!("{label}: {} {}", t!("klaar", "done"), short_result(&v)),
                    Err(e) => {
                        snap.message = format!("{label}: {e:#}");
                        snap.error = true;
                    }
                }
            }
            match agent::request(json!({"cmd": "club"})) {
                Ok(c) => snap.club = Some(c),
                Err(e) => {
                    if snap.message.is_empty() {
                        snap.message = format!("{e:#}");
                        snap.error = true;
                    }
                }
            }
            if snap.club.is_some() {
                if let Ok(Value::Array(a)) = agent::request(json!({"cmd": "training_squad"}))
                    .or_else(|_| agent::request(json!({"cmd": "squad"})))
                {
                    snap.squad = Some(a);
                }
                if let Ok(Value::Array(all)) = agent::request(json!({"cmd": "all_squads"})) {
                    snap.club_squads = Some(all);
                }
                // onbekende FM-versie: alleen ter info; de module controleert elke kalenderschrijfactie zelf
                if let Ok(p) = agent::request(json!({"cmd": "ping"})) {
                    let untested = p.get("known_build").and_then(|v| v.as_bool()) == Some(false);
                    snap.untested = Some(untested);
                    snap.pid = p.get("pid").and_then(|v| v.as_u64());
                }
            }
            let _ = tx.send(snap);
            ctx2.request_repaint();
        });
        self.rx = Some(rx);
    }

    pub fn start_fm(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let r = agent::start_fm();
            let _ = tx.send(Snapshot {
                message: match &r {
                    Ok(m) => m.clone(),
                    Err(e) => format!("{e:#}"),
                },
                error: r.is_err(),
                ..Default::default()
            });
            ctx2.request_repaint();
        });
        self.rx = Some(rx);
    }

    pub fn training(&mut self, ctx: &egui::Context, eff: &Effectiveness, settings: &PlannerSettings, write: bool, only_new: bool) {
        self.training_job(ctx, eff, settings, write, only_new, false);
    }

    fn training_job(&mut self, ctx: &egui::Context, eff: &Effectiveness, settings: &PlannerSettings, write: bool, only_new: bool, auto: bool) {
        if self.busy() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        // ayar ya da TE değiştiyse (plan değişir) geri alma sayacı ve bırakılan günler sıfırlanır. Kullanıcının
        // ayarları: kadro kondisyonu (`effective_planner`) her okumada oynar, onunla sıfırlanmasın.
        self.keep.set_plan_key(plan_key(eff, settings));
        let (eff, settings) = (eff.clone(), self.effective_planner(settings));
        let _ = only_new;
        let skip: HashSet<NaiveDate> = HashSet::new();
        let ctx2 = ctx.clone();
        let choice = self.effective_choice();
        // seçim agent'ta zaten buysa yeniden gönderme (her `select` staff listesini iki kez tarar)
        let need_select = self.agent_choice != Some(choice) || self.agent_pid.is_none();
        let known_pid = self.agent_pid;
        // otomatik koruma (yazan): FM'nin 301→300'ü yalnızca uygulamanın yazdığı yerde kabul, ısrarla
        // değiştirilen günlere dokunma; hızlı modda arada yalnızca takvim özeti karşılaştırılır.
        // Elle yazma ve salt okuma: eskisi gibi.
        // yenileme sürerken değişen ayar agent'a geç ulaşabilir: her yazma işi ayarı yeniden gönderir
        let allow = allow_request(write, self.allow_untested);
        let keep = if auto && write {
            let full_due = self.last_full_auto.is_none_or(|t| t.elapsed() >= FULL_AUTO_EVERY);
            live_training::AutoKeep {
                app_recovery: self.keep.app_recovery.clone(),
                leave: self.keep.leave(),
                unchanged_if: if full_due { None } else { self.keep.calendar_hash },
            }
        } else {
            live_training::AutoKeep::default()
        };
        std::thread::spawn(move || {
            // de keuze kan net veranderd zijn: nooit in de kalender van het vorige team schrijven
            // FM yeniden başladıysa (macOS: modül yeniden yüklenir, seçim sıfırlanır) pid değişir: yine seç
            let pid = agent::request(json!({"cmd": "ping"})).ok().and_then(|p| p.get("pid").and_then(|v| v.as_u64()));
            let need_select = need_select || pid.is_none() || pid != known_pid;
            let selected = !need_select || select(choice).is_ok();
            if let Some(req) = allow {
                let _ = agent::request(req);
            }
            let r = live_training::run(&eff, &settings, write, &skip, &keep).map_err(|e| format!("{e:#}"));
            let _ = tx.send(TrainResult { write, auto, choice, selected, pid, result: r });
            ctx2.request_repaint();
        });
        self.train_rx = Some(rx);
        if !auto {
            if write {
                self.train_note.clear();
                self.train_note_warn = false;
            }
            self.train_status = if write { t!("Training wordt in FM gezet…", "Writing training into FM…").into() } else { t!("Plan wordt gemaakt…", "Building plan…").into() };
            self.train_error = false;
        }
    }

    /// Elke frame: resultaten ophalen, automatisch verbinden en (optioneel) automatisch plannen.
    pub fn tick(&mut self, ctx: &egui::Context, eff: &Effectiveness, settings: &PlannerSettings, auto: bool) {
        // `auto` = ayar "Otomatik takip"; aşağıda iş sonucunun `auto`'su (otomatik iş mi) onu gölgeler
        let auto_keep_on = auto;
        if let Some(rx) = &self.rx {
            if let Ok(s) = rx.try_recv() {
                self.rx = None;
                let was = self.connected;
                self.connected = s.club.is_some();
                // ping select'ten sonra: pid bu seçimin yapıldığı süreç
                (self.agent_choice, self.agent_pid) =
                    if s.selected && self.connected && s.pid.is_some() { (s.choice, s.pid) } else { (None, None) };
                if s.club.is_some() {
                    self.club = s.club;
                }
                // takım değişmeden önce yola çıkmış bir okuma: kadrosu eski takımın, at ve hemen yeniden oku
                let stale = s.choice.filter(|c| *c != self.choice);
                if let Some(c) = stale {
                    // o takımın önbelleğine yaz (geri dönülünce güncel olsun), bu takım için yeniden oku
                    if let Some(sq) = s.squad {
                        self.team_cache.entry(c).or_default().squad = sq;
                    }
                    self.last_poll = None;
                } else if let Some(sq) = s.squad {
                    self.squad = sq;
                }
                if let Some(cs) = s.club_squads {
                    self.club_squads = cs;
                }
                if self.connected {
                    self.teams = s.teams;
                }
                if let Some(u) = s.untested {
                    self.untested_build = u;
                }
                if !s.message.is_empty() || was != self.connected {
                    self.status = if s.message.is_empty() { t!("Verbonden met FM27.", "Connected to FM27.").into() } else { s.message };
                    self.status_error = s.error;
                }
            }
        }
        if let Some(rx) = &self.tactics_rx {
            if let Ok(r) = rx.try_recv() {
                self.tactics_rx = None;
                match r.and_then(|v| serde_json::from_value::<crate::tactics::Data>(v).map_err(|e| e.to_string())) {
                    Ok(d) => {
                        self.tactics = Some(d);
                        self.tactics_error.clear();
                    }
                    Err(e) => self.tactics_error = e,
                }
            }
        }
        if let Some(rx) = &self.train_rx {
            if let Ok(TrainResult { write: wrote, auto, choice, selected, pid, result: r }) = rx.try_recv() {
                self.train_rx = None;
                self.last_check = Some(chrono::Local::now());
                (self.agent_choice, self.agent_pid) =
                    if selected && r.is_ok() && pid.is_some() { (Some(choice), pid) } else { (None, None) };
                match r {
                    // hızlı mod: takvim ve tarih son tam çalışmadakiyle aynı, yapılacak bir şey yok
                    Ok(o) if o.unchanged => {}
                    // takım iş sürerken değişti: eski takımın takvimi; yenisini hemen salt okuyarak yükle
                    Ok(o) if choice != self.choice => {
                        let cache = self.team_cache.entry(choice).or_default();
                        if wrote {
                            // o takımın yazılan 301'leri ve son yazılan kodları da kaybolmasın
                            cache.keep.note_written(&o, auto);
                        }
                        cache.training = Some(o);
                        self.last_overview = None;
                    }
                    Ok(o) => {
                        if auto && wrote {
                            self.clear_train_error();
                            self.last_full_auto = Some(Instant::now());
                            // yazıldıysa takvim değişti: sonraki çalışma da tam olsun
                            self.keep.calendar_hash = (o.written_days == 0).then_some(o.calendar_hash);
                        }
                        if let Some(today) = o.today {
                            self.keep.prune(today);
                        }
                        // oyun günü ilerledi: FM ekranı yenilendi ve pazar kurulumu geçti, eski not geçersiz
                        if o.today.is_some() && self.game_today.is_some() && self.game_today != o.today {
                            self.train_note.clear();
                            self.train_note_warn = false;
                        }
                        if wrote {
                            // per week: wat FM had en wat er is teruggezet
                            let now = chrono::Local::now();
                            for wd in self.keep.note_written(&o, auto) {
                                self.fm_had.insert(wd.date, wd.fm_had);
                                // yalnızca plan değiştiği için yazılan gün "FM değiştirdi" sayılmaz
                                if auto && wd.fm_changed != Some(false) {
                                    self.reverted_days.insert(wd.date);
                                    let day_label = format!(
                                        "{} {}",
                                        crate::i18n::weekday_short(wd.weekday),
                                        crate::i18n::date_short(wd.date)
                                    );
                                    self.record_auto_revert(&day_label, now);
                                    if wd.gave_up {
                                        self.record_give_up(&day_label, now);
                                    }
                                }
                            }
                            for w in o.weeks.iter().filter(|w| w.written > 0) {
                                let date = crate::i18n::date_short(w.start);
                                let n = w.written;
                                let (nl_d, en_d) = (crate::i18n::plural(n, "dag", "dagen"), crate::i18n::plural(n, "day", "days"));
                                let text = if auto {
                                    t!(
                                        format!("Week van {date}: {n} {nl_d} teruggezet naar je plan (FM had de week opnieuw ingepland)."),
                                        format!("Week of {date}: {n} {en_d} put back on plan (FM had re-planned the week)."),
                                        format!("{date} haftası: {n} gün plana döndürüldü (FM haftayı yeniden planlamıştı).")
                                    )
                                } else {
                                    t!(
                                        format!("Week van {date}: {n} {nl_d} in FM gezet."),
                                        format!("Week of {date}: {n} {en_d} written into FM."),
                                        format!("{date} haftası: {n} gün FM'ye yazıldı.")
                                    )
                                };
                                self.log.insert(0, LogEntry { at: chrono::Local::now(), text, auto });
                            }
                            self.log.truncate(40);
                            self.fixed_total += o.written_days;
                        }
                        if !auto {
                            self.train_status = if !wrote {
                                t!("Plan klaar. Groen = wordt aangepast.", "Plan ready. Green = will change.").into()
                            } else if o.written_days == 0 {
                                t!("Alles staat al volgens plan.", "Everything already follows the plan.").into()
                            } else {
                                let n = o.written_days;
                                let done: String = t!(
                                    format!("{n} {} in FM gezet.", crate::i18n::plural(n, "dag", "dagen")),
                                    format!("{n} {} written into FM.", crate::i18n::plural(n, "day", "days")),
                                    format!("{n} gün FM'ye yazıldı.")
                                );
                                let warn = sunday_rebuild_overwrites(
                                    o.today,
                                    o.weeks.iter().filter(|w| w.written > 0).map(|w| w.start),
                                    auto_keep_on,
                                );
                                let mut note = training_screen_hint().to_string();
                                if warn {
                                    note = format!("{} {note}", sunday_rebuild_warning());
                                }
                                self.train_note = note.clone();
                                self.train_note_warn = warn;
                                format!("{done} {note}")
                            };
                            self.train_error = false;
                        }
                        if o.today.is_some() {
                            if self.game_today.is_some() && self.game_today != o.today {
                                self.date_changed = true;
                            }
                            self.game_today = o.today;
                        }
                        self.training = Some(o);
                        self.training_stale = false;
                    }
                    Err(e) => {
                        self.train_status = e;
                        self.train_error = true;
                        self.train_error_write = wrote;
                    }
                }
            }
        }
        if !agent::LIVE_SUPPORTED {
            return;
        }
        // verbinding bijhouden: elke 20 s (of om de 5 s zoeken als niet verbonden)
        let due = self.last_poll.is_none_or(|t| t.elapsed().as_secs() >= if self.connected { 20 } else { 5 });
        if due && !self.busy() {
            self.last_poll = Some(Instant::now());
            if agent::module_ready() {
                self.refresh(ctx, "", None);
            }
        }
        // nieuwe effectiveness → komende weken opnieuw plannen
        // automatische modus: alle komende weken volgens plan houden. FM bouwt een week opnieuw op als
        // de wedstrijden erin veranderen (loting, verplaatsing); dat zetten we hier weer recht.
        // een testopname (FM27_SNAPSHOT) mag nooit iets in FM veranderen
        let snapshot = std::env::var_os("FM27_SNAPSHOT").is_some();
        // ungeteste build: alleen lezen totdat de gebruiker 'Aanpassen op niet-geteste FM-versie' inschakelt
        let read_only = self.untested_build && !self.allow_untested;
        // takvim henüz yüklenmediyse yalnızca oku (write = false): "Bu hafta" FM'nin haftasını göstersin,
        // bilgisayarın tarihine düşmesin. Otomatik takip kapalıyken ya da yazma kilitliyken de çalışır.
        // önbellekten gösterilen takvim de (takım değişti) bir kez tazelenir
        if self.connected
            && (self.training.is_none() || self.training_stale)
            && !self.busy()
            && self.last_overview.is_none_or(|t| t.elapsed().as_secs() >= 30)
        {
            self.last_overview = Some(Instant::now());
            self.training_job(ctx, eff, settings, false, false, true);
        }
        if !auto || !self.auto_can_run() {
            // otomatik iş çalışmayacak: "tarih değişti" bayrağı hızlı modu sonsuza dek açık tutmasın
            self.date_changed = false;
        }
        let every = self.auto_every();
        if auto && !snapshot && self.connected && !read_only && !self.busy() && self.last_auto.is_none_or(|t| t.elapsed() >= every) {
            self.last_auto = Some(Instant::now());
            self.date_changed = false;
            self.training_job(ctx, eff, settings, true, false, true);
        }
    }
}

/// Yazma işinin agent'a önce göndereceği ayar (kullanıcının seçtiği değer); okuma işinde yok.
fn allow_request(write: bool, allow: bool) -> Option<Value> {
    write.then(|| json!({"cmd": "allow_untested", "on": allow}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locked_build_cannot_write_until_the_user_allows_it() {
        let mut live = LiveState { connected: true, untested_build: true, ..Default::default() };
        assert!(!live.can_write());
        live.set_allow_untested(true);
        assert!(live.can_write());
        live.set_allow_untested(false);
        assert!(!live.can_write());
        live.untested_build = false;
        assert!(live.can_write());
        live.connected = false;
        assert!(!live.can_write());
    }

    #[test]
    fn stale_write_error_is_cleared_when_writing_gets_allowed() {
        let mut live = LiveState { train_status: "alleen lezen".into(), train_error: true, ..Default::default() };
        live.set_allow_untested(false);
        assert!(live.train_error);
        live.set_allow_untested(true);
        // metin de gitmeli: yoksa başarı bildirimi olarak gösterilir
        assert!(!live.train_error && live.train_status.is_empty());
        // zaten açıkken her karede çağrılır: sonraki hata kalır
        live.train_status = "x".into();
        live.train_error = true;
        live.set_allow_untested(true);
        assert!(live.train_error);
    }

    #[test]
    fn successful_auto_write_clears_a_stale_write_error() {
        for (auto, write, cleared) in [(true, true, true), (true, false, false)] {
            let (tx, rx) = mpsc::channel();
            let mut live = LiveState { train_status: "alleen lezen".into(), train_error: true, ..Default::default() };
            live.train_rx = Some(rx);
            // tick'in geri kalanı agent'a iş göndermesin
            live.last_poll = Some(Instant::now());
            live.last_overview = Some(Instant::now());
            tx.send(TrainResult { write, auto, choice: live.choice, selected: true, pid: Some(1), result: Ok(Outcome::default()) }).unwrap();
            live.tick(&egui::Context::default(), &Effectiveness::default(), &PlannerSettings::default(), false);
            assert_eq!(!live.train_error, cleared);
            assert_eq!(live.train_status.is_empty(), cleared);
        }
    }

    #[test]
    fn only_write_failures_count_as_a_write_error() {
        for write in [true, false] {
            let (tx, rx) = mpsc::channel();
            let mut live = LiveState { train_rx: Some(rx), ..Default::default() };
            live.last_poll = Some(Instant::now());
            live.last_overview = Some(Instant::now());
            tx.send(TrainResult { write, auto: true, choice: live.choice, selected: true, pid: Some(1), result: Err("x".into()) }).unwrap();
            live.tick(&egui::Context::default(), &Effectiveness::default(), &PlannerSettings::default(), false);
            assert!(live.train_error);
            assert_eq!(live.write_error(), write.then_some("x"));
        }
    }

    #[test]
    fn every_write_job_resends_the_users_untested_setting() {
        assert_eq!(allow_request(true, false), Some(json!({"cmd": "allow_untested", "on": false})));
        assert_eq!(allow_request(true, true), Some(json!({"cmd": "allow_untested", "on": true})));
        assert_eq!(allow_request(false, true), None);
    }

    #[test]
    fn sunday_rebuild_warning_only_for_rebuilt_weeks_without_auto_keep() {
        let d = |m, day| NaiveDate::from_ymd_opt(2027, m, day).unwrap();
        let sun = Some(d(8, 15)); // pazar
        // yarın başlayan hafta ve sonraki yeniden kurulur
        assert!(sunday_rebuild_overwrites(sun, [d(8, 16)], false));
        assert!(sunday_rebuild_overwrites(sun, [d(8, 23)], false));
        assert!(sunday_rebuild_overwrites(sun, [d(9, 6), d(8, 23)], false));
        // otomatik takip açıkken FM'nin kurulumu geri alınır: uyarı yok
        assert!(!sunday_rebuild_overwrites(sun, [d(8, 16)], true));
        // yalnızca daha uzak haftalar ya da biten hafta yazıldı
        assert!(!sunday_rebuild_overwrites(sun, [d(8, 30), d(9, 6)], false));
        assert!(!sunday_rebuild_overwrites(sun, [d(8, 9)], false));
        assert!(!sunday_rebuild_overwrites(sun, std::iter::empty(), false));
        // pazar değil ya da tarih bilinmiyor
        assert!(!sunday_rebuild_overwrites(Some(d(8, 14)), [d(8, 16)], false));
        assert!(!sunday_rebuild_overwrites(None, [d(8, 16)], false));
    }

    #[test]
    fn training_for_never_lends_the_selected_teams_calendar_to_another_team() {
        let mut live = LiveState::default();
        live.training = Some(Outcome::default()); // A takım seçili, takvimi var
        assert!(live.training_for(None).is_some());
        assert!(live.training_for(Some(1)).is_none(), "U19'un takvimi yokken A takımınki kullanılmamalı");
        live.team_cache.entry((None, Some(1))).or_default().training = Some(Outcome::default());
        assert!(live.training_for(Some(1)).is_some(), "önbellekteki U19 takvimi kullanılır");
    }

    fn d(n: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 8, n).unwrap()
    }

    /// 24 Ağu haftası, yalnızca Salı (25 Ağu) değişiyor: FM'de `cur`, plan `plan`.
    fn wrote_tuesday(today: NaiveDate, cur: [u16; 3], plan: [u16; 3]) -> Outcome {
        let mut current = vec![[300u16; 3]; 7];
        let mut planned = current.clone();
        current[1] = cur;
        planned[1] = plan;
        Outcome {
            today: Some(today),
            weeks: vec![live_training::WeekPreview {
                start: d(24),
                name: String::new(),
                kind: crate::planner::WeekKind::Season,
                rest: false,
                matches: 0,
                focus: String::new(),
                current,
                planned,
                editable: [true; 7],
                written: 1,
            }],
            written_days: 1,
            ..Default::default()
        }
    }

    #[test]
    fn plan_changes_are_not_counted_as_fm_reverts() {
        // oyun duraklatılmış, kullanıcı ayarı oynatıyor: her tam çalışma Salı'yı yeni plana yazar, FM dokunmaz
        let mut k = KeepState::default();
        let plans = [[0u16, 1, 2], [3, 4, 5], [6, 7, 100], [0, 1, 2], [3, 4, 5], [6, 7, 100]];
        let mut fm = [300u16, 300, 300];
        for p in plans {
            let r = k.note_written(&wrote_tuesday(d(23), fm, p), true);
            assert_eq!(r.len(), 1);
            assert_ne!(r[0].fm_changed, Some(true), "FM'de uygulamanın son yazdığı duruyor");
            assert!(!r[0].gave_up);
            fm = p; // FM'de artık uygulamanın yazdığı var
        }
        assert!(k.given_up.is_empty() && k.revert_counts.is_empty());
    }

    #[test]
    fn real_fm_reverts_give_up_and_reset() {
        let mut k = KeepState::default();
        let plan = [0u16, 1, 2];
        k.note_written(&wrote_tuesday(d(23), [300, 300, 300], plan), true); // ilk yazma: bilinmiyor
        // FM her seferinde kendi hâline döndürüyor
        for i in 1..=4 {
            let r = k.note_written(&wrote_tuesday(d(23), [100, 101, 300], plan), true);
            assert_eq!(r[0].fm_changed, Some(true));
            assert_eq!(r[0].gave_up, i == 4, "4. gerçek geri almada bırakılır");
        }
        assert!(k.leave().contains(&d(25)));
        // ayar/TE değişince sıfırlanır
        k.set_plan_key(1);
        assert!(k.leave().is_empty() && k.revert_counts.is_empty());
        // yeniden bırakılmış olsun; elle yazma o günü bırakılanlardan çıkarır
        k.given_up.insert(d(25), d(23));
        k.note_written(&wrote_tuesday(d(23), [100, 101, 300], plan), false);
        assert!(k.leave().is_empty());
        // oyun günü değişince bırakılan gün yeniden korunur
        k.given_up.insert(d(25), d(23));
        k.prune(d(24));
        assert!(k.leave().is_empty());
    }

    /// "Yok" slotlarına yazma açıkken FM pazar kurulumunda 600'ü geri koyar: uygulamanın yazdığına göre
    /// gerçek geri alma sayılır (fren çalışır); ayarı değiştirmek `plan_key`'i değiştirir, sayaç sıfırlanır.
    #[test]
    fn locked_600_coming_back_counts_as_revert_and_setting_resets_counters() {
        let mut k = KeepState::default();
        let plan = [2u16, 301, 300];
        k.note_written(&wrote_tuesday(d(23), [600, 600, 600], plan), true);
        for i in 1..=4 {
            let r = k.note_written(&wrote_tuesday(d(23), [600, 600, 600], plan), true);
            assert_eq!(r[0].fm_changed, Some(true), "600 geri geldi = FM değiştirdi");
            assert_eq!(r[0].gave_up, i == 4);
        }
        assert!(k.leave().contains(&d(25)));
        let eff = Effectiveness::default();
        let off = PlannerSettings::default();
        let on = PlannerSettings { write_locked_slots: true, ..Default::default() };
        assert_ne!(plan_key(&eff, &off), plan_key(&eff, &on));
        k.set_plan_key(plan_key(&eff, &off));
        k.given_up.insert(d(25), d(23));
        k.set_plan_key(plan_key(&eff, &on));
        assert!(k.leave().is_empty() && k.revert_counts.is_empty());
    }

    #[test]
    fn write_for_a_team_switched_away_keeps_its_recovery_slots() {
        let mut k = KeepState::default();
        k.note_written(&wrote_tuesday(d(23), [300, 300, 300], [301, 300, 300]), true);
        assert!(k.app_recovery.contains(&(d(25), 0)));
    }

    #[test]
    fn give_up_is_logged_and_translated() {
        let mut live = LiveState::default();
        let at = chrono::Local::now();
        crate::i18n::set(crate::i18n::Lang::Fr);
        live.record_give_up("mer. 26 août", at);
        crate::i18n::set(crate::i18n::Lang::En);
        assert!(live.auto_events[0].text.contains("L'adjoint FM modifie sans cesse mer. 26 août"), "{}", live.auto_events[0].text);
        assert!(live.log[0].auto);
        live.record_give_up("Wed 26 Aug", at);
        assert!(live.log[0].text.starts_with("FM keeps overriding Wed 26 Aug"));
    }

    #[test]
    fn fast_mode_needs_a_writable_connection() {
        let mut live = LiveState::default();
        live.connected = true;
        live.date_changed = true;
        assert!(live.fast_auto_wait().is_some());
        live.untested_build = true; // salt okuma: otomatik iş çalışmaz, hızlı yenileme de yok
        assert!(live.fast_auto_wait().is_none());
    }

    #[test]
    fn auto_interval_is_fast_on_sunday_and_after_a_date_change() {
        use std::time::Duration as D;
        let sun = NaiveDate::from_ymd_opt(2026, 8, 23).unwrap();
        let mon = NaiveDate::from_ymd_opt(2026, 8, 24).unwrap();
        assert_eq!(auto_interval(Some(sun), false, true), D::from_secs(1));
        assert_eq!(auto_interval(Some(sun), false, false), D::from_secs(8), "yarınki hafta kapalı/dinlenme: hızlı değil");
        assert_eq!(auto_interval(Some(mon), false, true), D::from_secs(8));
        assert_eq!(auto_interval(None, false, true), D::from_secs(8));
        assert_eq!(auto_interval(Some(mon), true, false), D::ZERO);
        assert_eq!(auto_interval(None, true, false), D::ZERO);
    }

    #[test]
    fn auto_events_record_formats_and_caps_at_20() {
        let mut live = LiveState::default();
        let now = chrono::Local::now();
        for i in 0..25 {
            live.record_auto_revert(&format!("Day {i}"), now);
        }
        assert_eq!(live.auto_events.len(), 20);
        assert!(live.auto_events[0].text.contains("Day 24"));
        assert!(live.auto_events[0].text.contains("·"));
    }
}
