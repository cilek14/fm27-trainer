#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod agent;
mod bridge_install;
mod export;
mod gui;
mod history;
mod home;
mod i18n;
mod i18n_de;
mod i18n_es;
mod i18n_fr;
mod i18n_it;
mod i18n_tr;
mod individual;
mod labels;
mod live;
mod live_training;
mod model;
mod planner;
mod tactics;
mod theme;
mod updater;
mod vision;

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

use model::Effectiveness;

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_else(|_| ".".into()))
}

/// Instellingen en de socket van de module.
/// Linux: `$XDG_DATA_HOME/FM27 Trainer` (yoksa `~/.local/share/FM27 Trainer`). Klasörde ayarlardan çok durum
/// verisi var (geçmiş, takvimler, ekran görüntüleri, güncelleme indirmeleri, günlükler); Windows'ta `%APPDATA%`,
/// macOS'ta `Application Support` karşılığı XDG veri klasörüdür.
fn data_dir() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(std::env::var("APPDATA").unwrap_or_else(|_| ".".into())).join("FM27 Trainer")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/FM27 Trainer")
    } else {
        xdg_data_home(std::env::var_os("XDG_DATA_HOME"), &home()).join("FM27 Trainer")
    }
}

/// XDG Base Directory: `XDG_DATA_HOME` yalnızca mutlak bir yolsa geçerli, yoksa `~/.local/share`.
fn xdg_data_home(var: Option<std::ffi::OsString>, home: &Path) -> PathBuf {
    match var.map(PathBuf::from) {
        Some(p) if p.is_absolute() => p,
        _ => home.join(".local/share"),
    }
}

pub(crate) fn effectiveness_file_for(team: Option<usize>) -> PathBuf {
    match team {
        None => data_dir().join("effectiveness.json"),
        Some(i) => data_dir().join(format!("effectiveness_team_{i}.json")),
    }
}

fn effectiveness_file() -> PathBuf {
    effectiveness_file_for(None)
}

pub(crate) fn load_effectiveness_for(team: Option<usize>) -> Option<Effectiveness> {
    let s = std::fs::read_to_string(effectiveness_file_for(team)).ok()?;
    serde_json::from_str(&s).ok()
}

fn load_effectiveness() -> Option<Effectiveness> {
    load_effectiveness_for(None)
}

pub(crate) fn save_effectiveness_for(team: Option<usize>, e: &Effectiveness) -> Result<()> {
    std::fs::create_dir_all(data_dir())?;
    std::fs::write(effectiveness_file_for(team), serde_json::to_string_pretty(e)?)?;
    Ok(())
}

fn save_effectiveness(e: &Effectiveness) -> Result<()> {
    save_effectiveness_for(None, e)
}

fn print_analysis(a: &vision::Analysis) {
    for g in &a.gauges {
        let doubt = if g.doubt { format!("  ?? vulling {:.0} % past niet bij tint {:.0}°", g.fill * 100.0, g.hue) } else { String::new() };
        println!("{:<36} {:>5.1}  ({}){doubt}", g.factor.label(), g.score, model::level_name(g.score));
    }
    for (c, v) in &a.components {
        println!("[{}] {:.1}", c.label(), v);
    }
    if !a.missing.is_empty() {
        println!("niet gevonden: {:?}", a.missing);
    }
    if !a.lang.starts_with("english") {
        println!("FM-taal: {} (OCR {})", a.lang, a.ocr);
    }
}

