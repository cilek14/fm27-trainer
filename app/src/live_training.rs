//! Training automatisch in FM zetten: de kalender van FM lezen (via de module), elke komende
//! week plannen met de echte wedstrijddagen en de huidige Tactical Effectiveness, en de
//! sessies terugschrijven. Alleen dagen ná de spel-datum; wedstrijd- en reisdagen blijven van FM.

use anyhow::{Context, Result};
use chrono::{Datelike, Duration, NaiveDate};
use serde_json::{Value, json};
use std::collections::HashSet;

use crate::agent;
use crate::model::{self, Effectiveness};
use crate::planner::{self, CalendarWeek, PlannerSettings, WeekKind};

#[derive(Clone, Debug)]
pub struct WeekPreview {
    pub start: NaiveDate,
    /// FM's naam voor het schema van deze week ("Tactical Focus - Balanced", "Full Week of Rest", …).
    pub name: String,
    /// Algılanan sezon dönemi (Sezon, Sezon Öncesi, Milli Ara, Kış Arası vb.).
    pub kind: WeekKind,
    /// Rustweek (vakantie): die laat de app altijd aan FM.
    pub rest: bool,
    pub matches: usize,
    pub focus: String,
    pub current: Vec<[u16; 3]>,
    pub planned: Vec<[u16; 3]>,
    pub editable: [bool; 7],
    pub written: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub today: Option<NaiveDate>,
    pub weeks: Vec<WeekPreview>,
    pub written_days: usize,
    /// okunan takvimin (tarih + tüm haftaların kodları) özeti; hızlı modda değişiklik kontrolü için
    pub calendar_hash: u64,
    /// `AutoKeep::unchanged_if` ile aynı özet okundu: planlanmadı, yazılmadı, `weeks` boş
    pub unchanged: bool,
}

/// Yalnızca otomatik korumanın verdiği girdiler. Elle yazma ve ilk yazma `Default` ile çağırır:
/// davranış eskisi gibi (her gün plana yazılır).
#[derive(Clone, Debug, Default)]
pub struct AutoKeep {
    /// Uygulamanın daha önce Recovery (301) yazdığı (gün, slot) çiftleri. FM orada 301'i Rest'e (300)
    /// çevirdiyse kabul edilir (`keep_fm_rest_for_recovery`); başka hiçbir yerde değil.
    pub app_recovery: HashSet<(NaiveDate, usize)>,
    /// FM'nin bir oyun gününde defalarca geri aldığı günler: FM'nin hâli kalır, yazılmaz.
    pub leave: HashSet<NaiveDate>,
    /// Önceki okumanın `calendar_hash`'i: takvim ve tarih aynıysa planlama/yazma atlanır.
    pub unchanged_if: Option<u64>,
}

/// Takvimin özeti: oyun tarihi ve her haftanın başlangıcı ile kodları.
fn calendar_hash(today: NaiveDate, weeks: &[(NaiveDate, Vec<[u16; 3]>, String)]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    today.hash(&mut h);
    for (start, days, _) in weeks {
        start.hash(&mut h);
        days.hash(&mut h);
    }
    h.finish()
}

fn fm_date(v: &Value) -> Option<NaiveDate> {
    NaiveDate::from_yo_opt(v.get("year")?.as_i64()? as i32, v.get("doy")?.as_u64()? as u32)
}

