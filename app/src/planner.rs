//! Weekplanner en jaarplanner.
//!
//! Het ritme komt uit de presets van Sports Interactive zelf (`training_schedule_templates` in
//! de game-data van FM27): wedstrijddag = Rest/Match/Rest, de dag erna Recovery/Rest/Rest, de
//! dag ervoor drie Match Preparation-sessies, één Light Conditioning in een week met één
//! wedstrijd, (Heavy) Conditioning in de voorbereiding. Waar SI vaste tactische sessies zet,
//! kiest deze planner de sessies van de zwakste Tactical Areas, met de limieten uit de
//! game-data: elke Tactical Understanding-sessie max 8× per week (categorie max 16), elke
//! Match Preparation-sessie max 1× per week, Team Bonding max 2× per week.

use chrono::{Datelike, Duration, NaiveDate, Weekday};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::model::{Effectiveness, Factor, Phase};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WeekKind {
    PreSeasonEarly,
    PreSeasonMid,
    PreSeasonLate,
    Season,
    InternationalBreak,
    WinterBreak,
    OffSeason,
}

impl WeekKind {
    pub const ALL: [WeekKind; 7] = [
        WeekKind::PreSeasonEarly,
        WeekKind::PreSeasonMid,
        WeekKind::PreSeasonLate,
        WeekKind::Season,
        WeekKind::InternationalBreak,
        WeekKind::WinterBreak,
        WeekKind::OffSeason,
    ];

    pub fn label(self) -> &'static str {
        match self {
            WeekKind::PreSeasonEarly => crate::t!("Voorbereiding (begin)", "Pre-season (early)"),
            WeekKind::PreSeasonMid => crate::t!("Voorbereiding (midden)", "Pre-season (mid)"),
            WeekKind::PreSeasonLate => crate::t!("Voorbereiding (eind)", "Pre-season (late)"),
            WeekKind::Season => crate::t!("Seizoen", "Season"),
            WeekKind::InternationalBreak => crate::t!("Interlandperiode", "International break"),
            WeekKind::WinterBreak => crate::t!("Winterstop", "Winter break"),
            WeekKind::OffSeason => crate::t!("Vakantie", "Off-season"),
        }
    }

    pub fn is_preseason(self) -> bool {
        matches!(self, WeekKind::PreSeasonEarly | WeekKind::PreSeasonMid | WeekKind::PreSeasonLate)
    }
}

/// Eén week van de kalender: maandag t/m zondag, met de wedstrijddagen.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CalendarWeek {
    pub start: NaiveDate,
    pub kind: WeekKind,
    pub matches: [bool; 7],
    #[serde(default)]
    pub note: String,
}

impl CalendarWeek {
    pub fn match_count(&self) -> usize {
        self.matches.iter().filter(|m| **m).count()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DayRole {
    Match,
    PostMatch,
    PreMatch,
    PostAndPreMatch,
    Training,
    Recovery,
    Holiday,
}

impl DayRole {
    pub fn label(self) -> &'static str {
        match self {
            DayRole::Match => crate::t!("Wedstrijd", "Match day"),
            DayRole::PostMatch => crate::t!("Dag na wedstrijd", "Day after match"),
            DayRole::PreMatch => crate::t!("Dag voor wedstrijd", "Day before match"),
            DayRole::PostAndPreMatch => crate::t!("Tussen 2 wedstrijden", "Between matches"),
            DayRole::Training => crate::t!("Trainingsdag", "Training day"),
            DayRole::Recovery => crate::t!("Herstel", "Recovery"),
            DayRole::Holiday => crate::t!("Vrij", "Day off"),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct DayPlan {
    pub date: NaiveDate,
    pub role: DayRole,
    /// session1, session2, extra — exact de FM27-sessienamen.
    pub slots: [String; 3],
}

#[derive(Clone, Debug, Serialize)]
pub struct WeekPlan {
    pub start: NaiveDate,
    pub kind: WeekKind,
    pub matches: usize,
    pub days: Vec<DayPlan>,
    /// Schedule Focus zoals FM27 hem noemt.
    pub focus: &'static str,
    /// Hoe vaak elke Tactical Area deze week getraind wordt.
    pub targets: Vec<(Factor, u32)>,
    pub notes: Vec<String>,
    /// Geschatte stand aan het eind van de week (alleen in het jaarplan).
    pub projected: Vec<(Factor, f32)>,
    /// Voorgestelde naam om het schema in FM op te slaan.
    pub schedule_name: String,
    /// Bu haftada gerçekten uygulanan yük (kadro yorgunsa / sıkışık haftada ayardan farklı `Light` olabilir).
    pub load: Load,
}

/// Hoeveel rust het plan geeft. `Balanced` is het plan zoals het altijd was.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Load {
    /// Meer rust: elke trainingsdag en de dag voor een wedstrijd eindigt met Rest.
    Light,
    #[default]
    Balanced,
    /// Minder rust: de dag na een wedstrijd krijgt na Recovery ook een tactische sessie.
    Intense,
}

/// Taktik oyun tarzı: taktik aşamasında dengeli öncelik (1.25×/0.90×), gelişim modunda tarza özel seans havuzu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TacticMode {
    #[default]
    Auto,
    Gegenpress,
    Possession,
    WingAttack,
    LowBlockCounter,
}

impl TacticMode {
    pub const ALL: [TacticMode; 5] = [
        TacticMode::Auto,
        TacticMode::Gegenpress,
        TacticMode::Possession,
        TacticMode::WingAttack,
        TacticMode::LowBlockCounter,
    ];

    pub fn label(self) -> &'static str {
        match self {
            TacticMode::Auto => crate::t!("Automatisch (standaard)", "Auto (balanced)", "Otomatik (dengeli)"),
            TacticMode::Gegenpress => crate::t!("Gegenpress (hoge druk)", "Gegenpress (high press)", "Gegenpress (yüksek pres)"),
            TacticMode::Possession => crate::t!("Balbezit / Tiki-Taka", "Possession / Tiki-Taka", "Tiki-Taka (topa sahip olma)"),
            TacticMode::WingAttack => crate::t!("Vleugelspel & snelle aanval", "Wing & fast attack", "Kanat & hızlı hücum"),
            TacticMode::LowBlockCounter => crate::t!("Verdedigend & counter", "Low block & counter", "Savunma & kontra atak"),
        }
    }

    /// Yumuşak ağırlık (1.25× / 1.10× / 0.90×): ana stile öncelik verir ama diğer alanları %85 eşiğinin altında bırakmaz.
    pub fn weight(self, f: Factor) -> f32 {
        match self {
            TacticMode::Auto => 1.0,
            TacticMode::Gegenpress => match f {
                Factor::PressingIntensity | Factor::LineOfEngagement | Factor::PressingTrap => 1.25,
                Factor::OutOfPossessionShape | Factor::ChanceCreation => 1.10,
                _ => 0.90,
            },
            TacticMode::Possession => match f {
                Factor::PassingStyle | Factor::BuildUp | Factor::InPossessionShape => 1.25,
                Factor::ChanceCreation => 1.10,
                _ => 0.90,
            },
            TacticMode::WingAttack => match f {
                Factor::ChanceCreation | Factor::InPossessionShape | Factor::BuildUp => 1.25,
                Factor::PassingStyle | Factor::PressingIntensity => 1.10,
                _ => 0.90,
            },
            TacticMode::LowBlockCounter => match f {
                Factor::OutOfPossessionShape | Factor::PressingTrap | Factor::LineOfEngagement => 1.25,
                Factor::ChanceCreation | Factor::BuildUp => 1.10,
                _ => 0.90,
            },
        }
    }

    /// Gelişim modunda (otomatik %85+ veya elle) çalışılacak oyun tarzına özel seans havuzu.
    pub fn development_pool(self) -> &'static [&'static str] {
        match self {
            TacticMode::Auto => &DEVELOPMENT,
            TacticMode::Gegenpress => &[
                "Transition - Press",
                "Defending - Engaged",
                "Attacking - Direct",
                "Defensive Ball Work",
                "Technical - Ground Defence",
                "Transition - Progress",
                "Individual Development",
            ],
            TacticMode::Possession => &[
                "Possession Ball Work",
                "Technical - Ball Retention",
                "Attacking - Patient",
                "Technical - Chance Creation",
                "Attacking Ball Work",
                "Theory - Attacking Shadow Play",
                "Individual Development",
            ],
            TacticMode::WingAttack => &[
                "Attacking - Wings",
                "Attacking - Direct",
                "Technical - Chance Creation",
                "Technical - Chance Conversion",
                "Attacking Ball Work",
                "Set Pieces - Delivery",
                "Individual Development",
            ],
            TacticMode::LowBlockCounter => &[
                "Defending - Disengaged",
                "Transition - Restrict",
                "Transition - Progress",
                "Technical - Ground Defence",
                "Technical - Aerial Defence",
                "Defensive Ball Work",
                "Individual Development",
            ],
        }
    }
}

