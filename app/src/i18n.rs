//! Nederlands / English / Türkçe / Deutsch / Français / Italiano / Español.
//! Teksten staan naast elkaar in de code: `t!("Nederlands", "English")`
//! (veya 3 argümanlı `t!("Nederlands", "English", "Türkçe")`).

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lang {
    Nl,
    En,
    Tr,
    Fr,
    It,
    Es,
    De,
}

#[cfg(not(test))]
static LANG: AtomicU8 = AtomicU8::new(1);

// Testlerde dil iş parçacığına özel: Rust her testi ayrı bir iş parçacığında çalıştırır; ortak bir dil
// değişkeni, `i18n::set(Lang::Tr)` yapan bir testin paralel çalışan başka bir testin `t!` sonucunu
// değiştirmesine yol açıyordu (ara sıra "ST" ≠ "SNT" ile düşen test).
#[cfg(test)]
thread_local! {
    static LANG_T: AtomicU8 = const { AtomicU8::new(1) };
}

fn store(v: u8) {
    #[cfg(not(test))]
    LANG.store(v, Ordering::Relaxed);
    #[cfg(test)]
    LANG_T.with(|l| l.store(v, Ordering::Relaxed));
}

fn load() -> u8 {
    #[cfg(not(test))]
    return LANG.load(Ordering::Relaxed);
    #[cfg(test)]
    LANG_T.with(|l| l.load(Ordering::Relaxed))
}

pub fn set(l: Lang) {
    let v = match l {
        Lang::Nl => 0,
        Lang::En => 1,
        Lang::Tr => 2,
        Lang::Fr => 3,
        Lang::It => 4,
        Lang::Es => 5,
        Lang::De => 6,
    };
    store(v);
}

pub fn get() -> Lang {
    match load() {
        0 => Lang::Nl,
        2 => Lang::Tr,
        3 => Lang::Fr,
        4 => Lang::It,
        5 => Lang::Es,
        6 => Lang::De,
        _ => Lang::En,
    }
}

pub fn code(l: Lang) -> &'static str {
    match l {
        Lang::Nl => "nl",
        Lang::En => "en",
        Lang::Tr => "tr",
        Lang::Fr => "fr",
        Lang::It => "it",
        Lang::Es => "es",
        Lang::De => "de",
    }
}

pub fn is_tr() -> bool {
    get() == Lang::Tr
}

/// Sistem dil kodunu uygulama diline eşler; desteklenmiyorsa İngilizce döner.
pub fn from_locale(locale: Option<&str>) -> Lang {
    let Some(raw) = locale else {
        return Lang::En;
    };
    let primary = raw
        .trim()
        .split(['-', '_', '.'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match primary.as_str() {
        "tr" => Lang::Tr,
        "nl" => Lang::Nl,
        "de" => Lang::De,
        "fr" => Lang::Fr,
        "it" => Lang::It,
        "es" => Lang::Es,
        "en" => Lang::En,
        _ => Lang::En,
    }
}

/// Sistem dilini algılar: TR / NL / DE / FR / IT / ES, diğer -> EN.
pub fn detect() -> Lang {
    from_locale(sys_locale::get_locale().as_deref())
}

pub trait Translatable {
    fn translate(self, lang: Lang) -> Self;
}

impl Translatable for &'static str {
    fn translate(self, lang: Lang) -> Self {
        match lang {
            Lang::Tr => crate::i18n_tr::translate_static(self),
            Lang::De => crate::i18n_de::translate_static(self),
            Lang::Fr => crate::i18n_fr::translate_static(self),
            Lang::It => crate::i18n_it::translate_static(self),
            Lang::Es => crate::i18n_es::translate_static(self),
            _ => self,
        }
    }
}

impl Translatable for String {
    fn translate(self, lang: Lang) -> Self {
        match lang {
            Lang::Tr => crate::i18n_tr::translate_dynamic(self),
            Lang::De => crate::i18n_de::translate_dynamic(self),
            Lang::Fr => crate::i18n_fr::translate_dynamic(self),
            Lang::It => crate::i18n_it::translate_dynamic(self),
            Lang::Es => crate::i18n_es::translate_dynamic(self),
            _ => self,
        }
    }
}

/// Seçili dile göre metni döner; `&'static str` ve `String` için çalışır.
#[macro_export]
macro_rules! t {
    ($nl:expr, $en:expr $(,)?) => {
        match $crate::i18n::get() {
            $crate::i18n::Lang::Nl => $nl,
            $crate::i18n::Lang::En => $en,
            other => $crate::i18n::Translatable::translate($en, other),
        }
    };
    ($nl:expr, $en:expr, $tr:expr $(,)?) => {
        match $crate::i18n::get() {
            $crate::i18n::Lang::Nl => $nl,
            $crate::i18n::Lang::En => $en,
            $crate::i18n::Lang::Tr => $tr,
            other => $crate::i18n::Translatable::translate($en, other),
        }
    };
}

/// Sayıya göre tekil/çoğul biçim (NL/EN; Türkçede sayıdan sonra isim tekil kalır).
pub fn plural<'a>(n: usize, one: &'a str, many: &'a str) -> &'a str {
    if n == 1 { one } else { many }
}

/// İngilizce tekil/çoğul biçimleri DE/FR/IT/ES tablolarının anahtar biçimine çevirir
/// ("1 match" / "2 matches" → "… match(es)", "1 day restored" → "1 days restored").
pub fn plural_key(en: String) -> String {
    const RULES: [(&str, &str); 7] = [
        (" matches this week", " match(es) this week"),
        (" matches", " match(es)"),
        (" match", " match(es)"),
        (" day differs from your plan", " days differ from your plan"),
        (" day restored", " days restored"),
        (" day written into FM.", " days written into FM."),
        (" day put back on plan (FM had re-planned the week).", " days put back on plan (FM had re-planned the week)."),
    ];
    for (from, to) in RULES {
        if let Some(head) = en.strip_suffix(from)
            && head.ends_with(|c: char| c.is_ascii_digit())
        {
            return format!("{head}{to}");
        }
    }
    en
}

/// Kısa ay adları.
pub fn month_short(m: u32) -> &'static str {
    const NL: [&str; 12] = ["jan", "feb", "mrt", "apr", "mei", "jun", "jul", "aug", "sep", "okt", "nov", "dec"];
    const EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    const TR: [&str; 12] = ["Oca", "Şub", "Mar", "Nis", "May", "Haz", "Tem", "Ağu", "Eyl", "Eki", "Kas", "Ara"];
    const DE: [&str; 12] = ["Jan", "Feb", "Mär", "Apr", "Mai", "Jun", "Jul", "Aug", "Sep", "Okt", "Nov", "Dez"];
    const FR: [&str; 12] = ["jan", "fév", "mar", "avr", "mai", "juin", "juil", "aoû", "sep", "oct", "nov", "déc"];
    const IT: [&str; 12] = ["gen", "feb", "mar", "apr", "mag", "giu", "lug", "ago", "set", "ott", "nov", "dic"];
    const ES: [&str; 12] = ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic"];
    let i = (m.clamp(1, 12) - 1) as usize;
    match get() {
        Lang::Nl => NL[i],
        Lang::En => EN[i],
        Lang::Tr => TR[i],
        Lang::De => DE[i],
        Lang::Fr => FR[i],
        Lang::It => IT[i],
        Lang::Es => ES[i],
    }
}