fn codes(v: &Value) -> Vec<[u16; 3]> {
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|d| {
                    let x = |i: usize| d.get(i).and_then(|c| c.as_u64()).unwrap_or(0) as u16;
                    [x(0), x(1), x(2)]
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Naam van het schema van een week: het record begint met een pointer naar een FM-string.
/// Gelezen met de algemene leesopdracht, zodat dit ook met oudere modules werkt.
fn week_name(addr: &str) -> Option<String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<u64, String>>> = OnceLock::new();
    let r = agent::request(json!({"cmd": "read", "addr": addr, "len": 8})).ok()?;
    let b = hex_bytes(r.get("hex")?.as_str()?)?;
    let ptr = u64::from_le_bytes(b.get(..8)?.try_into().ok()?);
    if ptr == 0 {
        return None;
    }
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(n) = cache.lock().ok()?.get(&ptr) {
        return Some(n.clone());
    }
    let r = agent::request(json!({"cmd": "read", "addr": format!("{ptr:#x}"), "len": 72})).ok()?;
    let b = hex_bytes(r.get("hex")?.as_str()?)?;
    let len = u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize;
    let name = String::from_utf8(b.get(4..4 + len)?.to_vec()).ok()?;
    cache.lock().ok()?.insert(ptr, name.clone());
    Some(name)
}

fn hex_bytes(s: &str) -> Option<Vec<u8>> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

fn is_match_or_travel(d: &[u16; 3]) -> bool {
    d.iter().any(|c| *c == 500 || *c == 402)
}

pub(crate) fn is_rest_week(name: &str, cur: &[[u16; 3]]) -> bool {
    name.contains("Rest")
        || (!cur.is_empty()
            && cur.iter().all(|d| d.iter().all(|c| matches!(*c, 300 | 320 | 600))))
}

pub(crate) fn classify_week_kind(
    start: NaiveDate,
    match_count: usize,
    fm_name: &str,
    weeks_since_holiday: Option<usize>,
    has_holiday_in_cal: bool,
) -> WeekKind {
    let low = fm_name.to_ascii_lowercase();
    if low.contains("pre-season")
        || low.contains("preseason")
        || low.contains("voorbereiding")
        || low.contains("vorbereitung")
        || low.contains("sezon öncesi")
    {
        if low.contains("early") || low.contains("begin") {
            return WeekKind::PreSeasonEarly;
        }
        if low.contains("late") || low.contains("eind") {
            return WeekKind::PreSeasonLate;
        }
        return match weeks_since_holiday {
            Some(1..=2) => WeekKind::PreSeasonEarly,
            Some(n) if n >= 5 => WeekKind::PreSeasonLate,
            _ => WeekKind::PreSeasonMid,
        };
    }

    if let Some(wsh) = weeks_since_holiday {
        match wsh {
            1..=2 => return WeekKind::PreSeasonEarly,
            3..=4 => return WeekKind::PreSeasonMid,
            5 => return WeekKind::PreSeasonLate,
            _ => {}
        }
    }

    let mid = start + Duration::days(3);
    let m = mid.month();
    let d = mid.day();

    if weeks_since_holiday.is_none() && !has_holiday_in_cal {
        match (m, d) {
            (6, 15..) | (7, 1..=10) => return WeekKind::PreSeasonEarly,
            (7, 11..=24) => return WeekKind::PreSeasonMid,
            (7, 25..) | (8, 1..=5) if match_count <= 1 => return WeekKind::PreSeasonLate,
            _ => {}
        }
    }

    match (m, d) {
        (12, 15..) | (1, 1..=15) if match_count == 0 => WeekKind::WinterBreak,
        (8..=12 | 1..=5, _) if match_count == 0 => WeekKind::InternationalBreak,
        _ => WeekKind::Season,
    }
}

/// FM'nin takvimi: oyun tarihi ve her hafta (pazartesi, 7 gün × 3 kod, kaydın adresi).
type RawWeek = (NaiveDate, Vec<[u16; 3]>, String);
/// Adı ve dinlenme haftası olup olmadığı eklenmiş hafta: (pazartesi, kodlar, FM'deki program adı, dinlenme).
type NamedWeek = (NaiveDate, Vec<[u16; 3]>, String, bool);

fn fetch_weeks() -> Result<(NaiveDate, Vec<RawWeek>)> {
    let data = agent::request(json!({"cmd": "training_weeks"})).with_context(|| crate::t!("trainingskalender", "training calendar", "antrenman takvimi"))?;
    let today = fm_date(&data["today"]).with_context(|| crate::t!("speldatum", "game date", "oyun tarihi"))?;
    let raw_weeks = data["weeks"]
        .as_array()
        .with_context(|| crate::t!("weken", "weeks", "haftalar"))?
        .iter()
        .filter_map(|w| Some((fm_date(&w["start"])?, codes(&w["days"]), w["addr"].as_str().unwrap_or("").to_string())))
        .filter(|(_, d, _)| d.len() == 7)
        .collect();
    Ok((today, raw_weeks))
}

fn enrich(raw_weeks: Vec<RawWeek>) -> Vec<NamedWeek> {
    raw_weeks
        .into_iter()
        .map(|(start, cur, addr)| {
            let name = week_name(&addr).unwrap_or_default();
            let rest = is_rest_week(&name, &cur);
            (start, cur, name, rest)
        })
        .collect()
}

fn match_days(cur: &[[u16; 3]]) -> [bool; 7] {
    let mut matches = [false; 7];
    for (m, d) in matches.iter_mut().zip(cur) {
        *m = d.contains(&500);
    }
    matches
}

/// Her haftanın dönemi (dinlenme haftası = `OffSeason`). Son tatilden bu yana geçen hafta sayısı takvimin
/// tamamı üzerinden (geçmiş haftalar dahil) sayılır.
fn classify_weeks(weeks: &[NamedWeek]) -> Vec<WeekKind> {
    let has_holiday_in_cal = weeks.iter().any(|w| w.3);
    let mut last_holiday_idx: Option<usize> = None;
    weeks
        .iter()
        .enumerate()
        .map(|(i, (start, cur, name, rest))| {
            if *rest {
                last_holiday_idx = Some(i);
                return WeekKind::OffSeason;
            }
            let match_count = match_days(cur).iter().filter(|m| **m).count();
            classify_week_kind(*start, match_count, name, last_holiday_idx.map(|h| i - h), has_holiday_in_cal)
        })
        .collect()
}

/// FM'nin takviminden sezon takvimi: bugünün haftasından itibaren her hafta, maç (500) olan günler
/// işaretli; dinlenme/tatil haftaları `OffSeason`. Kura çekilmemiş kupa turları FM'de henüz yoktur.
pub(crate) fn fixture_calendar(today: NaiveDate, weeks: &[NamedWeek]) -> Vec<CalendarWeek> {
    let kinds = classify_weeks(weeks);
    weeks
        .iter()
        .zip(kinds)
        .filter(|((start, ..), _)| *start + Duration::days(6) >= today)
        .map(|((start, cur, _, rest), kind)| CalendarWeek {
            start: *start,
            kind,
            matches: if *rest { [false; 7] } else { match_days(cur) },
            note: String::new(),
        })
        .collect()
}

/// FM'nin takvimini okuyup sezon takvimine çevirir (yalnızca okuma).
pub fn read_fixtures() -> Result<(NaiveDate, Vec<CalendarWeek>)> {
    let (today, raw) = fetch_weeks()?;
    Ok((today, fixture_calendar(today, &enrich(raw))))
}

/// Plant de komende weken; schrijft ze naar FM als `write`. Met `skip` worden weken die
/// al eerder ingepland zijn overgeslagen (automatische modus).
///
/// Elke week wordt gepland met een geschatte stand van de Tactical Areas: na elke week telt de app de
/// geplande sessies op (en een beetje verval voor wat niet getraind is), zodat de focus over de weken
/// meeschuift in plaats van elke week dezelfde drie gebieden te trainen. Rustweken ("Full Week of
/// Rest") blijven van FM.
pub fn run(eff: &Effectiveness, settings: &PlannerSettings, write: bool, skip: &HashSet<NaiveDate>, keep: &AutoKeep) -> Result<Outcome> {
    let (today, raw_weeks) = fetch_weeks()?;
    let hash = calendar_hash(today, &raw_weeks);
    if keep.unchanged_if == Some(hash) {
        return Ok(Outcome { today: Some(today), calendar_hash: hash, unchanged: true, ..Default::default() });
    }

    let enriched = enrich(raw_weeks);
    let kinds = classify_weeks(&enriched);

    let mut out = Outcome { today: Some(today), calendar_hash: hash, ..Default::default() };
    let mut proj = eff.clone();
    let mut upcoming_no: u32 = 0;

    for (i, (start, cur, name, rest)) in enriched.iter().enumerate() {
        if *start + Duration::days(6) <= today {
            continue; // week is voorbij
        }
        if *rest {
            out.weeks.push(WeekPreview {
                start: *start,
                name: name.clone(),
                kind: WeekKind::OffSeason,
                rest: true,
                matches: 0,
                focus: "Full Week of Rest".into(),
                current: cur.clone(),
                planned: cur.clone(),
                editable: [false; 7],
                written: 0,
            });
            continue;
        }
        upcoming_no += 1;
        let matches = match_days(cur);
        let prev_sun = i > 0 && enriched[i - 1].1[6].contains(&500);
        let next_mon = enriched.get(i + 1).is_some_and(|w| w.1[0].contains(&500));
        let kind = kinds[i];
        let cw = CalendarWeek { start: *start, kind, matches, note: String::new() };
        let plan = planner::plan_week(&cw, prev_sun, next_mon, &proj, settings, upcoming_no);
        let codes: Vec<[Option<u16>; 3]> =
            plan.days.iter().map(|d| [0, 1, 2].map(|s| model::session_code(&d.slots[s]))).collect();
        let roles: Vec<planner::DayRole> = plan.days.iter().map(|d| d.role).collect();
        let rank = |c: u16| session_rank(c, &proj, settings);
        let light = plan.load == planner::Load::Light;
        let (mut planned, editable) =
            place_week(*start, today, cur, &codes, &keep.leave, &roles, light, &rank, settings.write_locked_slots);
        keep_fm_rest_for_recovery(*start, cur, &mut planned, &keep.app_recovery);
        // geschatte vooruitgang: de volgende week mikt op wat dan het zwakst is. Met kilitli slotlar telt
        // alleen wat echt in de kalender komt; zonder 600 blijft het de planning (zoals vroeger).
        let locked = !settings.write_locked_slots && cur.iter().flatten().any(|c| *c == 600);
        let targets = if locked { area_counts(&planned) } else { plan.targets.clone() };
        for f in crate::model::Factor::TACTICAL_AREAS {
            let n = targets.iter().find(|(x, _)| *x == f).map(|(_, n)| *n).unwrap_or(0);
            let mut v = proj.get(f);
            for _ in 0..n {
                v += settings.gain_per_session * (1.0 - v / 105.0).max(0.0);
            }
            if n == 0 {
                v -= settings.decay_per_week;
            }
            proj.set(f, v);
        }
        let mut written = 0;
        if write && !skip.contains(start) && planned != *cur {
            let req = json!({
                "cmd": "set_week",
                "start": {"year": start.year(), "doy": start.ordinal()},
                "days": planned,
                // isteğe bağlı: yarı profesyonel kulübün kilitli "Yok" (600) slotlarına da yaz
                "allow_locked": settings.write_locked_slots,
            });
            let r = agent::request(req).with_context(|| format!("week van {start} schrijven"))?;
            written = r.get("days").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            out.written_days += written;
        }
        out.weeks.push(WeekPreview {
            start: *start,
            name: name.clone(),
            kind,
            rest: false,
            matches: matches.iter().filter(|m| **m).count(),
            focus: plan.focus.to_string(),
            current: cur.clone(),
            planned,
            editable,
            written,
        });
    }
    Ok(out)
}

/// Bir haftanın planını FM'nin takvimine yerleştirir: yazılacak kodlar ve düzenlenebilir günler.
/// `codes` = planlayıcının gün/slot seans kodları. Yalnızca bugünden sonraki, maç/seyahat olmayan, bilinen
/// kodlu ve otomatik korumanın bırakmadığı (`leave`) günler düzenlenir; 500/402/600 hiç planlanmaz.
/// `write_locked` kapalıyken (varsayılan) FM'nin kilitli 600 slotları kalır ve oraya düşen seanslar
/// `fit_to_open_slots` ile dağıtılır; açıkken (isteğe bağlı ayar) 600 slotlar her slot gibi plana yazılır,
/// üç slotu 600 olan gün de düzenlenir.
#[allow(clippy::too_many_arguments)]
pub(crate) fn place_week(
    start: NaiveDate,
    today: NaiveDate,
    cur: &[[u16; 3]],
    codes: &[[Option<u16>; 3]],
    leave: &HashSet<NaiveDate>,
    roles: &[planner::DayRole],
    light: bool,
    rank: &dyn Fn(u16) -> (u8, f32),
    write_locked: bool,
) -> (Vec<[u16; 3]>, [bool; 7]) {
    let mut planned = cur.to_vec();
    let mut editable = [false; 7];
    for d in 0..7.min(cur.len()) {
        let date = start + Duration::days(d as i64);
        // een code die de app niet kent (leeg vak, nieuw soort dag) laat de module ook ongemoeid
        editable[d] = date > today && !is_match_or_travel(&cur[d]) && cur[d].iter().all(|c| *c <= 600);
        // FM bu günü defalarca geri aldı: otomatik koruma artık ona dokunmaz
        if leave.contains(&date) {
            editable[d] = false;
        }
        if !editable[d] {
            continue;
        }
        for s in 0..3 {
            if let Some(code) = codes.get(d).and_then(|c| c[s]).filter(|c| !matches!(c, 500 | 402 | 600)) {
                planned[d][s] = code;
            }
        }
    }
    // FM'nin kilitli "Yok" slotları (600) FM'de kalır; oraya planlanan seanslar açık Rest slotlarına
    if !write_locked {
        fit_to_open_slots(cur, &mut planned, &mut editable, roles, light, rank);
    }
    (planned, editable)
}

/// FM, uygulamanın yazdığı Recovery (301) slotlarını ilk gün geçişinde Rest'e (300) çeviriyor
/// (canlı ölçüm, yarı profesyonel kulüp; nedeni bilinmiyor). Otomatik koruma bununla gün gün
/// ping-pong oynamasın: uygulamanın daha önce 301 yazdığı (`app_wrote`) ve FM'de şimdi 300 olan slotta
/// planlanan 301 kabul edilir, 300 kalır. Yalnızca bu çift ve yalnızca bu slotlar: FM'nin kendi şablonunda
/// 300 olan bir slota planlanan 301 (ör. profesyonel kulüp, ilk yazma) normal yazılır.
pub(crate) fn keep_fm_rest_for_recovery(start: NaiveDate, cur: &[[u16; 3]], planned: &mut [[u16; 3]], app_wrote: &HashSet<(NaiveDate, usize)>) {
    if app_wrote.is_empty() {
        return;
    }
    for (d, (c, p)) in cur.iter().zip(planned.iter_mut()).enumerate() {
        let date = start + Duration::days(d as i64);
        for s in 0..3 {
            if c[s] == 300 && p[s] == 301 && app_wrote.contains(&(date, s)) {
                p[s] = 300;
            }
        }
    }
}

/// Bir yazma sonucunda uygulamanın gerçekten 301 yazdığı (gün, slot) çiftleri: yazılan haftanın
/// değişen, düzenlenebilir günlerinde planı 301 olan ve FM'de 301 olmayan slotlar.
pub(crate) fn recovery_written(w: &WeekPreview) -> Vec<(NaiveDate, usize)> {
    if w.written == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for d in 0..7.min(w.current.len()).min(w.planned.len()) {
        if !w.editable[d] || w.current[d] == w.planned[d] {
            continue;
        }
        for s in 0..3 {
            if w.planned[d][s] == 301 && w.current[d][s] != 301 {
                out.push((w.start + Duration::days(d as i64), s));
            }
        }
    }
    out
}

/// FM'nin aynı günü geri alma sayacı (gün → (sayıldığı oyun günü, sayı)). Bir oyun günü içinde aynı gün
/// `MAX_REVERTS_PER_DAY`'den fazla geri alındıysa `true` döner: otomatik koruma o günü bırakır.
/// Oyun günü değişince sayı sıfırdan başlar.
pub const MAX_REVERTS_PER_DAY: u32 = 3;

pub(crate) fn note_revert(counts: &mut std::collections::HashMap<NaiveDate, (NaiveDate, u32)>, day: NaiveDate, game_today: NaiveDate) -> bool {
    let e = counts.entry(day).or_insert((game_today, 0));
    if e.0 != game_today {
        *e = (game_today, 0);
    }
    e.1 += 1;
    e.1 > MAX_REVERTS_PER_DAY
}

/// Taktik alan seanslarının sayısı (planlayıcının `targets` biçiminde), son kodlardan.
fn area_counts(planned: &[[u16; 3]]) -> Vec<(model::Factor, u32)> {
    model::Factor::TACTICAL_AREAS
        .iter()
        .map(|f| {
            let n = planned.iter().flatten().filter(|c| model::session_by_code(**c) == Some(f.label())).count();
            (*f, n as u32)
        })
        .filter(|(_, n)| *n > 0)
        .collect()
}

/// Bir seansın önceliği (küçük = önemli): önce taktik alanlar (planlayıcının açığı × taktik ağırlığı büyük
/// olan önce), sonra maç hazırlığı, gelişim, kondisyon, takım ruhu.
pub(crate) fn session_rank(code: u16, eff: &Effectiveness, settings: &PlannerSettings) -> (u8, f32) {
    match code {
        0..=7 => {
            let area = model::session_by_code(code)
                .and_then(|n| model::Factor::TACTICAL_AREAS.iter().find(|f| f.label() == n).copied());
            let need = area.map_or(0.0, |f| planner::deficit(eff.get(f)) * settings.tactic_mode.weight(f));
            (0, -need)
        }
        100..=108 => (1, 0.0),
        200..=299 => (2, 0.0),
        302..=304 | 322 => (3, 0.0),
        400 | 401 => (4, 0.0),
        _ => (5, 0.0),
    }
}

/// Yarı profesyonel kulüplerde FM bazı slotları "Yok" (kod 600, Not Available) olarak kilitler: kullanıcı
/// değiştiremez, FM yazılanı geri alır. Bu slotlar plan sonrası yine 600 olur; üç slotu da 600 olan gün
/// düzenlenemez (FM'nin günü). Kilitli slota planlanmış antrenman seansları (dinlenme/toparlanma değil)
/// öncelik sırasıyla (`rank`, küçük = önemli) aynı haftanın açık, düzenlenebilir slotlarına dağıtılır:
/// 1. antrenman günlerinde (`DayRole::Training`), sonra maçtan önceki günde (`PreMatch`) planın Rest (300)
///    bıraktığı slot (`PreMatch`'e ağır kondisyon 303/304 hiç konmaz; `light` = `Load::Light` haftasında
///    PreMatch'in Rest slotu bilerek boş kalır, doldurulmaz);
/// 2. yer yoksa bir antrenman günündeki daha az önemli bir antrenman seansının yeri (o seans düşer).
///
/// Aynı günde iki kez değil, `max_per_week` aşılmadan; maç sonrası/toparlanma günleri ve maç hazırlığı
/// günleri (PreMatch'teki seanslar) korunur. 600 yoksa hiçbir şey değişmez.
pub(crate) fn fit_to_open_slots(
    cur: &[[u16; 3]],
    planned: &mut [[u16; 3]],
    editable: &mut [bool; 7],
    roles: &[planner::DayRole],
    light: bool,
    rank: &dyn Fn(u16) -> (u8, f32),
) {
    use planner::DayRole;
    let n = 7.min(cur.len()).min(planned.len());
    let is_training = |c: u16| !matches!(c, 300 | 301 | 320 | 321 | 402 | 500 | 600);
    let is_cond = |c: u16| matches!(c, 302 | 303 | 304 | 322);
    // planlayıcı bu hafta kondisyon seansı koymuş muydu (kilitli slotlara düşenler dahil)?
    let had_cond = (0..n).any(|d| editable[d] && planned[d].iter().any(|c| is_cond(*c)));
    let mut displaced = Vec::new();
    for d in 0..n {
        for s in 0..3 {
            if cur[d][s] != 600 {
                continue;
            }
            if editable[d] && is_training(planned[d][s]) {
                displaced.push(planned[d][s]);
            }
            planned[d][s] = 600;
        }
        if cur[d].iter().all(|c| *c == 600) {
            editable[d] = false;
        }
    }
    if displaced.is_empty() {
        return;
    }
    let cmp = |a: &u16, b: &u16| rank(*a).partial_cmp(&rank(*b)).unwrap_or(std::cmp::Ordering::Equal);
    let max_per_week = |c: u16| -> usize {
        model::session_by_code(c)
            .and_then(|n| model::SESSIONS.iter().find(|s| s.name == n))
            .map_or(usize::MAX, |s| s.max_per_week.max(0) as usize)
    };
    let open = |d: usize, s: usize| editable[d] && cur[d][s] != 600;
    let cond_count = |planned: &[[u16; 3]]| planned.iter().flatten().filter(|c| is_cond(**c)).count();
    while !displaced.is_empty() {
        // Kondisyon tabanı: haftada kondisyon kalmadıysa önce o yerleşir; yoksa sıra (kademe, haftada zaten
        // var mı, açık) ile: haftada henüz olmayan taktik alan, tekrarlanandan önce gelir.
        let force_cond = had_cond && cond_count(planned) == 0;
        let idx = if force_cond { displaced.iter().position(|c| is_cond(*c)) } else { None };
        let forced = idx.is_some();
        let idx = idx.unwrap_or_else(|| {
            let key = |c: u16| {
                let (tier, need) = rank(c);
                let present = (0..=7).contains(&c) && planned.iter().flatten().any(|x| *x == c);
                (tier, present as u8, need)
            };
            (0..displaced.len())
                .min_by(|&i, &j| {
                    key(displaced[i]).partial_cmp(&key(displaced[j])).unwrap_or(std::cmp::Ordering::Equal)
                })
                .unwrap_or(0)
        });
        let code = displaced.remove(idx);
        let used = planned.iter().flatten().filter(|c| **c == code).count();
        if used >= max_per_week(code) {
            continue;
        }
        let free = |role: DayRole, planned: &[[u16; 3]]| {
            (0..n).find_map(|d| {
                if roles.get(d) != Some(&role) || planned[d].contains(&code) {
                    return None;
                }
                (0..3).find(|&s| open(d, s) && planned[d][s] == 300).map(|s| (d, s))
            })
        };
        // maçtan önceki gün: ağır kondisyon (303/304) yok; Light yükte o günün Rest'i planın kendisi
        let pre_match_ok = !light && !matches!(code, 303 | 304);
        let spot = free(DayRole::Training, planned)
            .or_else(|| if pre_match_ok { free(DayRole::PreMatch, planned) } else { None })
            .or_else(|| {
                // en az önemli seansın yeri; kondisyon tabanı için koşulsuz, aksi halde yalnızca daha önemliyse.
                // Haftadaki son kondisyon seansı asla yerinden edilmez.
                let cond_total = cond_count(planned);
                (0..n)
                    .filter(|&d| roles.get(d) == Some(&DayRole::Training) && !planned[d].contains(&code))
                    .flat_map(|d| (0..3).map(move |s| (d, s)))
                    .filter(|&(d, s)| open(d, s) && is_training(planned[d][s]))
                    .filter(|&(d, s)| !(is_cond(planned[d][s]) && cond_total <= 1))
                    .filter(|&(d, s)| (forced && !is_cond(planned[d][s])) || cmp(&code, &planned[d][s]) == std::cmp::Ordering::Less)
                    .max_by(|a, b| cmp(&planned[a.0][a.1], &planned[b.0][b.1]))
            });
        if let Some((d, s)) = spot {
            planned[d][s] = code;
        }
    }
}

/// Korte naam voor in het overzicht.
pub fn short(code: u16) -> &'static str {
    match code {
        0 => "PS",
        1 => "BU",
        2 => "CC",
        3 => "IPS",
        4 => "LoE",
        5 => "PI",
        6 => "PT",
        7 => "OPS",
        100 => "PrAv",
        101 => "BallP",
        102 => "F3rd",
        103 => "DBlk",
        104 => "DPos",
        105 => "DEng",
        106 => "Cor",
        107 => "FK",
        108 => "Pen",
        200 => "ID",
        201 => "ABW",
        202 => "DBW",
        203 => "PBW",
        220 => "AtkB",
        221 => "AtkP",
        222 => "AtkD",
        223 => "AtkW",
        224 => "DefB",
        225 => "DefE",
        226 => "DefD",
        227 => "DefW",
        228 => "ThA",
        229 => "ThD",
        230 => "TeCC",
        231 => "TeCv",
        232 => "TeBR",
        233 => "TeGD",
        234 => "TeAD",
        235 => "TrR",
        236 => "TrP",
        237 => "TrPg",
        238 => "GKB",
        239 => "GKS",
        240 => "GKH",
        241 => "GK1",
        242 => "GKD",
        243 => "SPDv",
        244 => "SPPn",
        300 | 320 => "Rest",
        301 | 321 => "Rec",
        302 | 322 => "LCon",
        303 => "Con",
        304 => "HCon",
        400 => "Bond",
        401 => "Comm",
        402 => "Reis",
        500 => "MATCH",
        600 => "N/A",
        _ => "·",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planner::DayRole;

    const T: DayRole = DayRole::Training;

    /// Gelijke prioriteit per tier (codevolgorde binnen een tier telt niet).
    fn flat(c: u16) -> (u8, f32) {
        session_rank(c, &Effectiveness::default(), &PlannerSettings::default())
    }

    fn day(n: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 8, n).unwrap()
    }

    #[test]
    fn fm_rest_is_accepted_only_where_the_app_wrote_recovery() {
        let start = day(24);
        let cur = vec![[300, 300, 300], [301, 300, 0], [300, 300, 300]];
        let mut planned = vec![[0, 301, 301], [301, 301, 301], [301, 300, 300]];
        // uygulama Pzt 2. ve 3. slota, Sal 2. slota 301 yazmıştı; Çar 1. slota hiç yazmadı
        let wrote: HashSet<(NaiveDate, usize)> = [(day(24), 1), (day(24), 2), (day(25), 1), (day(25), 2)].into_iter().collect();
        keep_fm_rest_for_recovery(start, &cur, &mut planned, &wrote);
        assert_eq!(planned[0], [0, 300, 300], "FM'nin 301→300'ü kabul edilir");
        assert_eq!(planned[1], [301, 300, 301], "yalnızca 300 → 301 çifti; 0 olan slota 301 yazılır");
        assert_eq!(planned[2], [301, 300, 300], "uygulamanın yazmadığı slotta 301 yazılır");
    }

    #[test]
    fn planned_recovery_is_written_on_first_and_manual_writes() {
        // profesyonel kulüp / ilk yazma / elle yazma: boş küme, FM şablonundaki 300'e 301 yazılır
        let cur = vec![[300, 300, 300]; 7];
        let mut planned = vec![[301, 300, 300]; 7];
        keep_fm_rest_for_recovery(day(24), &cur, &mut planned, &HashSet::new());
        assert!(planned.iter().all(|d| *d == [301, 300, 300]));
    }

    #[test]
    fn recovery_written_lists_only_slots_the_app_changed_to_301() {
        let mut w = WeekPreview {
            start: day(24),
            name: String::new(),
            kind: WeekKind::Season,
            rest: false,
            matches: 0,
            focus: String::new(),
            current: vec![[300, 300, 300], [301, 300, 300], [300, 300, 300], [300, 300, 300], [300; 3], [300; 3], [300; 3]],
            planned: vec![[301, 0, 300], [301, 301, 300], [301, 300, 300], [300, 300, 300], [300; 3], [300; 3], [300; 3]],
            editable: [true, true, false, true, true, true, true],
            written: 2,
        };
        assert_eq!(recovery_written(&w), vec![(day(24), 0), (day(25), 1)], "Çar düzenlenemez; Sal 1. slot zaten 301");
        w.written = 0;
        assert!(recovery_written(&w).is_empty(), "yazılmayan hafta");
    }

    #[test]
    fn revert_counter_gives_up_after_three_in_one_game_day() {
        let mut c = std::collections::HashMap::new();
        let (sun, mon) = (day(23), day(24));
        let target = day(26);
        for _ in 0..MAX_REVERTS_PER_DAY {
            assert!(!note_revert(&mut c, target, sun));
        }
        assert!(note_revert(&mut c, target, sun), "aynı oyun gününde 4. geri alma: bırak");
        // yeni oyun günü: sayı sıfırlanır
        assert!(!note_revert(&mut c, target, mon));
        assert_eq!(c[&target], (mon, 1));
        // başka bir gün ayrı sayılır
        assert!(!note_revert(&mut c, day(27), sun));
    }

    #[test]
    fn heavy_conditioning_never_goes_to_pre_match_day() {
        let mut cur = vec![[300, 300, 300]; 7];
        cur[0] = [600, 600, 600];
        let mut planned = cur.clone();
        planned[0] = [304, 600, 600];
        let mut ed = [true; 7];
        let mut roles = [DayRole::Recovery; 7];
        roles[1] = DayRole::PreMatch; // tek açık Rest slotu maçtan önceki günde
        fit_to_open_slots(&cur, &mut planned, &mut ed, &roles, false, &flat);
        assert!(!planned.iter().flatten().any(|c| *c == 304), "{planned:?}");
        // hafif kondisyon (302) olabilir
        let mut planned = cur.clone();
        planned[0] = [302, 600, 600];
        let mut ed = [true; 7];
        fit_to_open_slots(&cur, &mut planned, &mut ed, &roles, false, &flat);
        assert!(planned[1].contains(&302), "{planned:?}");
    }

    #[test]
    fn light_load_keeps_pre_match_rest_slot() {
        let mut cur = vec![[300, 300, 300]; 7];
        cur[0] = [600, 600, 600];
        let mut planned = cur.clone();
        planned[0] = [2, 600, 600];
        planned[1] = [1, 101, 300]; // PreMatch, Light: son slot bilerek Rest
        let mut roles = [DayRole::Recovery; 7];
        roles[1] = DayRole::PreMatch;
        let mut ed = [true; 7];
        let mut light = planned.clone();
        fit_to_open_slots(&cur, &mut light, &mut ed, &roles, true, &flat);
        assert_eq!(light[1], [1, 101, 300], "Light: PreMatch'in Rest'i dolmaz");
        let mut ed = [true; 7];
        fit_to_open_slots(&cur, &mut planned, &mut ed, &roles, false, &flat);
        assert_eq!(planned[1], [1, 101, 2], "Balanced: doldurulur");
    }

    #[test]
    fn locked_600_slots_stay_600() {
        let cur = vec![[300, 300, 300], [0, 600, 600], [300, 300, 300], [300, 300, 300], [300, 300, 300], [300, 500, 300], [300, 300, 300]];
        let mut planned = cur.clone();
        planned[1] = [0, 101, 303];
        let mut ed = [true; 7];
        ed[5] = false;
        fit_to_open_slots(&cur, &mut planned, &mut ed, &[T; 7], false, &flat);
        assert_eq!(planned[1], [0, 600, 600]);
        assert!(ed[1], "slot 1 is open");
    }

    /// Pazartesi 24 Ağu 2026 başlayan hafta, bugün = pazartesi; plan her gün [Chance Creation, Recovery,
    /// Rest] ve ilk gün maçlı plan (500) ile Yok (600) isteği.
    fn locked_week() -> (Vec<[u16; 3]>, Vec<[Option<u16>; 3]>) {
        let mut cur = vec![[300, 300, 300]; 7];
        cur[1] = [600, 600, 600]; // Sal: tamamen kilitli
        cur[2] = [300, 600, 600]; // Çar: kısmen kilitli
        cur[4] = [600, 500, 600]; // Cum: maç
        cur[5] = [402, 600, 600]; // Cmt: seyahat
        let mut codes = vec![[Some(2), Some(301), Some(300)]; 7];
        codes[3] = [Some(600), Some(500), Some(402)]; // Per: plan 600/500/402 isterse yazılmaz
        (cur, codes)
    }

    #[test]
    fn locked_slots_stay_when_setting_is_off() {
        let (cur, codes) = locked_week();
        let (planned, ed) = place_week(day(24), day(24), &cur, &codes, &HashSet::new(), &[T; 7], false, &flat, false);
        assert_eq!(planned[1], [600, 600, 600], "kilitli gün FM'nin");
        assert!(!ed[1]);
        assert_eq!(planned[2][1..], [600, 600]);
        assert!(planned.iter().zip(&cur).all(|(p, c)| (0..3).all(|s| (c[s] == 600) == (p[s] == 600))), "600 ne silinir ne yazılır");
    }

    #[test]
    fn locked_slots_get_planned_codes_when_setting_is_on() {
        let (cur, codes) = locked_week();
        let leave: HashSet<NaiveDate> = [day(30)].into_iter().collect(); // Paz: otomatik koruma bıraktı
        let (planned, ed) = place_week(day(24), day(24), &cur, &codes, &leave, &[T; 7], false, &flat, true);
        assert_eq!(planned[0], cur[0], "bugün yazılmaz");
        assert_eq!(planned[1], [2, 301, 300], "tamamen kilitli gün düzenlenir");
        assert!(ed[1]);
        assert_eq!(planned[2], [2, 301, 300], "kısmen kilitli gün");
        assert_eq!(planned[3], [300, 300, 300], "plan 600/500/402 isterse hiçbiri yazılmaz");
        assert_eq!(planned[4], [600, 500, 600], "maç günü FM'nin");
        assert_eq!(planned[5], [402, 600, 600], "seyahat günü FM'nin");
        assert!(!ed[4] && !ed[5]);
        assert_eq!(planned[6], cur[6], "bırakılan gün");
        assert!(!ed[6]);
        for d in [1, 2, 3] {
            assert!(planned[d].iter().all(|c| !matches!(c, 500 | 402 | 600)), "gün {d}: 600/500/402 yazılmaz");
        }
    }

    #[test]
    fn fully_locked_day_is_not_editable() {
        let cur = vec![[600, 600, 600]; 7];
        let mut planned = vec![[1, 2, 3]; 7];
        let mut ed = [true; 7];
        fit_to_open_slots(&cur, &mut planned, &mut ed, &[T; 7], false, &flat);
        assert_eq!(ed, [false; 7]);
        assert!(planned.iter().all(|d| *d == [600, 600, 600]));
    }

    #[test]
    fn displaced_session_moves_to_open_rest_slot() {
        let mut cur = vec![[300, 300, 300]; 7];
        cur[1] = [600, 600, 600];
        let mut planned = cur.clone();
        planned[1] = [2, 600, 600]; // Chance Creation op een dicht vak
        planned[2] = [1, 300, 300]; // pre-match dag: niet vullen
        planned[3] = [0, 300, 300];
        let mut ed = [true; 7];
        let mut roles = [T; 7];
        roles[2] = DayRole::PreMatch;
        fit_to_open_slots(&cur, &mut planned, &mut ed, &roles, false, &flat);
        assert_eq!(planned[1], [600, 600, 600]);
        assert_eq!(planned[2], [1, 300, 300]);
        assert_eq!(planned[0], [2, 300, 300], "eerste open trainingsdag met Rest");
        assert!(!ed[1]);
    }

    #[test]
    fn no_duplicate_session_on_one_day() {
        let mut cur = vec![[600, 600, 600]; 7];
        cur[3] = [300, 300, 300];
        let mut planned = cur.clone();
        planned[0] = [4, 600, 600];
        planned[1] = [4, 600, 600];
        planned[3] = [4, 300, 300];
        let mut ed = [true; 7];
        fit_to_open_slots(&cur, &mut planned, &mut ed, &[T; 7], false, &flat);
        assert_eq!(planned[3], [4, 300, 300], "LoE staat er al: niet nog eens");
        assert!(ed[3] && !ed[0]);
    }

    #[test]
    fn pro_club_without_600_is_unchanged() {
        let cur = vec![[300, 300, 300], [0, 101, 300], [300, 500, 300], [301, 300, 300], [3, 4, 300], [100, 300, 300], [300, 500, 300]];
        let mut planned = cur.clone();
        planned[1] = [5, 6, 300];
        planned[3] = [301, 300, 300];
        let before = planned.clone();
        let mut ed = [true; 7];
        ed[2] = false;
        ed[6] = false;
        let roles = [T, T, DayRole::Match, DayRole::PostMatch, T, DayRole::PreMatch, DayRole::Match];
        fit_to_open_slots(&cur, &mut planned, &mut ed, &roles, false, &flat);
        assert_eq!(planned, before);
        assert_eq!(ed, [true, true, false, true, true, true, false]);
    }

    #[test]
    fn important_session_replaces_less_important_when_full() {
        // Pzt kilitli, Sal tek antrenman günü ve dolu: taktik seans (öncelikli) gelişim seansını iter
        let mut cur = vec![[300, 300, 300]; 7];
        cur[0] = [600, 600, 600];
        let mut planned = cur.clone();
        planned[0] = [2, 101, 600];
        planned[1] = [0, 200, 230];
        let mut ed = [true; 7];
        let mut roles = [DayRole::Recovery; 7];
        roles[0] = T;
        roles[1] = T;
        fit_to_open_slots(&cur, &mut planned, &mut ed, &roles, false, &flat);
        assert_eq!(planned[0], [600, 600, 600]);
        assert!(planned[1].contains(&0) && planned[1].contains(&2), "{:?}", planned[1]);
        assert!(planned[1].contains(&101), "maç hazırlığı gelişimden önemli: {:?}", planned[1]);
        assert!(planned.iter().skip(2).all(|d| *d == [300, 300, 300]), "toparlanma günleri korunur");
    }

    #[test]
    fn weakest_area_wins_the_last_open_slot() {
        let mut cur = vec![[300, 300, 300]; 7];
        cur[0] = [600, 600, 600];
        let mut planned = cur.clone();
        planned[0] = [0, 2, 600]; // Passing Style, Chance Creation
        let mut ed = [true; 7];
        let mut roles = [DayRole::Recovery; 7];
        roles[0] = T;
        roles[1] = T;
        planned[1] = [5, 6, 300]; // tek boş slot
        let mut eff = Effectiveness::default();
        eff.set(model::Factor::PassingStyle, 90.0);
        eff.set(model::Factor::ChanceCreation, 20.0);
        let settings = PlannerSettings::default();
        let rank = |c: u16| session_rank(c, &eff, &settings);
        fit_to_open_slots(&cur, &mut planned, &mut ed, &roles, false, &rank);
        assert!(planned[1].contains(&2), "zayıf alan (CC) yer alır: {:?}", planned[1]);
    }

    #[test]
    fn missing_area_is_preferred_over_repeating_one() {
        // LoE (4) açık Çar'da zaten var; kilitli Pzt'den önce LoE, sonra IPS (3) düşer (aynı kademe, aynı
        // öncelik). Tek boş slot Per'de: haftada olmayan IPS alır, LoE ikinci kez girmez.
        let mut cur = vec![[300, 300, 300]; 7];
        cur[0] = [600, 600, 600];
        let mut planned = cur.clone();
        planned[0] = [4, 3, 600];
        planned[2] = [4, 5, 6];
        planned[3] = [1, 2, 300];
        let mut ed = [true; 7];
        let mut roles = [DayRole::Recovery; 7];
        roles[2] = T;
        roles[3] = T;
        let same = |c: u16| if c <= 7 { (0u8, 0.0f32) } else { flat(c) };
        fit_to_open_slots(&cur, &mut planned, &mut ed, &roles, false, &same);
        assert_eq!(planned[3], [1, 2, 3], "IPS boş slota: {planned:?}");
        let all: Vec<u16> = planned.iter().flatten().copied().collect();
        assert_eq!(all.iter().filter(|c| **c == 4).count(), 1, "LoE tekrarlanmaz: {planned:?}");
    }

    #[test]
    fn live_case_24_aug_does_not_repeat_loe() {
        // Salı [2,1,400], Perşembe [6,5,4] açık; kilitli günlerden 4,7,0,3 düşer (eşit öncelik)
        let mut cur = vec![[300, 300, 300]; 7];
        cur[0] = [600, 600, 600];
        cur[1] = [600, 600, 600];
        let mut planned = cur.clone();
        planned[0] = [4, 7, 0];
        planned[1] = [3, 600, 600];
        planned[2] = [2, 1, 400];
        planned[4] = [6, 5, 4];
        let mut ed = [true; 7];
        let mut roles = [DayRole::Recovery; 7];
        roles[2] = T;
        roles[4] = T;
        let rank = |c: u16| match c {
            4 | 7 | 0 | 3 => (0u8, -277.7f32),
            2 | 1 => (0, -400.0),
            0..=7 => (0, 0.0),
            _ => flat(c),
        };
        fit_to_open_slots(&cur, &mut planned, &mut ed, &roles, false, &rank);
        let all: Vec<u16> = planned.iter().flatten().copied().collect();
        assert_eq!(all.iter().filter(|c| **c == 4).count(), 1, "{planned:?}");
        for c in [7, 0, 3] {
            assert!(all.contains(&c), "{c} eksik: {planned:?}");
        }
    }

    #[test]
    fn last_conditioning_session_is_never_replaced() {
        // tek açık antrenman günü dolu: Light Conditioning (302) kalmalı, Pressing Trap (6) onun yerine geçmemeli
        let mut cur = vec![[300, 300, 300]; 7];
        cur[0] = [600, 600, 600];
        let mut planned = cur.clone();
        planned[0] = [6, 600, 600];
        planned[1] = [0, 302, 200];
        let mut ed = [true; 7];
        let mut roles = [DayRole::Recovery; 7];
        roles[0] = T;
        roles[1] = T;
        fit_to_open_slots(&cur, &mut planned, &mut ed, &roles, false, &flat);
        assert!(planned[1].contains(&302), "kondisyon korunur: {:?}", planned[1]);
        assert!(planned[1].contains(&6), "PT gelişimin yerine: {:?}", planned[1]);
        assert!(!planned[1].contains(&200));
    }

    #[test]
    fn conditioning_on_locked_day_is_placed_first() {
        // kondisyon kilitli slota düşmüş; tek boş Rest slotuna taktik değil kondisyon girer
        let mut cur = vec![[300, 300, 300]; 7];
        cur[0] = [600, 600, 600];
        let mut planned = cur.clone();
        planned[0] = [5, 302, 600]; // PI daha önemli ama kondisyon tabanı önce
        planned[1] = [0, 1, 300];
        let mut ed = [true; 7];
        let mut roles = [DayRole::Recovery; 7];
        roles[1] = T;
        fit_to_open_slots(&cur, &mut planned, &mut ed, &roles, false, &flat);
        assert!(planned[1].contains(&302), "{:?}", planned[1]);
        assert!(!planned[1].contains(&5));
    }

    #[test]
    fn no_conditioning_floor_without_planned_conditioning() {
        let mut cur = vec![[300, 300, 300]; 7];
        cur[0] = [600, 600, 600];
        let mut planned = cur.clone();
        planned[0] = [5, 600, 600];
        planned[1] = [0, 300, 300];
        let mut ed = [true; 7];
        let mut roles = [DayRole::Recovery; 7];
        roles[1] = T;
        fit_to_open_slots(&cur, &mut planned, &mut ed, &roles, false, &flat);
        assert!(planned[1].contains(&5));
    }

    #[test]
    fn area_counts_from_final_codes() {
        let planned = vec![[0, 0, 600], [2, 101, 300], [600, 600, 600]];
        let c = area_counts(&planned);
        assert!(c.contains(&(model::Factor::PassingStyle, 2)));
        assert!(c.contains(&(model::Factor::ChanceCreation, 1)));
        assert_eq!(c.len(), 2);
    }

    #[test]
    fn classify_week_kind_detects_holiday_transition_and_summer_leagues() {
        let aug_early = NaiveDate::from_ymd_opt(2027, 8, 2).unwrap();
        assert_eq!(
            classify_week_kind(aug_early, 1, "Pre-Season - Balanced", Some(4), true),
            WeekKind::PreSeasonMid
        );
        assert_eq!(
            classify_week_kind(NaiveDate::from_ymd_opt(2027, 7, 5).unwrap(), 1, "", Some(1), true),
            WeekKind::PreSeasonEarly
        );
        // Yaz liginde tatil Ocak'taysa Temmuz ayında 20+ hafta sonra sezon devam eder: Sezon Öncesi sayılmaz
        assert_eq!(
            classify_week_kind(NaiveDate::from_ymd_opt(2027, 7, 12).unwrap(), 1, "Balanced", Some(22), true),
            WeekKind::Season
        );
        // Takvimde hiç tatil yoksa Avrupa varsayılanı Temmuz sonunu geç sezon öncesi sayar
        assert_eq!(
            classify_week_kind(NaiveDate::from_ymd_opt(2027, 7, 26).unwrap(), 1, "", None, false),
            WeekKind::PreSeasonLate
        );
        assert!(is_rest_week("Full Week of Rest", &[]));
        assert!(is_rest_week("", &[[300, 300, 300]; 7]));
    }
    fn wk(start: NaiveDate, days: [[u16; 3]; 7], name: &str) -> NamedWeek {
        let cur = days.to_vec();
        let rest = is_rest_week(name, &cur);
        (start, cur, name.to_string(), rest)
    }

    #[test]
    fn fixture_calendar_marks_matches_rest_and_skips_past() {
        let d = |m, day| NaiveDate::from_ymd_opt(2027, m, day).unwrap();
        let train = [1u16, 200, 300];
        let mut w1 = [train; 7];
        w1[5] = [0, 500, 0]; // geçmiş hafta, cumartesi maç
        let mut w2 = [train; 7];
        w2[2] = [0, 500, 0]; // bu hafta: çarşamba ve cumartesi maç
        w2[5] = [500, 0, 0];
        w2[4] = [402, 0, 0]; // yolculuk maç değildir
        let w3 = [[300, 300, 300]; 7]; // dinlenme haftası
        let mut w4 = [train; 7];
        w4[6] = [0, 0, 500];
        let weeks = vec![
            wk(d(9, 6), w1, "Balanced"),
            wk(d(9, 13), w2, "Balanced"),
            wk(d(9, 20), w3, "Full Week of Rest"),
            wk(d(9, 27), w4, "Balanced"),
        ];
        // bugün = 15 Eylül (çarşamba): ilk hafta geçmişte
        let cal = fixture_calendar(d(9, 15), &weeks);
        assert_eq!(cal.len(), 3);
        assert_eq!(cal[0].start, d(9, 13));
        assert_eq!(cal[0].matches, [false, false, true, false, false, true, false]);
        assert_eq!(cal[0].kind, WeekKind::Season);
        assert_eq!(cal[1].kind, WeekKind::OffSeason);
        assert_eq!(cal[1].matches, [false; 7]);
        assert_eq!(cal[2].matches, [false, false, false, false, false, false, true]);
        // pazar günü hafta hâlâ bugünün haftası
        assert_eq!(fixture_calendar(d(9, 19), &weeks)[0].start, d(9, 13));
        assert_eq!(fixture_calendar(d(9, 20), &weeks)[0].start, d(9, 20));
    }

    #[test]
    fn fixture_calendar_counts_weeks_since_holiday() {
        let d = |m, day| NaiveDate::from_ymd_opt(2027, m, day).unwrap();
        let rest = [[300, 300, 300]; 7];
        let train = [[1u16, 200, 300]; 7];
        let weeks = vec![wk(d(6, 21), rest, "Full Week of Rest"), wk(d(6, 28), train, ""), wk(d(7, 5), train, "")];
        let cal = fixture_calendar(d(6, 29), &weeks);
        assert_eq!(cal.iter().map(|w| w.kind).collect::<Vec<_>>(), vec![WeekKind::PreSeasonEarly, WeekKind::PreSeasonEarly]);
    }
}