/// Özel haftalık kamp modu (Kondisyon ve Derbi/Final kampları unutulma riskine karşı yalnızca ilk haftaya uygulanır).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CampMode {
    #[default]
    Auto,
    PreSeasonFitness,
    PlayerDevelopment,
    BigMatchPrep,
}

impl CampMode {
    pub const ALL: [CampMode; 4] = [
        CampMode::Auto,
        CampMode::PreSeasonFitness,
        CampMode::PlayerDevelopment,
        CampMode::BigMatchPrep,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CampMode::Auto => crate::t!("Standaard (automatisch)", "Standard (auto)", "Standart (otomatik)"),
            CampMode::PreSeasonFitness => crate::t!("Conditiekamp (1 week)", "Fitness camp (1 week)", "Kondisyon kampı (1 hafta)"),
            CampMode::PlayerDevelopment => crate::t!("Spelersontwikkeling", "Player development", "Oyuncu gelişim kampı"),
            CampMode::BigMatchPrep => crate::t!("Topwedstrijd / Finale (1 week)", "Derby / Final prep (1 week)", "Derbi & Final kampı (1 hafta)"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            CampMode::Auto => crate::t!(
                "Normaal schema op basis van seizoen, wedstrijden en zwakste gebieden.",
                "Normal schedule based on season phase, fixtures and weakest areas.",
                "Sezon dönemine, fikstüre ve en zayıf alanlara göre normal otomatik plan."
            ),
            CampMode::PreSeasonFitness => crate::t!(
                "Extra conditie op trainingsdagen (alleen huidige week; wordt automatisch overgeslagen bij lage conditie of 2+ wedstrijden).",
                "Adds extra conditioning on training days (current week only; automatically skipped on low squad condition or 2+ matches).",
                "Antrenman günlerine ekstra kondisyon ekler (yalnızca mevcut hafta; düşük kadro kondisyonunda veya 2+ maçta güvenlik için atlanır)."
            ),
            CampMode::PlayerDevelopment => crate::t!(
                "Richt extra en tactische plekken op spelersontwikkeling volgens je tactiekstijl.",
                "Focuses extra slots on player development matching your chosen tactic style.",
                "Ekstra yuvaları seçili taktik tarzına uygun oyuncu gelişimi seanslarına ayırır."
            ),
            CampMode::BigMatchPrep => crate::t!(
                "Voegt deze week standaardsituaties en Team Bonding toe voor een belangrijke wedstrijd (alleen huidige week).",
                "Forces set pieces and Team Bonding this week for a key derby or final (current week only).",
                "Kritik derbi/final için bu haftaya duran top ve Takım Kaynaşması ekler (yalnızca mevcut hafta)."
            ),
        }
    }
}

/// Sezon öncesi ve kondisyon kampı yoğunluk tarzı (kullanıcıya sorulur).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreSeasonIntensity {
    #[default]
    Heavy,
    Balanced,
    TacticalFocus,
}