fn cli(args: &[String]) -> Result<bool> {
    match args.get(1).map(String::as_str) {
        Some("analyze") => {
            let (a, lines) = match args.get(2).filter(|a| !a.starts_with("--")) {
                Some(p) => vision::analyze_file(Path::new(p))?,
                None => {
                    let img = vision::capture_fm_window()?;
                    vision::analyze_image(&img)?
                }
            };
            if args.iter().any(|a| a == "--ocr") {
                // alles wat de uitlezing zag (zoals last-analysis.txt)
                print!("{}", vision::report(&a, &lines));
                return Ok(true);
            }
            print_analysis(&a);
            if args.iter().any(|a| a == "--save") {
                save_effectiveness(&a.to_effectiveness("Breakdown screenshot"))?;
                println!("opgeslagen in {}", effectiveness_file().display());
            }
            Ok(true)
        }
        Some("windows") => {
            // diagnose: welke vensters ziet de opname?
            #[cfg(target_os = "macos")]
            print!("{}", vision::mac_windows());
            // met een pad erachter: de opname zelf bewaren (zonder OCR)
            if let Some(p) = args.get(2) {
                let img = vision::capture_fm_window()?;
                img.save(p)?;
                println!("opname {}x{} → {p}", img.width(), img.height());
            }
            Ok(true)
        }
        Some("year") => {
            let eff = load_effectiveness().context("nog geen uitgelezen waarden; draai eerst `analyze <png> --save`")?;
            let mut opts = planner::CalendarOptions::default();
            if let Some(d) = args.get(2).and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()) {
                opts.start = d;
            }
            let cal = planner::default_calendar(&opts);
            let plans = planner::plan_year(&cal, &eff, &planner::PlannerSettings::default());
            let html = export::write_all(&export::output_dir(), "jaarplan", "FM27 jaarplan training", &eff, &plans)?;
            println!("{} weken, {} unieke schema's → {}", plans.len(), planner::unique_schedules(&plans).len(), html.display());
            Ok(true)
        }
        Some("agent") => {
            let req: serde_json::Value = serde_json::from_str(args.get(2).context("JSON-opdracht ontbreekt")?)?;
            println!("{}", serde_json::to_string_pretty(&agent::request(req)?)?);
            Ok(true)
        }
        // Voor onderzoeksscripts (tools/research): één JSON-opdracht per regel op stdin, één antwoord
        // per regel op stdout ({"ok":true,"data":...} of {"ok":false,"error":...}). Op Windows is dit
        // de manier om veel opdrachten te sturen zonder elke keer opnieuw met fm.exe te verbinden.
        Some("agent-serve") => {
            use std::io::{BufRead, Write};
            let stdin = std::io::stdin();
            let mut out = std::io::stdout().lock();
            for line in stdin.lock().lines() {
                let line = line?;
                if line.trim().is_empty() {
                    continue;
                }
                let reply = match serde_json::from_str::<serde_json::Value>(&line) {
                    Ok(req) => match agent::request(req) {
                        Ok(v) => serde_json::json!({"ok": true, "data": v}),
                        Err(e) => serde_json::json!({"ok": false, "error": format!("{e:#}")}),
                    },
                    Err(e) => serde_json::json!({"ok": false, "error": format!("ongeldig verzoek: {e}")}),
                };
                writeln!(out, "{reply}")?;
                out.flush()?;
            }
            Ok(true)
        }
        Some("train") => {
            let eff = load_effectiveness().context("nog geen uitgelezen waarden")?;
            let write = args.iter().any(|a| a == "--write");
            // --allow-locked: yarı profesyonel kulübün kilitli "Yok" (600) slotlarına da yaz (varsayılan kapalı)
            let settings = planner::PlannerSettings { write_locked_slots: args.iter().any(|a| a == "--allow-locked"), ..Default::default() };
            let o = live_training::run(&eff, &settings, write, &Default::default(), &Default::default())?;
            println!("spel-datum {:?}, {} dagen geschreven", o.today, o.written_days);
            for w in &o.weeks {
                println!("week {} ({}W, {})", w.start, w.matches, w.focus);
                for d in 0..7 {
                    let f = |x: &[u16; 3]| x.iter().map(|c| live_training::short(*c)).collect::<Vec<_>>().join("/");
                    let mark = if w.current[d] != w.planned[d] { "→" } else { " " };
                    println!("   {} {:<16} {} {}", d, f(&w.current[d]), mark, if w.current[d] != w.planned[d] { f(&w.planned[d]) } else { String::new() });
                }
            }
            Ok(true)
        }
        Some("start-fm") => {
            println!("{}", agent::start_fm()?);
            Ok(true)
        }
        Some("help" | "-h" | "--help") => {
            println!("fm27-trainer            start de app\nfm27-trainer analyze [png] [--ocr] [--save]\nfm27-trainer year [JJJJ-MM-DD]");
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if cli(&args)? {
        return Ok(());
    }
    gui::run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    // XDG yolları Unix yollarıdır: Windows'ta "/data" mutlak sayılmaz (sürücü harfi yok).
    #[cfg(unix)]
    fn xdg_data_home_falls_back_for_missing_or_relative() {
        let home = Path::new("/home/u");
        assert_eq!(xdg_data_home(None, home), PathBuf::from("/home/u/.local/share"));
        assert_eq!(xdg_data_home(Some("".into()), home), PathBuf::from("/home/u/.local/share"));
        assert_eq!(xdg_data_home(Some("rel/dir".into()), home), PathBuf::from("/home/u/.local/share"));
        assert_eq!(xdg_data_home(Some("/data".into()), home), PathBuf::from("/data"));
    }
}
