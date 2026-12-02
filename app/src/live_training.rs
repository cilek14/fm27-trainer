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

/// Plant de komende weken; schrijft ze naar FM als `write`. Met `skip` worden weken die
/// al eerder ingepland zijn overgeslagen (automatische modus).
///
/// Elke week wordt gepland met een geschatte stand van de Tactical Areas: na elke week telt de app de
/// geplande sessies op (en een beetje verval voor wat niet getraind is), zodat de focus over de weken
/// meeschuift in plaats van elke week dezelfde drie gebieden te trainen. Rustweken ("Full Week of
/// Rest") blijven van FM.
pub fn run(eff: &Effectiveness, settings: &PlannerSettings, write: bool, skip: &HashSet<NaiveDate>) -> Result<Outcome> {
    let data = agent::request(json!({"cmd": "training_weeks"})).with_context(|| crate::t!("trainingskalender", "training calendar", "antrenman takvimi"))?;
    let today = fm_date(&data["today"]).with_context(|| crate::t!("speldatum", "game date", "oyun tarihi"))?;
    let raw_weeks: Vec<(NaiveDate, Vec<[u16; 3]>, String)> = data["weeks"]
        .as_array()
        .with_context(|| crate::t!("weken", "weeks", "haftalar"))?
        .iter()
        .filter_map(|w| Some((fm_date(&w["start"])?, codes(&w["days"]), w["addr"].as_str().unwrap_or("").to_string())))
        .filter(|(_, d, _)| d.len() == 7)
        .collect();

    let enriched: Vec<(NaiveDate, Vec<[u16; 3]>, String, bool)> = raw_weeks
        .into_iter()
        .map(|(start, cur, addr)| {
            let name = week_name(&addr).unwrap_or_default();
            let rest = is_rest_week(&name, &cur);
            (start, cur, name, rest)
        })
        .collect();
    let has_holiday_in_cal = enriched.iter().any(|(_, _, _, rest)| *rest);

    let mut out = Outcome { today: Some(today), ..Default::default() };
    let mut proj = eff.clone();
    let mut last_holiday_idx: Option<usize> = None;
    let mut upcoming_no: u32 = 0;

    for (i, (start, cur, name, rest)) in enriched.iter().enumerate() {
        if *rest {
            last_holiday_idx = Some(i);
        }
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
        let weeks_since_holiday = last_holiday_idx.map(|h| i - h);
        let mut matches = [false; 7];
        for d in 0..7 {
            matches[d] = cur[d].contains(&500);
        }
        let prev_sun = i > 0 && enriched[i - 1].1[6].contains(&500);
        let next_mon = enriched.get(i + 1).is_some_and(|w| w.1[0].contains(&500));
        let match_count = matches.iter().filter(|m| **m).count();
        let kind = classify_week_kind(*start, match_count, name, weeks_since_holiday, has_holiday_in_cal);
        let cw = CalendarWeek { start: *start, kind, matches, note: String::new() };
        let plan = planner::plan_week(&cw, prev_sun, next_mon, &proj, settings, upcoming_no);
        // geschatte vooruitgang: de volgende week mikt op wat dan het zwakst is
        for f in crate::model::Factor::TACTICAL_AREAS {
            let n = plan.targets.iter().find(|(x, _)| *x == f).map(|(_, n)| *n).unwrap_or(0);
            let mut v = proj.get(f);
            for _ in 0..n {
                v += settings.gain_per_session * (1.0 - v / 105.0).max(0.0);
            }
            if n == 0 {
                v -= settings.decay_per_week;
            }
            proj.set(f, v);
        }

        let mut planned = cur.clone();
        let mut editable = [false; 7];
        for d in 0..7 {
            let date = *start + Duration::days(d as i64);
            // een code die de app niet kent (leeg vak, nieuw soort dag) laat de module ook ongemoeid
            editable[d] = date > today && !is_match_or_travel(&cur[d]) && cur[d].iter().all(|c| *c <= 600);
            if !editable[d] {
                continue;
            }
            for s in 0..3 {
                if let Some(code) = model::session_code(&plan.days[d].slots[s]) {
                    if !matches!(code, 500 | 402 | 600) {
                        planned[d][s] = code;
                    }
                }
            }
        }
        // FM'nin kilitli "Yok" slotları (600) FM'de kalır; oraya planlanan seanslar açık Rest slotlarına
        let roles: Vec<planner::DayRole> = plan.days.iter().map(|d| d.role).collect();
        fit_to_open_slots(cur, &mut planned, &mut editable, &roles);
        let mut written = 0;
        if write && !skip.contains(start) && planned != *cur {
            let req = json!({
                "cmd": "set_week",
                "start": {"year": start.year(), "doy": start.ordinal()},
                "days": planned,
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

/// Yarı profesyonel kulüplerde FM bazı slotları "Yok" (kod 600, Not Available) olarak kilitler: kullanıcı
/// değiştiremez, FM yazılanı geri alır. Bu slotlar plan sonrası yine 600 olur; üç slotu da 600 olan gün
/// düzenlenemez (FM'nin günü). Kilitli slota planlanmış antrenman seansları (dinlenme/toparlanma değil)
/// plan sırasıyla, aynı haftanın açık ve düzenlenebilir bir antrenman gününde (`DayRole::Training`)
/// planın Rest (300) bıraktığı slota taşınır: aynı günde iki kez değil, `max_per_week` aşılmadan. Yer
/// yoksa seans düşer.
pub(crate) fn fit_to_open_slots(cur: &[[u16; 3]], planned: &mut [[u16; 3]], editable: &mut [bool; 7], roles: &[planner::DayRole]) {
    let is_training = |c: u16| !matches!(c, 300 | 301 | 320 | 321 | 402 | 500 | 600);
    let mut displaced = Vec::new();
    for d in 0..7.min(cur.len()).min(planned.len()) {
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
    let max_per_week = |c: u16| -> usize {
        model::session_by_code(c)
            .and_then(|n| model::SESSIONS.iter().find(|s| s.name == n))
            .map_or(usize::MAX, |s| s.max_per_week.max(0) as usize)
    };
    for code in displaced {
        let used = planned.iter().flatten().filter(|c| **c == code).count();
        if used >= max_per_week(code) {
            continue;
        }
        let spot = (0..7.min(planned.len())).find_map(|d| {
            if !editable[d] || roles.get(d) != Some(&planner::DayRole::Training) || planned[d].contains(&code) {
                return None;
            }
            (0..3).find(|&s| cur[d][s] != 600 && planned[d][s] == 300).map(|s| (d, s))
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

    #[test]
    fn locked_600_slots_stay_600() {
        let cur = vec![[300, 300, 300], [0, 600, 600], [300, 300, 300], [300, 300, 300], [300, 300, 300], [300, 500, 300], [300, 300, 300]];
        let mut planned = cur.clone();
        planned[1] = [0, 101, 303];
        let mut ed = [true; 7];
        ed[5] = false;
        fit_to_open_slots(&cur, &mut planned, &mut ed, &[T; 7]);
        assert_eq!(planned[1], [0, 600, 600]);
        assert!(ed[1], "slot 1 is open");
    }

    #[test]
    fn fully_locked_day_is_not_editable() {
        let cur = vec![[600, 600, 600]; 7];
        let mut planned = vec![[1, 2, 3]; 7];
        let mut ed = [true; 7];
        fit_to_open_slots(&cur, &mut planned, &mut ed, &[T; 7]);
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
        fit_to_open_slots(&cur, &mut planned, &mut ed, &roles);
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
        fit_to_open_slots(&cur, &mut planned, &mut ed, &[T; 7]);
        assert_eq!(planned[3], [4, 300, 300], "LoE staat er al: niet nog eens");
        assert!(ed[3] && !ed[0]);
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
}