impl PreSeasonIntensity {
    pub const ALL: [PreSeasonIntensity; 3] = [
        Self::Heavy,
        Self::Balanced,
        Self::TacticalFocus,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Heavy => crate::t!("Zware conditie", "Heavy conditioning", "Ağır kondisyon"),
            Self::Balanced => crate::t!("Gebalanceerd", "Balanced", "Dengeli"),
            Self::TacticalFocus => crate::t!("Tactiekgericht", "Tactical focus", "Taktik ağırlıklı"),
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Heavy => crate::t!("Zwaar", "Heavy", "Ağır"),
            Self::Balanced => crate::t!("Gebalanceerd", "Balanced", "Dengeli"),
            Self::TacticalFocus => crate::t!("Tactiek", "Tactical", "Taktik"),
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Heavy => crate::t!(
                "Maximale conditie-opbouw met Heavy Conditioning op trainingsdagen — om conditieproblemen in het seizoen te voorkomen.",
                "Maximum physical build-up with Heavy Conditioning on training days — helps prevent mid-season fatigue issues.",
                "Antrenman günlerinde Ağır Kondisyon ile maksimum fiziksel yükleme — sezon içinde kondisyon sorunu yaşamamak için."
            ),
            Self::Balanced => crate::t!(
                "Evenwicht tussen conditie en tactisch begrip met afwisselend zware en normale conditiesessies.",
                "Balanced mix of conditioning and tactical familiarity, alternating heavy and standard conditioning.",
                "Kondisyon ve taktik uyumu arasında denge; ağır ve normal kondisyon seanslarını dönüşümlü uygular."
            ),
            Self::TacticalFocus => crate::t!(
                "Lichte conditie-opbouw zodat de meeste plekken naar tactisch begrip en samenspel gaan.",
                "Lighter conditioning so most slots go to tactical familiarity and team cohesion.",
                "Hafif kondisyonla sakatlık riskini düşük tutar; seansların çoğunu taktik anlayış ve takım uyumuna ayırır."
            ),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlannerSettings {
    /// Onder deze Buy-In-score komt er Team Bonding na wedstrijden.
    pub bonding_below: f32,
    /// Elke n-de seizoensweek Corners/Free Kicks/Penalties op de dag voor de wedstrijd.
    pub set_pieces_every: u32,
    /// Geschatte winst per tactische sessie (punten op de 0–100-schaal, bij 0 begonnen).
    pub gain_per_session: f32,
    /// Geschat verval per week voor een gebied dat niet getraind is.
    pub decay_per_week: f32,
    /// Plan per blok van zoveel weken met dezelfde doelen, zodat weekschema's terugkomen.
    #[serde(default = "default_block")]
    pub replan_every_weeks: u32,
    /// Hoeveel rust het plan geeft.
    #[serde(default)]
    pub load: Load,
    /// Geen sessies voor Tactical Understanding: die plekken gaan naar spelersontwikkeling. Voor
    /// wie het tactisch begrip al op 100 % laat houden ("Op 100 % houden" op de Selectie-pagina).
    #[serde(default)]
    pub no_tactical: bool,
    /// Kadro ortalama kondisyonu bu eşiğin altındaysa otomatik olarak `Load::Light` (Daha fazla dinlenme) uygula (0 = kapalı).
    #[serde(default = "default_low_cond")]
    pub auto_light_below: f32,
    /// 8 taktik alanın tamamı bu eşiğin üstündeyse otomatik Gelişim moduna (`no_tactical`) geç (0 = kapalı).
    #[serde(default = "default_auto_dev")]
    pub auto_dev_above: f32,
    /// Haftada 2 veya daha fazla maç varsa sadece o hafta otomatik `Load::Light` uygula.
    #[serde(default = "default_true")]
    pub auto_light_congested: bool,
    /// Oyun tarzına göre dengeli ağırlık + özel gelişim havuzu.
    #[serde(default)]
    pub tactic_mode: TacticMode,
    /// Özel kamp modu (Kondisyon / Derbi sadece ilk haftaya uygulanır).
    #[serde(default)]
    pub camp_mode: CampMode,
    /// Sezon öncesi ve kondisyon kampı yoğunluk tarzı (Ağır / Dengeli / Taktik ağırlıklı).
    #[serde(default)]
    pub preseason_intensity: PreSeasonIntensity,
    /// Maçsız haftalarda (veya Pazar dinlenme gününde) 1 Takım Kaynaşması seansını Pazar gününe taşır.
    #[serde(default)]
    pub sunday_team_bonding: bool,
    /// İsteğe bağlı (varsayılan kapalı): yarı profesyonel kulüplerde FM'nin kilitli "Yok" (600) slotlarına
    /// da antrenman yaz (1.5.3 öncesi davranış). FM'de elle yapılamaz, no-cheat kuralının dışına çıkar;
    /// o seansların oyuncuları gerçekten çalıştırıp çalıştırmadığı ölçülmedi. Takım başına (planlayıcı
    /// ayarları gibi) ve `plan_key`'e dahil.
    #[serde(default)]
    pub write_locked_slots: bool,
    /// Live kadro kondisyonu (yalnızca canlı modda doldurulur; kaydedilmez).
    #[serde(skip)]
    pub squad_condition: Option<f32>,
}

fn default_block() -> u32 {
    4
}

fn default_low_cond() -> f32 {
    78.0
}

fn default_auto_dev() -> f32 {
    85.0
}

fn default_true() -> bool {
    true
}

impl Default for PlannerSettings {
    fn default() -> Self {
        PlannerSettings {
            bonding_below: 60.0,
            set_pieces_every: 0,
            gain_per_session: 2.2,
            decay_per_week: 0.8,
            replan_every_weeks: 4,
            load: Load::Balanced,
            no_tactical: false,
            auto_light_below: 78.0,
            auto_dev_above: 85.0,
            auto_light_congested: true,
            tactic_mode: TacticMode::Auto,
            camp_mode: CampMode::Auto,
            preseason_intensity: PreSeasonIntensity::Heavy,
            sunday_team_bonding: false,
            write_locked_slots: false,
            squad_condition: None,
        }
    }
}

impl PlannerSettings {
    /// Kondisyon eşiği: sezon öncesi / kondisyon kampı haftalarında seçilen yoğunluğa göre düşürülür.
    pub fn condition_floor(&self, preseason_context: bool) -> f32 {
        if !preseason_context {
            return self.auto_light_below;
        }
        match self.preseason_intensity {
            PreSeasonIntensity::Heavy => self.auto_light_below.min(66.0),
            PreSeasonIntensity::Balanced => self.auto_light_below.min(72.0),
            PreSeasonIntensity::TacticalFocus => self.auto_light_below,
        }
    }
}

// ------------------------------------------------------------------- kalender

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CalendarOptions {
    /// Eerste dag van het plan (wordt naar maandag afgerond).
    pub start: NaiveDate,
    pub weeks: u32,
    /// Dag waarop de competitiewedstrijd valt.
    pub league_day: Weekday,
    /// Europees voetbal op donderdag (Europa/Conference) of dinsdag/woensdag (Champions League).
    pub europe: Option<Weekday>,
    pub cup: bool,
}

impl Default for CalendarOptions {
    fn default() -> Self {
        let today = chrono::Local::now().date_naive();
        CalendarOptions { start: today, weeks: 52, league_day: Weekday::Sun, europe: Some(Weekday::Thu), cup: true }
    }
}

pub fn monday_of(d: NaiveDate) -> NaiveDate {
    d - Duration::days(d.weekday().num_days_from_monday() as i64)
}

/// Standaard seizoenskalender in Eredivisie-ritme: voorbereiding in juli, competitie van
/// augustus tot half mei, interlandperiodes in sep/okt/nov/mrt, winterstop eind december,
/// vakantie eind mei–juni. Alle weken zijn in de app per dag aan te passen.
pub fn default_calendar(opts: &CalendarOptions) -> Vec<CalendarWeek> {
    let mut out = Vec::new();
    let first = monday_of(opts.start);
    let mut euro_count = 0;
    let mut cup_count = 0;
    for w in 0..opts.weeks {
        let start = first + Duration::weeks(w as i64);
        let mid = start + Duration::days(3);
        let (m, d) = (mid.month(), mid.day());
        let kind = match (m, d) {
            (6, _) => WeekKind::OffSeason,
            (5, 20..) => WeekKind::OffSeason,
            (7, 1..=10) => WeekKind::PreSeasonEarly,
            (7, 11..=21) => WeekKind::PreSeasonMid,
            (7, _) => WeekKind::PreSeasonLate,
            (9, 1..=10) | (10, 8..=15) | (11, 10..=17) | (3, 22..=29) => WeekKind::InternationalBreak,
            (12, 22..) | (1, 1..=8) => WeekKind::WinterBreak,
            _ => WeekKind::Season,
        };
        let mut matches = [false; 7];
        let idx = |wd: Weekday| wd.num_days_from_monday() as usize;
        let mut note = String::new();
        match kind {
            WeekKind::PreSeasonMid | WeekKind::PreSeasonLate => matches[idx(Weekday::Sat)] = true,
            WeekKind::PreSeasonEarly if d > 4 => matches[idx(Weekday::Sat)] = true,
            WeekKind::Season => {
                matches[idx(opts.league_day)] = true;
                // Europees: competitiefase sep–jan (8 speelrondes), knock-out feb–mrt
                if let Some(eday) = opts.europe {
                    let euro_week = matches!((m, d), (9, 15..) | (10, _) | (11, _) | (12, 1..=14) | (1, 18..) | (2, _) | (3, 1..=20))
                        && w % 2 == 0;
                    if euro_week && euro_count < 14 {
                        matches[idx(eday)] = true;
                        euro_count += 1;
                        note = crate::t!("Europees", "Europe").into();
                    }
                }
                // Beker: midweek in okt, dec, jan, feb, apr
                if opts.cup && !matches.iter().filter(|x| **x).count().gt(&1) {
                    let cup_week = matches!((m, d), (10, 26..) | (12, 15..=21) | (1, 12..=18) | (2, 8..=14) | (4, 18..=24));
                    if cup_week && cup_count < 5 {
                        matches[idx(Weekday::Wed)] = true;
                        cup_count += 1;
                        note = crate::t!("Beker", "Cup").into();
                    }
                }
            }
            _ => {}
        }
        out.push(CalendarWeek { start, kind, matches, note });
    }
    out
}

// ------------------------------------------------------------------- planner

const MATCH_PREP_IP: [&str; 3] = ["Press Avoidance", "Ball Progression", "Final Third"];
const MATCH_PREP_OOP: [&str; 3] = ["Defensive Block", "Defensive Positioning", "Defensive Engagement"];
const SET_PIECES: [&str; 3] = ["Corners", "Free Kicks", "Penalties"];
/// Spelersontwikkeling in plaats van tactische sessies (`no_tactical`), afwisselend aanvallend,
/// verdedigend en balbezit.
const DEVELOPMENT: [&str; 9] = [
    "Attacking Ball Work",
    "Defensive Ball Work",
    "Possession Ball Work",
    "Technical - Chance Creation",
    "Technical - Ground Defence",
    "Technical - Ball Retention",
    "Transition - Progress",
    "Transition - Press",
    "Individual Development",
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Slot {
    Tactical,
    MatchPrep,
    Fixed(&'static str),
    Extra,
}

struct WeekState<'a> {
    /// Team Bonding dat nog voor dagen na een wedstrijd vrijgehouden wordt.
    bonding_reserved: u32,
    deficit: HashMap<Factor, f32>,
    count: HashMap<String, u32>,
    eff: &'a Effectiveness,
    settings: &'a PlannerSettings,
}

impl WeekState<'_> {
    fn used(&self, name: &str) -> u32 {
        self.count.get(name).copied().unwrap_or(0)
    }

    fn take(&mut self, name: &str) -> String {
        *self.count.entry(name.to_string()).or_default() += 1;
        name.to_string()
    }

    fn tactical_total(&self) -> u32 {
        Factor::TACTICAL_AREAS.iter().map(|f| self.used(f.label())).sum()
    }

    /// Kies het tactische gebied met het grootste resterende tekort (niet al vandaag gekozen).
    fn pick_tactical(&mut self, today: &[String]) -> Option<String> {
        if self.settings.no_tactical {
            // de minst gebruikte ontwikkelsessie die vandaag nog niet staat (taktik tarzına özel havuz)
            let pool = self.settings.tactic_mode.development_pool();
            let name = pool.iter().filter(|n| !today.iter().any(|t| t == *n)).min_by_key(|n| self.used(n)).copied()?;
            return Some(self.take(name));
        }
        if self.tactical_total() >= 16 {
            return None; // categorielimiet Tactical Understanding
        }
        let best = Factor::TACTICAL_AREAS
            .iter()
            .filter(|f| !today.iter().any(|t| t == f.label()) && self.used(f.label()) < 8)
            .max_by(|a, b| self.deficit[a].total_cmp(&self.deficit[b]))
            .copied()?;
        if let Some(d) = self.deficit.get_mut(&best) {
            *d *= 0.55; // afnemend: daarna komt het volgende zwakke gebied aan de beurt
        }
        Some(self.take(best.label()))
    }

    fn pick_match_prep(&mut self, today: &[String], set_piece_week: bool) -> String {
        let ip = self.eff.phase_score(Phase::InPossession);
        let oop = self.eff.phase_score(Phase::OutOfPossession);
        let mut order: Vec<&str> = Vec::new();
        if set_piece_week {
            order.extend(SET_PIECES);
        }
        if oop <= ip {
            order.extend(MATCH_PREP_OOP);
            order.extend(MATCH_PREP_IP);
        } else {
            order.extend(MATCH_PREP_IP);
            order.extend(MATCH_PREP_OOP);
        }
        for name in order {
            if self.used(name) == 0 && !today.iter().any(|t| t == name) {
                return self.take(name);
            }
        }
        // alle specifieke sessies al gebruikt: een schrijfbare sessie i.p.v. de generieke (geen FM-code)
        if let Some(t) = self.pick_tactical(today) {
            return t;
        }
        self.take("Rest")
    }

    fn pick_dev(&mut self, today: &[String]) -> String {
        let pool = self.settings.tactic_mode.development_pool();
        if let Some(name) = pool.iter().filter(|n| !today.iter().any(|t| t == *n)).min_by_key(|n| self.used(n)).copied() {
            return self.take(name);
        }
        self.take("Individual Development")
    }

    fn pick_extra(&mut self, today: &[String], active_camp: CampMode) -> String {
        if active_camp == CampMode::BigMatchPrep && self.used("Team Bonding") < 1 {
            return self.take("Team Bonding");
        }
        if active_camp == CampMode::PlayerDevelopment {
            return self.pick_dev(today);
        }
        let buy_in = self.eff.buy_in();
        if buy_in < self.settings.bonding_below && self.used("Team Bonding") + self.bonding_reserved < 2 {
            return self.take("Team Bonding");
        }
        // erg lage tactical understanding: extra tactische sessie, anders individuele ontwikkeling (tarza özel havuz)
        let tu = (self.eff.phase_score(Phase::InPossession) + self.eff.phase_score(Phase::OutOfPossession)) / 2.0;
        if tu < 45.0 && !self.settings.no_tactical {
            if let Some(t) = self.pick_tactical(today) {
                return t;
            }
        }
        if self.settings.tactic_mode != TacticMode::Auto {
            return self.pick_dev(today);
        }
        self.take("Individual Development")
    }
}

pub(crate) fn deficit(score: f32) -> f32 {
    (100.0 - score).max(3.0).powf(1.3)
}

/// Rol van elke dag; `prev_sunday_match` = wedstrijd op de zondag ervoor,
/// `next_monday_match` = wedstrijd op de maandag erna.
fn day_roles(week: &CalendarWeek, prev_sunday_match: bool, next_monday_match: bool) -> [DayRole; 7] {
    let m = |i: i32| -> bool {
        match i {
            -1 => prev_sunday_match,
            7 => next_monday_match,
            0..=6 => week.matches[i as usize],
            _ => false,
        }
    };
    let mut roles = [DayRole::Training; 7];
    for i in 0..7i32 {
        roles[i as usize] = if m(i) {
            DayRole::Match
        } else if m(i - 1) && m(i + 1) {
            DayRole::PostAndPreMatch
        } else if m(i - 1) {
            DayRole::PostMatch
        } else if m(i + 1) {
            DayRole::PreMatch
        } else {
            DayRole::Training
        };
    }
    if matches!(week.kind, WeekKind::OffSeason) {
        for r in roles.iter_mut() {
            if *r == DayRole::Training {
                *r = DayRole::Holiday;
            }
        }
    }
    // Zonder wedstrijden: één hersteldag (zondag), net als de SI-presets.
    if week.match_count() == 0 && roles[6] == DayRole::Training {
        roles[6] = DayRole::Recovery;
    }
    roles
}

pub fn plan_week(
    week: &CalendarWeek,
    prev_sunday_match: bool,
    next_monday_match: bool,
    eff: &Effectiveness,
    settings: &PlannerSettings,
    season_week_no: u32,
) -> WeekPlan {
    let mut eff_settings = settings.clone();
    if eff_settings.auto_light_congested && week.match_count() >= 2 {
        eff_settings.load = Load::Light;
    }
    if !eff_settings.no_tactical
        && eff_settings.auto_dev_above > 0.0
        && Factor::TACTICAL_AREAS.iter().all(|f| eff.get(*f) >= eff_settings.auto_dev_above)
    {
        eff_settings.no_tactical = true;
    }
    // Özel kamplar (Kondisyon / Derbi) yalnızca ilk aktif haftaya uygulanır.
    // Kondisyon kampı sıkışık 2+ maç haftalarında güvenlik amacıyla devre dışı kalır.
    let active_camp = match eff_settings.camp_mode {
        CampMode::PreSeasonFitness if season_week_no == 1 && week.match_count() <= 1 => CampMode::PreSeasonFitness,
        CampMode::BigMatchPrep if season_week_no == 1 => CampMode::BigMatchPrep,
        CampMode::PlayerDevelopment => CampMode::PlayerDevelopment,
        _ => CampMode::Auto,
    };
    if let Some(avg) = eff_settings.squad_condition {
        let floor = eff_settings.condition_floor(week.kind.is_preseason() || active_camp == CampMode::PreSeasonFitness);
        if floor > 0.0 && avg < floor {
            eff_settings.load = Load::Light;
        }
    }
    let settings = &eff_settings;
    let mut roles = day_roles(week, prev_sunday_match, next_monday_match);
    // Milli ara / kış arası (0 maçlı hafta): kadro yorgunsa (Load::Light) hafta ortasına ekstra Recovery günü ekle
    if matches!(week.kind, WeekKind::InternationalBreak | WeekKind::WinterBreak)
        && week.match_count() == 0
        && settings.load == Load::Light
        && roles[3] == DayRole::Training
    {
        roles[3] = DayRole::Recovery;
    }
    let post_match_days = roles.iter().filter(|r| **r == DayRole::PostMatch).count() as u32;
    let sunday_bonding =
        settings.sunday_team_bonding && roles[6] == DayRole::Recovery && eff.buy_in() < settings.bonding_below;
    let mut st = WeekState {
        bonding_reserved: (post_match_days + u32::from(sunday_bonding)).min(2),
        deficit: Factor::TACTICAL_AREAS
            .iter()
            .map(|f| (*f, deficit(eff.get(*f)) * settings.tactic_mode.weight(*f)))
            .collect(),
        count: HashMap::new(),
        eff,
        settings,
    };
    let matches = week.match_count();
    let intensity = settings.preseason_intensity;
    let guarantee_bonding = intensity == PreSeasonIntensity::Heavy
        && (week.kind.is_preseason() || active_camp == CampMode::PreSeasonFitness);
    let set_piece_week = active_camp == CampMode::BigMatchPrep
        || (settings.set_pieces_every > 0 && season_week_no % settings.set_pieces_every == 0);
    // Sezon içi kondisyon yüklemesi: normalde 1× Light Conditioning, WinterBreak 2×, Kondisyon kampı seçilen tarza göre
    let mut conditioning_left: u32 = match (week.kind, matches) {
        (k, _) if k.is_preseason() => 0,
        (WeekKind::OffSeason, _) => 0,
        (_, 0) if active_camp == CampMode::PreSeasonFitness => match intensity {
            PreSeasonIntensity::Heavy => 3,
            PreSeasonIntensity::Balanced | PreSeasonIntensity::TacticalFocus => 2,
        },
        (_, 1) if active_camp == CampMode::PreSeasonFitness => match intensity {
            PreSeasonIntensity::Heavy | PreSeasonIntensity::Balanced => 2,
            PreSeasonIntensity::TacticalFocus => 1,
        },
        (WeekKind::WinterBreak, 0) if settings.load != Load::Light => 2,
        (_, 0 | 1) => 1,
        _ => 0,
    };
    let training_days: Vec<usize> = (0..7).filter(|i| roles[*i] == DayRole::Training).collect();
    let lc_day = if training_days.len() >= 3 { training_days.get(2).copied() } else { training_days.last().copied() };
    let lc_day2 = if active_camp == CampMode::PreSeasonFitness && training_days.len() >= 2 {
        training_days.first().copied().filter(|d| Some(*d) != lc_day)
    } else {
        None
    };
    let lc_day3 = if active_camp == CampMode::PreSeasonFitness && matches == 0 && training_days.len() >= 4 {
        training_days.last().copied().filter(|d| Some(*d) != lc_day && Some(*d) != lc_day2)
    } else {
        None
    };

    let mut days = Vec::new();
    let mut train_day_idx = 0usize;
    for (i, role) in roles.iter().enumerate() {
        let date = week.start + Duration::days(i as i64);
        let mut plan: [Slot; 3] = match role {
            DayRole::Match => [Slot::Fixed("Rest"), Slot::Fixed("Match"), Slot::Fixed("Rest")],
            DayRole::PostMatch => [Slot::Fixed("Recovery"), Slot::Fixed("Rest"), Slot::Extra],
            DayRole::PostAndPreMatch => [Slot::Fixed("Recovery"), Slot::MatchPrep, Slot::Fixed("Rest")],
            DayRole::PreMatch => match week.kind {
                WeekKind::PreSeasonEarly | WeekKind::PreSeasonMid => match intensity {
                    PreSeasonIntensity::Heavy => [Slot::Fixed("Conditioning"), Slot::Tactical, Slot::MatchPrep],
                    PreSeasonIntensity::Balanced => [Slot::Fixed("Light Conditioning"), Slot::Tactical, Slot::MatchPrep],
                    PreSeasonIntensity::TacticalFocus => [Slot::Tactical, Slot::Tactical, Slot::MatchPrep],
                },
                WeekKind::PreSeasonLate => match intensity {
                    PreSeasonIntensity::Heavy => [Slot::Fixed("Light Conditioning"), Slot::Tactical, Slot::MatchPrep],
                    PreSeasonIntensity::Balanced | PreSeasonIntensity::TacticalFocus => {
                        [Slot::Tactical, Slot::MatchPrep, Slot::MatchPrep]
                    }
                },
                _ => [Slot::MatchPrep, Slot::MatchPrep, Slot::MatchPrep],
            },
            DayRole::Recovery => {
                if i == 6 && sunday_bonding {
                    [Slot::Fixed("Recovery"), Slot::Fixed("Rest"), Slot::Extra]
                } else {
                    [Slot::Fixed("Recovery"), Slot::Fixed("Rest"), Slot::Fixed("Rest")]
                }
            }
            DayRole::Holiday => [Slot::Fixed("Rest"), Slot::Fixed("Rest"), Slot::Fixed("Rest")],
            DayRole::Training => {
                let td = train_day_idx;
                train_day_idx += 1;
                match week.kind {
                    WeekKind::PreSeasonEarly => match intensity {
                        PreSeasonIntensity::Heavy => {
                            if matches >= 2 {
                                [Slot::Fixed("Conditioning"), Slot::Tactical, Slot::Tactical]
                            } else if (td == 0 || (active_camp == CampMode::PreSeasonFitness && td == 2))
                                && settings.load != Load::Light
                            {
                                [Slot::Fixed("Heavy Conditioning"), Slot::Fixed("Conditioning"), Slot::Tactical]
                            } else {
                                [Slot::Fixed("Heavy Conditioning"), Slot::Tactical, Slot::Tactical]
                            }
                        }
                        PreSeasonIntensity::Balanced => {
                            if matches >= 2 {
                                [Slot::Fixed("Light Conditioning"), Slot::Tactical, Slot::Tactical]
                            } else {
                                [
                                    Slot::Fixed(if td % 2 == 0 { "Heavy Conditioning" } else { "Conditioning" }),
                                    Slot::Tactical,
                                    Slot::Tactical,
                                ]
                            }
                        }
                        PreSeasonIntensity::TacticalFocus => {
                            if td % 2 == 0 {
                                [Slot::Fixed("Light Conditioning"), Slot::Tactical, Slot::Tactical]
                            } else {
                                [Slot::Tactical, Slot::Tactical, Slot::Extra]
                            }
                        }
                    },
                    WeekKind::PreSeasonMid => match intensity {
                        PreSeasonIntensity::Heavy => {
                            if active_camp == CampMode::PreSeasonFitness && matches <= 1 {
                                [Slot::Fixed("Heavy Conditioning"), Slot::Tactical, Slot::Tactical]
                            } else {
                                [
                                    Slot::Fixed(if td % 2 == 0 { "Heavy Conditioning" } else { "Conditioning" }),
                                    Slot::Tactical,
                                    Slot::Tactical,
                                ]
                            }
                        }
                        PreSeasonIntensity::Balanced => [
                            Slot::Fixed(if td == 0 {
                                "Heavy Conditioning"
                            } else if td % 2 == 0 {
                                "Conditioning"
                            } else {
                                "Light Conditioning"
                            }),
                            Slot::Tactical,
                            Slot::Tactical,
                        ],
                        PreSeasonIntensity::TacticalFocus => {
                            if td == 0 || td == 2 {
                                [Slot::Fixed("Light Conditioning"), Slot::Tactical, Slot::Tactical]
                            } else {
                                [Slot::Tactical, Slot::Tactical, Slot::Extra]
                            }
                        }
                    },
                    WeekKind::PreSeasonLate => match intensity {
                        PreSeasonIntensity::Heavy => {
                            if active_camp == CampMode::PreSeasonFitness && matches <= 1 {
                                [
                                    Slot::Fixed(if td % 2 == 0 { "Heavy Conditioning" } else { "Conditioning" }),
                                    Slot::Tactical,
                                    Slot::Tactical,
                                ]
                            } else {
                                [
                                    Slot::Fixed(if td % 2 == 0 { "Conditioning" } else { "Light Conditioning" }),
                                    Slot::Tactical,
                                    Slot::Tactical,
                                ]
                            }
                        }
                        PreSeasonIntensity::Balanced => {
                            if td % 2 == 0 {
                                [Slot::Fixed("Light Conditioning"), Slot::Tactical, Slot::Tactical]
                            } else {
                                [Slot::Tactical, Slot::Tactical, Slot::Extra]
                            }
                        }
                        PreSeasonIntensity::TacticalFocus => {
                            if td == 0 {
                                [Slot::Fixed("Light Conditioning"), Slot::Tactical, Slot::Tactical]
                            } else {
                                [Slot::Tactical, Slot::Tactical, Slot::Extra]
                            }
                        }
                    },
                    _ if conditioning_left > 0
                        && (Some(i) == lc_day || Some(i) == lc_day2 || Some(i) == lc_day3) =>
                    {
                        conditioning_left -= 1;
                        let cond_name = if active_camp == CampMode::PreSeasonFitness {
                            match intensity {
                                PreSeasonIntensity::Heavy => {
                                    if Some(i) == lc_day2 || Some(i) == lc_day3 {
                                        "Heavy Conditioning"
                                    } else {
                                        "Conditioning"
                                    }
                                }
                                PreSeasonIntensity::Balanced => {
                                    if Some(i) == lc_day2 {
                                        "Conditioning"
                                    } else {
                                        "Light Conditioning"
                                    }
                                }
                                PreSeasonIntensity::TacticalFocus => "Light Conditioning",
                            }
                        } else {
                            "Light Conditioning"
                        };
                        [Slot::Fixed(cond_name), Slot::Tactical, Slot::Tactical]
                    }
                    _ => [Slot::Tactical, Slot::Tactical, Slot::Extra],
                }
            }
        };
        match settings.load {
            Load::Light if matches!(role, DayRole::Training | DayRole::PreMatch) => plan[2] = Slot::Fixed("Rest"),
            Load::Intense if *role == DayRole::PostMatch => plan[1] = Slot::Tactical,
            _ => {}
        }
        let mut today: Vec<String> = Vec::new();
        for slot in plan {
            let name = match slot {
                Slot::Fixed(n) => st.take(n),
                Slot::Tactical => st.pick_tactical(&today).unwrap_or_else(|| st.take("Individual Development")),
                Slot::MatchPrep => st.pick_match_prep(&today, set_piece_week),
                Slot::Extra => {
                    if *role == DayRole::PostMatch {
                        st.bonding_reserved = st.bonding_reserved.saturating_sub(1);
                        if eff.buy_in() < settings.bonding_below && st.used("Team Bonding") < 2 {
                            st.take("Team Bonding")
                        } else if eff.buy_in() < 45.0 && st.used("Community Outreach") == 0 {
                            st.take("Community Outreach")
                        } else {
                            st.take("Rest")
                        }
                    } else if i == 6 && sunday_bonding {
                        st.bonding_reserved = st.bonding_reserved.saturating_sub(1);
                        if eff.buy_in() < settings.bonding_below && st.used("Team Bonding") < 2 {
                            st.take("Team Bonding")
                        } else {
                            st.take("Rest")
                        }
                    } else {
                        st.pick_extra(&today, active_camp)
                    }
                }
            };
            today.push(name);
        }
        let slots: [String; 3] = [today[0].clone(), today[1].clone(), today[2].clone()];
        days.push(DayPlan { date, role: *role, slots });
    }

    if guarantee_bonding && st.used("Team Bonding") == 0 {
        // 1) een Rest-vak op een hersteldag / dag na de wedstrijd, 2) anders het laatste vak van de laatste trainingsdag
        let pick = days
            .iter()
            .position(|d| matches!(d.role, DayRole::PostMatch | DayRole::Recovery) && d.slots[2] == "Rest")
            .or_else(|| days.iter().rposition(|d| d.role == DayRole::Training));
        if let Some(di) = pick {
            let old = std::mem::take(&mut days[di].slots[2]);
            if let Some(c) = st.count.get_mut(&old) {
                *c = c.saturating_sub(1);
            }
            days[di].slots[2] = st.take("Team Bonding");
        }
    }

    let targets: Vec<(Factor, u32)> = Factor::TACTICAL_AREAS
        .iter()
        .map(|f| (*f, st.used(f.label())))
        .filter(|(_, n)| *n > 0)
        .collect();
    let ip: u32 = targets.iter().filter(|(f, _)| f.phase() == Some(Phase::InPossession)).map(|(_, n)| n).sum();
    let oop: u32 = targets.iter().filter(|(f, _)| f.phase() == Some(Phase::OutOfPossession)).map(|(_, n)| n).sum();
    let focus = if matches!(week.kind, WeekKind::OffSeason) {
        "Full Week of Rest"
    } else if ip as f32 > oop as f32 * 1.4 {
        "In Possession"
    } else if oop as f32 > ip as f32 * 1.4 {
        "Out Of Possession"
    } else {
        "Balanced"
    };

    let mut notes = Vec::new();
    for (f, v) in eff.weakest().into_iter().filter(|(f, _)| !f.is_tactical_area()).take(4) {
        if v < 50.0 {
            notes.push(format!("{} ({:.0}): {}", f.display_label(), v, f.advice()));
        }
    }

    let mut top: Vec<(Factor, u32)> = targets.clone();
    top.sort_by(|a, b| b.1.cmp(&a.1));
    let abbrev: Vec<&str> = top.iter().take(2).map(|(f, _)| short(*f)).collect();
    let schedule_name = if settings.no_tactical && !matches!(week.kind, WeekKind::OffSeason) {
        format!("TE {}W Dev", matches)
    } else {
        format!("TE {}W {} {}", matches, focus_short(focus), abbrev.join("+"))
    };

    WeekPlan {
        start: week.start,
        kind: week.kind,
        matches,
        days,
        focus,
        targets,
        notes,
        projected: Vec::new(),
        schedule_name,
        load: settings.load,
    }
}

fn focus_short(f: &str) -> &'static str {
    match f {
        "In Possession" => "IP",
        "Out Of Possession" => "OOP",
        "Full Week of Rest" => "Rest",
        _ => "Bal",
    }
}

pub fn short(f: Factor) -> &'static str {
    match f {
        Factor::InPossessionShape => "IPS",
        Factor::PassingStyle => "PS",
        Factor::BuildUp => "BU",
        Factor::ChanceCreation => "CC",
        Factor::OutOfPossessionShape => "OPS",
        Factor::LineOfEngagement => "LoE",
        Factor::PressingIntensity => "PI",
        Factor::PressingTrap => "PT",
        _ => "?",
    }
}