pub fn weekday_short(i: usize) -> &'static str {
    const NL: [&str; 7] = ["ma", "di", "wo", "do", "vr", "za", "zo"];
    const EN: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    const TR: [&str; 7] = ["Pzt", "Sal", "Çar", "Per", "Cum", "Cmt", "Paz"];
    const DE: [&str; 7] = ["Mo", "Di", "Mi", "Do", "Fr", "Sa", "So"];
    const FR: [&str; 7] = ["Lun", "Mar", "Mer", "Jeu", "Ven", "Sam", "Dim"];
    const IT: [&str; 7] = ["Lun", "Mar", "Mer", "Gio", "Ven", "Sab", "Dom"];
    const ES: [&str; 7] = ["Lun", "Mar", "Mié", "Jue", "Vie", "Sáb", "Dom"];
    match get() {
        Lang::Nl => NL[i % 7],
        Lang::En => EN[i % 7],
        Lang::Tr => TR[i % 7],
        Lang::De => DE[i % 7],
        Lang::Fr => FR[i % 7],
        Lang::It => IT[i % 7],
        Lang::Es => ES[i % 7],
    }
}

pub fn date(d: chrono::NaiveDate) -> String {
    use chrono::Datelike;
    if get() != Lang::En {
        format!("{} {} {}", d.day(), month_short(d.month()), d.year())
    } else {
        format!("{} {} {}", month_short(d.month()), d.day(), d.year())
    }
}

pub fn date_short(d: chrono::NaiveDate) -> String {
    use chrono::Datelike;
    if get() != Lang::En {
        format!("{} {}", d.day(), month_short(d.month()))
    } else {
        format!("{} {}", month_short(d.month()), d.day())
    }
}

/// "Son okuma" zamanı: bugünse yalnızca "21:39", değilse "29 Kas 21:39".
pub fn read_time(at: chrono::NaiveDateTime, now: chrono::NaiveDateTime) -> String {
    let hm = at.format("%H:%M");
    if at.date() == now.date() {
        hm.to_string()
    } else {
        format!("{} {hm}", date_short(at.date()))
    }
}