/// Jaarplan: plant week na week en schat hoe de Tactical Areas zich ontwikkelen, zodat de
/// training mee verschuift naar wat dan het zwakst is. De schatting is grof: lees de
/// Breakdown elke paar weken opnieuw uit en genereer het plan dan opnieuw.
pub fn plan_year(calendar: &[CalendarWeek], start: &Effectiveness, settings: &PlannerSettings) -> Vec<WeekPlan> {
    let mut eff = start.clone();
    let mut plan_basis = start.clone();
    let mut out = Vec::new();
    let mut active_week = 0u32;
    let block = settings.replan_every_weeks.max(1) as usize;
    for (i, week) in calendar.iter().enumerate() {
        if i % block == 0 {
            plan_basis = eff.clone(); // doelen per blok vastzetten → schema's herhalen zich
        }
        let prev_sun = i > 0 && calendar[i - 1].matches[6];
        let next_mon = calendar.get(i + 1).is_some_and(|w| w.matches[0]);
        if !matches!(week.kind, WeekKind::OffSeason) {
            active_week += 1;
        }
        let mut plan = plan_week(week, prev_sun, next_mon, &plan_basis, settings, active_week);

        // projectie: winst per sessie (afnemend naar 100), verval als niet getraind,
        // en een beetje winst door wedstrijden met de tactiek.
        for f in Factor::TACTICAL_AREAS {
            let n = plan.targets.iter().find(|(x, _)| *x == f).map(|(_, n)| *n).unwrap_or(0);
            let mut v = eff.get(f);
            for _ in 0..n {
                v += settings.gain_per_session * (1.0 - v / 105.0).max(0.0);
            }
            if n == 0 {
                v -= settings.decay_per_week;
            }
            v += 0.3 * plan.matches as f32;
            if week.kind == WeekKind::OffSeason {
                v -= settings.decay_per_week; // vakantie: extra verval
            }
            eff.set(f, v);
        }
        plan.projected = Factor::TACTICAL_AREAS.iter().map(|f| (*f, eff.get(*f))).collect();
        out.push(plan);
    }
    out
}

/// Unieke weekschema's in het plan (om eenmalig in FM aan te maken en op te slaan).
pub fn unique_schedules(plans: &[WeekPlan]) -> Vec<(String, Vec<NaiveDate>, &WeekPlan)> {
    let mut seen: Vec<(Vec<[String; 3]>, String, Vec<NaiveDate>, usize)> = Vec::new();
    for (i, p) in plans.iter().enumerate() {
        let key: Vec<[String; 3]> = p.days.iter().map(|d| d.slots.clone()).collect();
        if let Some(e) = seen.iter_mut().find(|e| e.0 == key) {
            e.2.push(p.start);
        } else {
            seen.push((key, p.schedule_name.clone(), vec![p.start], i));
        }
    }
    seen.into_iter().map(|(_, name, dates, i)| (name, dates, &plans[i])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Zonder tactische sessies: geen enkele sessie voor Tactical Understanding, in welke week dan
    /// ook; wedstrijd-, herstel- en rustdagen blijven zoals ze waren.
    #[test]
    fn no_tactical_sessions() {
        let eff = Effectiveness::default();
        let on = PlannerSettings { no_tactical: true, load: Load::Intense, ..Default::default() };
        let off = PlannerSettings { load: Load::Intense, ..Default::default() };
        let cal = default_calendar(&CalendarOptions { start: NaiveDate::from_ymd_opt(2027, 7, 1).unwrap(), ..Default::default() });
        let (with, without) = (plan_year(&cal, &eff, &on), plan_year(&cal, &eff, &off));
        let tactical = |p: &[WeekPlan]| p.iter().flat_map(|w| w.days.iter()).flat_map(|d| d.slots.iter()).filter(|s| Factor::TACTICAL_AREAS.iter().any(|f| f.label() == *s)).count();
        assert!(tactical(&without) > 100);
        assert_eq!(tactical(&with), 0);
        for (a, b) in with.iter().zip(&without) {
            assert!(a.targets.is_empty());
            for (x, y) in a.days.iter().zip(&b.days) {
                for n in &x.slots {
                    assert!(crate::model::SESSIONS.iter().any(|s| s.name == n), "onbekende sessie {n}");
                }
                if matches!(x.role, DayRole::Match | DayRole::Recovery | DayRole::Holiday) {
                    assert_eq!(x.slots, y.slots, "{:?}", x.role);
                }
            }
        }
    }

    /// Meer rust: trainingsdagen en de dag voor de wedstrijd eindigen met Rest; minder rust: na
    /// Recovery op de dag na de wedstrijd een tactische sessie. Wedstrijddagen blijven gelijk.
    #[test]
    fn load_changes_rest() {
        let mut matches = [false; 7];
        matches[5] = true; // zaterdag
        let week = CalendarWeek { start: NaiveDate::from_ymd_opt(2027, 3, 15).unwrap(), kind: WeekKind::Season, matches, note: String::new() };
        let eff = Effectiveness::default();
        let plan = |load: Load| plan_week(&week, false, false, &eff, &PlannerSettings { load, ..Default::default() }, 1);
        let rest = |p: &WeekPlan| p.days.iter().flat_map(|d| d.slots.iter()).filter(|s| *s == "Rest").count();
        let (light, normal, hard) = (plan(Load::Light), plan(Load::Balanced), plan(Load::Intense));
        assert!(rest(&light) > rest(&normal), "{} > {}", rest(&light), rest(&normal));
        for d in [0, 1, 2, 3, 4] {
            assert_eq!(light.days[d].slots[2], "Rest", "dag {d}");
        }
        assert_eq!(light.days[5].slots, normal.days[5].slots, "wedstrijddag");
        assert_eq!(hard.days[6].slots[0], "Recovery");
        assert_ne!(hard.days[6].slots[1], "Rest");
        assert_eq!(normal.days[6].slots[1], "Rest");
        for d in 0..6 {
            assert_eq!(hard.days[d].slots, normal.days[d].slots, "alleen de dag na de wedstrijd verandert");
        }
    }

    #[test]
    fn sunday_team_bonding_moves_one_session_to_sunday_rest_day() {
        let week = CalendarWeek {
            start: NaiveDate::from_ymd_opt(2027, 9, 6).unwrap(),
            kind: WeekKind::InternationalBreak,
            matches: [false; 7],
            note: String::new(),
        };
        let mut eff = Effectiveness::default();
        eff.set(Factor::TeammatesAndStaffRelationships, 40.0);

        let without = plan_week(&week, false, false, &eff, &PlannerSettings::default(), 1);
        assert_eq!(without.days[6].slots, ["Recovery", "Rest", "Rest"]);
        assert_eq!(without.days[0].slots[2], "Team Bonding");
        assert_eq!(without.days[1].slots[2], "Team Bonding");

        let with_sunday = plan_week(
            &week,
            false,
            false,
            &eff,
            &PlannerSettings { sunday_team_bonding: true, tactic_mode: TacticMode::Possession, ..Default::default() },
            1,
        );
        assert_eq!(with_sunday.days[6].slots, ["Recovery", "Rest", "Team Bonding"]);
        assert_eq!(with_sunday.days[0].slots[2], "Team Bonding");
        assert_ne!(with_sunday.days[1].slots[2], "Team Bonding");
    }

    #[test]
    fn preseason_early_and_mid_schedule_heavy_conditioning_and_friendly_prematch() {
        let mut matches = [false; 7];
        matches[5] = true; // Cumartesi hazırlık maçı
        let early = CalendarWeek {
            start: NaiveDate::from_ymd_opt(2027, 7, 5).unwrap(),
            kind: WeekKind::PreSeasonEarly,
            matches,
            note: String::new(),
        };
        let eff = Effectiveness::default();
        let plan_e = plan_week(&early, false, false, &eff, &PlannerSettings::default(), 1);
        assert_eq!(plan_e.days[0].slots[0], "Heavy Conditioning");
        assert_eq!(plan_e.days[0].slots[1], "Conditioning");
        for d in 1..4 {
            assert_eq!(plan_e.days[d].slots[0], "Heavy Conditioning");
        }
        // Hazırlık maçı öncesi (Cuma, index 4): Kondisyon + Taktik + Maç Hazırlığı
        assert_eq!(plan_e.days[4].slots[0], "Conditioning");
        assert_eq!(
            crate::model::category_of(&plan_e.days[4].slots[2]),
            crate::model::Category::MatchPreparation
        );

        let mid = CalendarWeek { kind: WeekKind::PreSeasonMid, ..early };
        let plan_m = plan_week(&mid, false, false, &eff, &PlannerSettings::default(), 2);
        let heavy_cnt = plan_m
            .days
            .iter()
            .flat_map(|d| d.slots.iter())
            .filter(|s| *s == "Heavy Conditioning")
            .count();
        assert!(heavy_cnt >= 2, "expected heavy conditioning in PreSeasonMid, got {heavy_cnt}");
    }

    #[test]
    fn fitness_camp_applies_heavy_conditioning_on_first_week_only() {
        let week = CalendarWeek {
            start: NaiveDate::from_ymd_opt(2027, 9, 13).unwrap(),
            kind: WeekKind::Season,
            matches: [false; 7],
            note: String::new(),
        };
        let eff = Effectiveness::default();
        let settings = PlannerSettings { camp_mode: CampMode::PreSeasonFitness, ..Default::default() };
        let w1 = plan_week(&week, false, false, &eff, &settings, 1);
        let w2 = plan_week(&week, false, false, &eff, &settings, 2);
        let heavy_w1 = w1.days.iter().filter(|d| d.slots[0] == "Heavy Conditioning").count();
        let heavy_w2 = w2.days.iter().filter(|d| d.slots[0] == "Heavy Conditioning").count();
        assert_eq!(heavy_w1, 2);
        assert_eq!(heavy_w2, 0);
    }

    #[test]
    fn preseason_intensity_changes_heavy_balanced_and_tactical_schedules() {
        let eff = Effectiveness::default();
        let early = CalendarWeek {
            start: NaiveDate::from_ymd_opt(2027, 7, 5).unwrap(),
            kind: WeekKind::PreSeasonEarly,
            matches: [false; 7],
            note: String::new(),
        };
        let count_slot = |plan: &WeekPlan, name: &str| -> usize {
            plan.days.iter().flat_map(|d| d.slots.iter()).filter(|s| s.as_str() == name).count()
        };

        let p_heavy = plan_week(&early, false, false, &eff, &PlannerSettings { preseason_intensity: PreSeasonIntensity::Heavy, ..Default::default() }, 1);
        let p_bal = plan_week(&early, false, false, &eff, &PlannerSettings { preseason_intensity: PreSeasonIntensity::Balanced, ..Default::default() }, 1);
        let p_tac = plan_week(&early, false, false, &eff, &PlannerSettings { preseason_intensity: PreSeasonIntensity::TacticalFocus, ..Default::default() }, 1);

        assert!(count_slot(&p_heavy, "Heavy Conditioning") > count_slot(&p_bal, "Heavy Conditioning"));
        assert_eq!(count_slot(&p_tac, "Heavy Conditioning"), 0);
        assert!(count_slot(&p_tac, "Light Conditioning") >= 2);

        let mut one_match = [false; 7];
        one_match[5] = true;
        let season = CalendarWeek {
            start: NaiveDate::from_ymd_opt(2027, 9, 13).unwrap(),
            kind: WeekKind::Season,
            matches: one_match,
            note: String::new(),
        };
        let camp_heavy = plan_week(
            &season,
            false,
            false,
            &eff,
            &PlannerSettings { camp_mode: CampMode::PreSeasonFitness, preseason_intensity: PreSeasonIntensity::Heavy, ..Default::default() },
            1,
        );
        let camp_bal = plan_week(
            &season,
            false,
            false,
            &eff,
            &PlannerSettings { camp_mode: CampMode::PreSeasonFitness, preseason_intensity: PreSeasonIntensity::Balanced, ..Default::default() },
            1,
        );
        let camp_tac = plan_week(
            &season,
            false,
            false,
            &eff,
            &PlannerSettings { camp_mode: CampMode::PreSeasonFitness, preseason_intensity: PreSeasonIntensity::TacticalFocus, ..Default::default() },
            1,
        );

        assert!(count_slot(&camp_heavy, "Heavy Conditioning") >= 1);
        assert!(count_slot(&camp_bal, "Conditioning") >= 1);
        assert!(count_slot(&camp_bal, "Light Conditioning") >= 1);
        assert_eq!(count_slot(&camp_tac, "Heavy Conditioning"), 0);
        assert_eq!(count_slot(&camp_tac, "Conditioning"), 0);
        assert_eq!(count_slot(&camp_tac, "Light Conditioning"), 1);

        let mut val = serde_json::to_value(PlannerSettings::default()).unwrap();
        val.as_object_mut().unwrap().remove("preseason_intensity");
        let decoded: PlannerSettings = serde_json::from_value(val).unwrap();
        assert_eq!(decoded.preseason_intensity, PreSeasonIntensity::Heavy);
    }

    #[test]
    fn congested_and_set_piece_weeks_only_emit_writable_fm_codes() {
        let eff = Effectiveness::default();
        let mut three_matches = [false; 7];
        three_matches[1] = true; // Tue
        three_matches[3] = true; // Thu
        three_matches[5] = true; // Sat
        let congested = CalendarWeek {
            start: NaiveDate::from_ymd_opt(2027, 10, 18).unwrap(),
            kind: WeekKind::Season,
            matches: three_matches,
            note: String::new(),
        };
        for settings in [
            PlannerSettings::default(),
            PlannerSettings { set_pieces_every: 1, ..Default::default() },
        ] {
            let p = plan_week(&congested, true, false, &eff, &settings, 1);
            for d in &p.days {
                for slot in &d.slots {
                    assert_ne!(slot, "Match Preparation", "generic Match Preparation must not be emitted");
                    assert!(
                        crate::model::session_code(slot).is_some(),
                        "unwritable slot emitted: {slot}"
                    );
                }
            }
        }

        let mut two_matches = [false; 7];
        two_matches[2] = true; // Wed
        two_matches[5] = true; // Sat
        let two_week = CalendarWeek {
            start: NaiveDate::from_ymd_opt(2027, 10, 25).unwrap(),
            kind: WeekKind::Season,
            matches: two_matches,
            note: String::new(),
        };
        let p2 = plan_week(&two_week, false, false, &eff, &PlannerSettings::default(), 1);
        for d in &p2.days {
            for slot in &d.slots {
                assert_ne!(slot, "Match Preparation", "generic Match Preparation must not be emitted");
                assert!(
                    crate::model::session_code(slot).is_some(),
                    "unwritable slot emitted: {slot}"
                );
            }
        }
    }

    #[test]
    fn preseason_condition_floor_follows_intensity() {
        let eff = Effectiveness::default();
        let pre = CalendarWeek {
            start: NaiveDate::from_ymd_opt(2027, 7, 5).unwrap(),
            kind: WeekKind::PreSeasonEarly,
            matches: [false; 7],
            note: String::new(),
        };

        let heavy_70 = plan_week(
            &pre,
            false,
            false,
            &eff,
            &PlannerSettings {
                preseason_intensity: PreSeasonIntensity::Heavy,
                squad_condition: Some(70.0),
                ..Default::default()
            },
            1,
        );
        assert_ne!(heavy_70.days[0].slots[2], "Rest", "Heavy pre-season should keep floor at 66, not 78");

        let tac_70 = plan_week(
            &pre,
            false,
            false,
            &eff,
            &PlannerSettings {
                preseason_intensity: PreSeasonIntensity::TacticalFocus,
                squad_condition: Some(70.0),
                ..Default::default()
            },
            1,
        );
        for d in tac_70.days.iter().filter(|d| d.role == DayRole::Training) {
            assert_eq!(d.slots[2], "Rest", "TacticalFocus keeps 78 floor and switches to Light at 70%");
        }

        let season = CalendarWeek { kind: WeekKind::Season, ..pre.clone() };
        let season_70 = plan_week(
            &season,
            false,
            false,
            &eff,
            &PlannerSettings {
                preseason_intensity: PreSeasonIntensity::Heavy,
                squad_condition: Some(70.0),
                ..Default::default()
            },
            1,
        );
        for d in season_70.days.iter().filter(|d| d.role == DayRole::Training) {
            assert_eq!(d.slots[2], "Rest", "Regular Season without camp keeps 78 floor");
        }

        let no_cond = plan_week(&pre, false, false, &eff, &PlannerSettings::default(), 1);
        assert_ne!(no_cond.days[0].slots[2], "Rest");
    }

    #[test]
    fn heavy_preseason_guarantees_one_team_bonding() {
        use crate::model::Component;
        let mut eff = Effectiveness::default();
        eff.set(Factor::ManagerialSupport, 90.0);
        eff.set(Factor::TeammatesAndStaffRelationships, 90.0);
        eff.set(Factor::ManagerTendencies, 90.0);
        eff.set_component(Component::PlayerBuyIn, 90.0);
        assert!(eff.buy_in() >= 60.0);

        let pre = CalendarWeek {
            start: NaiveDate::from_ymd_opt(2027, 7, 5).unwrap(),
            kind: WeekKind::PreSeasonEarly,
            matches: [false; 7],
            note: String::new(),
        };
        let count_tb = |p: &WeekPlan| -> usize {
            p.days.iter().flat_map(|d| d.slots.iter()).filter(|s| s.as_str() == "Team Bonding").count()
        };

        let p_heavy = plan_week(
            &pre,
            false,
            false,
            &eff,
            &PlannerSettings { preseason_intensity: PreSeasonIntensity::Heavy, ..Default::default() },
            1,
        );
        let p_bal = plan_week(
            &pre,
            false,
            false,
            &eff,
            &PlannerSettings { preseason_intensity: PreSeasonIntensity::Balanced, ..Default::default() },
            1,
        );

        assert_eq!(count_tb(&p_heavy), 1);
        assert_eq!(count_tb(&p_bal), 0);
    }
}