/// Kaynak metninin sonundaki okuma zamanı ("29-11 21:39" ya da "29-11-2026 21:39", ardından
/// isteğe bağlı " *"). Yıl yoksa: `now`'ın yılı; gelecekte kalırsa bir önceki yıl.
/// Dönüş: zamanın metindeki başlangıcı ve zamanın kendisi.
pub fn parse_read_time(source: &str, now: chrono::NaiveDateTime) -> Option<(usize, chrono::NaiveDateTime)> {
    use chrono::{Datelike, NaiveDate, NaiveTime};
    let core = source.trim_end().trim_end_matches('*').trim_end();
    let (head, time_s) = core.rsplit_once(' ')?;
    let date_s = head.rsplit(' ').next()?;
    let start = head.len() - date_s.len();
    let time = NaiveTime::parse_from_str(time_s, "%H:%M").ok()?;
    let mut parts = date_s.split('-');
    let d: u32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let explicit_year: Option<i32> = match parts.next() {
        Some(y) => Some(y.parse().ok()?),
        None => None,
    };
    if parts.next().is_some() {
        return None;
    }
    let at = match explicit_year {
        Some(y) => NaiveDate::from_ymd_opt(y, m, d)?.and_time(time),
        None => {
            let this = NaiveDate::from_ymd_opt(now.year(), m, d).map(|x| x.and_time(time));
            match this {
                Some(t) if t <= now + chrono::Duration::days(1) => t,
                _ => NaiveDate::from_ymd_opt(now.year() - 1, m, d)?.and_time(time),
            }
        }
    };
    Some((start, at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_time_today_other_day_and_year_boundary() {
        use chrono::NaiveDate;
        set(Lang::Tr);
        let now = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap().and_hms_opt(10, 0, 0).unwrap();
        let (i, at) = parse_read_time("FM27 · 01-12 09:15", now).unwrap();
        assert_eq!(&"FM27 · 01-12 09:15"[i..], "01-12 09:15");
        assert_eq!(read_time(at, now), "09:15");
        let (_, at) = parse_read_time("FM27 · 29-11 21:39 *", now).unwrap();
        assert_eq!(read_time(at, now), "29 Kas 21:39");
        set(Lang::En);
        assert_eq!(read_time(at, now), "Nov 29 21:39");
        // yıl sınırı: 1 Ocak'ta 31-12 okuması geçen yıla aittir
        let jan = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap().and_hms_opt(8, 0, 0).unwrap();
        let (_, at) = parse_read_time("FM27 · 31-12 23:50", jan).unwrap();
        assert_eq!(at.date(), NaiveDate::from_ymd_opt(2026, 12, 31).unwrap());
        set(Lang::Tr);
        assert_eq!(read_time(at, jan), "31 Ara 23:50");
        let (_, at) = parse_read_time("FM27 · 31-12-2026 23:50", jan).unwrap();
        assert_eq!(read_time(at, jan), "31 Ara 23:50");
        assert!(parse_read_time("FM27 BepInEx", now).is_none());
        assert!(parse_read_time("Demo", now).is_none());
    }

    #[test]
    fn plural_forms_map_to_table_keys() {
        assert_eq!(plural(1, "match", "matches"), "match");
        assert_eq!(plural(3, "match", "matches"), "matches");
        assert_eq!(plural_key("1 match".into()), "1 match(es)");
        assert_eq!(plural_key("2 matches".into()), "2 match(es)");
        assert_eq!(plural_key("1 day differs from your plan".into()), "1 days differ from your plan");
        assert_eq!(plural_key("Week of 9 Aug: 1 day written into FM.".into()), "Week of 9 Aug: 1 days written into FM.");
        // sayı olmayan metin değişmez
        assert_eq!(plural_key("Rematch".into()), "Rematch");
        // DE tablosu yeni İngilizce biçimleri de çevirir
        assert_eq!(crate::i18n_de::translate_dynamic("2 matches".into()), "2 Spiel(e)");
    }

    #[test]
    fn from_locale_maps_supported_languages_and_defaults_to_english() {
        assert_eq!(from_locale(Some("de-DE")), Lang::De);
        assert_eq!(from_locale(Some("de_AT.UTF-8")), Lang::De);
        assert_eq!(from_locale(Some("de-CH")), Lang::De);
        assert_eq!(from_locale(Some("tr-TR")), Lang::Tr);
        assert_eq!(from_locale(Some("nl-NL")), Lang::Nl);
        assert_eq!(from_locale(Some("nl-BE")), Lang::Nl);
        assert_eq!(from_locale(Some("fr-FR")), Lang::Fr);
        assert_eq!(from_locale(Some("it-IT")), Lang::It);
        assert_eq!(from_locale(Some("es-ES")), Lang::Es);
        assert_eq!(from_locale(Some("en-GB")), Lang::En);
        assert_eq!(from_locale(Some("ja-JP")), Lang::En);
        assert_eq!(from_locale(Some("pl-PL")), Lang::En);
        assert_eq!(from_locale(Some("")), Lang::En);
        assert_eq!(from_locale(None), Lang::En);

        assert_eq!(code(Lang::De), "de");
        assert_eq!(code(Lang::Tr), "tr");
        assert_eq!(code(Lang::En), "en");
    }
}
