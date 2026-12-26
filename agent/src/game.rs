//! FM27-objecten: menselijke manager → contract → team → club → financiën, de selectie,
//! blessures, moraal en de trainingskalender.
//!
//! Veldposities komen uit de openbare geheugenkaarten van FMLibreEditor (profiles/fm27:
//! layout.toml voor Windows, layout-macos.toml voor macOS) en FMSuperScout (docs/macos.md).
//! Clubs, financiën, contracten, teams en blessures liggen op beide platforms hetzelfde; spelers
//! en staf niet (MSVC en clang leggen klassen met virtuele bases anders uit). Elke keten wordt
//! gecontroleerd (terugwijzende pointers, waarden binnen bereik) voordat er iets gelezen of
//! geschreven wordt.

use serde::Serialize;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::mem::{self, Abi};
use crate::rtti;

// ---- veldposities die per platform verschillen ------------------------------------

pub struct Layout {
    /// staf: contract-pointer en het blok waar een contract naar terugwijst
    pub staff_contract: u64,
    pub staff_identity: u64,
    /// in het object van de menselijke manager liggen die velden zoveel verder
    pub human_shift: u64,
    pub p_team: u64,
    pub p_injuries: u64,
    pub p_sharpness: u64,
    pub p_condition: u64,
    pub p_morale: u64,
    pub p_first: u64,
    pub p_last: u64,
    pub p_common: u64,
    pub p_contract: u64,
    pub p_identity: u64,
    pub p_uid: u64,
    /// speler-trainers hebben een extra blok: hun persoons- en identiteitsvelden liggen verder
    pub player_coach_shift: u64,
    /// i32 pond: transferwaarde en vraagprijs (-1 = geen)
    pub p_value: u64,
    pub p_asking: u64,
    /// pointer naar het record met tactisch begrip (zie understanding.rs)
    pub p_understanding: u64,
    /// 15 positiecijfers (u8 1–20); de attributen liggen er vast omheen (zie tactic.rs)
    pub p_positions: u64,
    /// blokgroottes van de allocator van de game (FMLibreEditor [heap]): een lijst van n pointers
    /// zit in het kleinste blok dat 8n bytes houdt
    pub heap_blocks: &'static [u64],
}

/// macOS (clang), Steam-build 26340721: gemeten en live getest.
pub const MAC: Layout = Layout {
    staff_contract: 0x170,
    staff_identity: 0x208,
    human_shift: 0x340,
    p_team: 0x128,
    p_injuries: 0xF0,
    p_sharpness: 0x250,
    p_condition: 0x254,
    p_morale: 0x264,
    p_first: 0x298,
    p_last: 0x2A0,
    p_common: 0x2A8,
    p_contract: 0x2F0,
    p_identity: 0x388,
    p_uid: 0x394,
    player_coach_shift: 0xF8,
    p_value: 0x22C,
    p_asking: 0x230,
    // niet gemeten op de Mac: Windows 0x100 min het vbptr-woord; het record wordt streng gecontroleerd
    p_understanding: 0xF8,
    p_positions: 0x148,
    heap_blocks: &[144, 160, 192, 224, 256, 288, 320, 384, 448, 512, 640, 768, 896, 1024, 1280, 1536, 2048, 2560, 3072, 3584, 4096],
};

/// Windows (MSVC), FMLibreEditor layout.toml (geverifieerd op de Steam- en Game Pass-builds), door dit
/// project live getest op Steam-build 26340721 (8 nov 2026): de eigen velden van een speler liggen
/// 8 verder (vbptr), het persoonsblok 0x40 verder en het identiteitsblok, waar contracten naar
/// wijzen, komt vóór de persoon.
pub const WIN: Layout = Layout {
    staff_contract: 0x1A8,
    staff_identity: 0x100,
    human_shift: 0x340,
    p_team: 0x130,
    p_injuries: 0xF8,
    p_sharpness: 0x258,
    p_condition: 0x25C,
    p_morale: 0x26C,
    p_first: 0x2D8,
    p_last: 0x2E0,
    p_common: 0x2E8,
    p_contract: 0x330,
    p_identity: 0x288,
    p_uid: 0x294,
    player_coach_shift: 0xF8,
    p_value: 0x234,
    p_asking: 0x238,
    // gemeten (8 nov 2026) door FM's editor-actie "Maximise Tactical Understanding" te ontleden
    p_understanding: 0x100,
    p_positions: 0x150,
    heap_blocks: &[144, 160, 192, 224, 256, 288, 320, 384, 448, 512],
};

pub fn layout() -> &'static Layout {
    match mem::abi() {
        Abi::Itanium => &MAC,
        Abi::Msvc => &WIN,
    }
}

// ---- veldposities die op beide platforms gelijk zijn --------------------------------

pub(crate) const CONTRACT_OWNER: u64 = 0x08;
pub(crate) const CONTRACT_TEAM: u64 = 0x10;
const CONTRACT_WAGE: u64 = 0x20;
const CONTRACT_UNHAPPINESS: u64 = 0x30;
const CONTRACT_EXPIRES: u64 = 0x48;
const CONTRACT_LISTING: u64 = 0x57;
const CONTRACT_HAPPINESS: u64 = 0x5A;

pub(crate) const TEAM_CLUB: u64 = 0x30;
pub(crate) const TEAM_PLAYERS: u64 = 0x38;

pub(crate) const CLUB_UID: u64 = 0x0C;
const CLUB_NAME: u64 = 0xC0;
pub(crate) const CLUB_FINANCE: u64 = 0x150;

pub(crate) const FIN_BALANCE: u64 = 0x0C;
pub(crate) const FIN_TRANSFER: u64 = 0x7C4;
const FIN_TOTAL_WAGE: u64 = 0x808;
const FIN_WAGE: u64 = 0x814;
const FIN_TICKET: u64 = 0x864;
/// Corporate facilities (u8 1–20), alleen als controle gebruikt. Tot en met Steam-build 26577676 op
/// 0x8A9; in 26620374 (17 nov 2026) staat het 4 verder (gemeten op de Mac: Tottenham 20, Ajax 18, en
/// 0x8A9 is daar bij elke club 0). Door die verschuiving vond de app na de update geen manager meer.
const FIN_CORPORATE: [u64; 2] = [0x8A9, 0x8AD];

const INJ_KIND: u64 = 0x08;
const INJ_KIND_NAME: u64 = 0x18;
const ABSENCES: u64 = 0x18; // lijst van afwezigheden (schorsingen) in het blessure-record
const BAN_MARKER: u64 = 0x16;

// ---- builds ---------------------------------------------------------------------------

/// Een FM-build waarvan de vaste adressen bekend zijn.
pub struct Build {
    pub id: &'static str,
    pub label: &'static str,
    /// alle aanpassingen zijn op deze build live getest
    pub writes_tested: bool,
    /// RVA in game_plugin van de spel-datum (u16 dag van het jaar + u16 jaar)
    pub current_date: u64,
    /// RVA in game_plugin van het (begin, end)-paar van de staflijst
    pub staff: u64,
    /// RVA in game_plugin van het (begin, end)-paar van de clublijst
    pub clubs: u64,
}

pub const BUILDS: &[Build] = &[
    // gemeten en live getest (7 nov 2026); RVA's uit FMLibreEditor steam-26340721-macos-arm64.toml
    Build { id: "F4540355-2186-39CB-9119-C706A6A35346", label: "Steam 26340721 macOS arm64", writes_tested: true, current_date: 0x56B1DB8, staff: 0x56D2E60, clubs: 0x56D2FD0 },
    // FMLibreEditor steam-26340721.toml: game_plugin.dll met SizeOfImage 0x1821C000 en linktijd 0x6AE565AF;
    // live getest (8 nov 2026, Ajax-save): uitlezen, budget, moraal, genezen, training, verkopen, undo
    Build { id: "PE-6AE565AF-1821C000", label: "Steam 26340721 Windows", writes_tested: true, current_date: 0x56AF378, staff: 0x5705818, clubs: 0x5705988 },
    // Game Pass / Microsoft Store / Xbox-app 0.9.2409.0 (update van 2 nov 2026), FMLibreEditor
    // gamepass-0.9.2409.0.toml: dezelfde update als Steam 26340721 (526 s eerder gelinkt), objectindeling
    // gelijk, alleen de vaste plekken liggen anders. Niet door dit project live getest; aanpassen staat
    // aan omdat elke keten en lijst vóór het schrijven op dezelfde manier gecontroleerd wordt als op Steam.
    Build { id: "PE-6AE563A1-175DA000", label: "Game Pass 0.9.2409.0 Windows", writes_tested: true, current_date: 0x56257C8, staff: 0x5683E08, clubs: 0x5683F78 },
    // ---- 27.0.1, de volledige release van 10 nov 2026, en de update van 12 nov 2026 ----
    // Vaste plekken uit FMLibreEditor (steam-26385295*.toml, steam-26577676*.toml, gamepass-0.9.2435.0.toml);
    // volgens hun metingen is de objectindeling gelijk gebleven (dezelfde save las veld voor veld hetzelfde).
    // Windows: aanpassen staat aan op grond van die meting (besluit van Sem, 12 nov 2026; live test op Windows
    // volgt), zoals eerder bij Game Pass 0.9.2409.0: elke keten en lijst wordt vóór het schrijven gecontroleerd.
    // Mac arm64 26577676: live getest op 12 nov 2026 (Ajax-save, juli 2027): lezen, budget, moraal, training,
    // elk met undo; verkopen en kopen als controle (dry run). De andere Mac-builds: niet getest.
    Build { id: "2A2D0ED6-324E-3D0D-A27D-10AEDBD0E270", label: "Steam 26385295 macOS arm64", writes_tested: false, current_date: 0x574DDB8, staff: 0x576EE98, clubs: 0x576F008 },
    Build { id: "A8550B47-FDE0-3D0D-A6CB-1B63DEE8DA19", label: "Steam 26577676 macOS arm64", writes_tested: true, current_date: 0x574DDB8, staff: 0x576EE98, clubs: 0x576F008 },
    Build { id: "PE-6AE8B5A4-17CB9000", label: "Steam 26385295 Windows", writes_tested: true, current_date: 0x57CA3B8, staff: 0x5820858, clubs: 0x58209C8 },
    Build { id: "PE-6AF38E5C-185FA000", label: "Steam 26577676 Windows", writes_tested: true, current_date: 0x57CA3B8, staff: 0x5820858, clubs: 0x58209C8 },
    Build { id: "PE-6AE8CF77-17969000", label: "Game Pass 0.9.2435.0 Windows", writes_tested: true, current_date: 0x53597C8, staff: 0x53B7E28, clubs: 0x53B7F98 },
    // ---- update van 17 nov 2026 (Steam 26620374) ----
    // Zelf gemeten op de Mac (17 nov 2026, Ajax-save in oktober 2028): de lijsten liggen 0x34178 verder,
    // het clubpaar nog steeds 0x170 achter het stafpaar; de eigen zoektocht (`discover`) vond dezelfde
    // adressen. FMLibreEditor had nog geen profiel. Live getest: lezen (club, selectie, kalender, teams,
    // clubs, tactisch begrip, tactiek; datum en budgetten gelijk aan FM's scherm), budget, moraal en één
    // trainingsdag elk met undo en exact terug; verkopen en tactisch begrip als droge controle.
    // Windows en de Intel-helft van deze update: profielen uit FMLibreEditor, onderaan de lijst.
    Build { id: "869F5F90-FD89-3606-8AE4-2B4A7F02F324", label: "Steam 26620374 macOS arm64", writes_tested: true, current_date: 0x5781DC8, staff: 0x57A3010, clubs: 0x57A3180 },
    // ---- Steam 26797085 Windows (fork, 29 nov 2026) ----
    // Salt okunur ölçüldü (Beşiktaş save'i, 12 Ağustos 2027): `discover` staff/clubs'ı iki kez aynı buldu
    // (clubs = staff + 0x170). Tarih `discover`'ın o sıradaki penceresinin dışındaydı (staff−date 0x55020, o
    // gün bilinen Windows build'lerinde 0x564A0); staff'ın önündeki 512 KiB'ta tarih benzeri tek değer buydu ve FM'nin
    // ekranındaki tarihle aynı. Yazma live test edildi (29 nov 2026, aynı save): set_week ile 13 Ağustos 2027'nin
    // 2. seansı 6 → 201, FM takviminde görüldü, undo ile hafta birebir geri döndü.
    Build { id: "PE-6AFF57A2-1849A000", label: "Steam 26797085 Windows", writes_tested: true, current_date: 0x58268E0, staff: 0x587B900, clubs: 0x587BA70 },
    // Intel-helft van de Mac-versie (Intel-Macs, of Apple silicon onder Rosetta): nooit door dit project getest
    Build { id: "0981AB31-AC3B-3D93-944F-47FE4B59CD9E", label: "Steam 26340721 macOS Intel", writes_tested: false, current_date: 0x5C69700, staff: 0x5C89210, clubs: 0x5C89380 },
    Build { id: "94CDDC80-8474-327A-85E0-E4FF95DC6893", label: "Steam 26385295 macOS Intel", writes_tested: false, current_date: 0x5CE3700, staff: 0x5D03230, clubs: 0x5D033A0 },
    Build { id: "DD0EE157-4C9C-31A7-81DD-0D1122E62FC7", label: "Steam 26577676 macOS Intel", writes_tested: false, current_date: 0x5CE3700, staff: 0x5D03230, clubs: 0x5D033A0 },
    // ---- 27.1.0 (17 Kas 2026), 27.1.1 (24 Kas), 27.2.0 (9 Ara), 27.2.1 (15 Ara 2026) ----
    // Sabit yerler FMLibreEditor'ın profiles/fm27/ ölçümlerinden. Yalnızca Steam 27314995 Windows bu projede
    // canlı test edildi; diğerleri `writes_tested: false`, kullanıcı `allow_untested` açana kadar yazma kilitli.
    // 17 Kasım güncellemesinin kalan profilleri
    Build { id: "PE-6AF5C68F-18878000", label: "Steam 26620374 Windows", writes_tested: false, current_date: 0x58268E0, staff: 0x587B900, clubs: 0x587BA70 },
    Build { id: "864625AF-9AA9-3254-8EC5-47E9D486132A", label: "Steam 26620374 macOS Intel", writes_tested: false, current_date: 0x5D33710, staff: 0x5D533B0, clubs: 0x5D53520 },
    Build { id: "PE-6AF5C8C6-179AD000", label: "Game Pass 0.9.2524.0 Windows", writes_tested: false, current_date: 0x539DD10, staff: 0x53FAED0, clubs: 0x53FB040 },
    Build { id: "PE-6AF5C793-18095000", label: "Epic 27.1.0 Windows", writes_tested: false, current_date: 0x58268E0, staff: 0x587B900, clubs: 0x587BA70 },
    // 24 Kasım: 27.1.1
    Build { id: "F53EAD40-BD51-307F-9BD8-BA24577BF2AF", label: "Steam 26797085 macOS arm64", writes_tested: false, current_date: 0x5791DC8, staff: 0x57B3000, clubs: 0x57B3170 },
    Build { id: "D1D81C1A-44AD-3342-B6D4-B8DDF2EA6B61", label: "Steam 26797085 macOS Intel", writes_tested: false, current_date: 0x5D2D6F0, staff: 0x5D4D380, clubs: 0x5D4D4F0 },
    Build { id: "PE-6AFF583B-17624000", label: "Game Pass 0.9.2562.0 Windows", writes_tested: false, current_date: 0x539BD10, staff: 0x53F8EF0, clubs: 0x53F9060 },
    // 9 Aralık: 27.2.0
    Build { id: "PE-6B132166-17FCC000", label: "Steam 27154886 Windows", writes_tested: false, current_date: 0x5883560, staff: 0x58D8710, clubs: 0x58D8880 },
    Build { id: "ACF6B30F-5992-3577-A193-257A78A01735", label: "Steam 27154886 macOS arm64", writes_tested: false, current_date: 0x57EDE40, staff: 0x580F100, clubs: 0x580F270 },
    Build { id: "523F319A-C8DA-3ECC-AD7F-BCCFAA17FE67", label: "Steam 27154886 macOS Intel", writes_tested: false, current_date: 0x5D9D7C0, staff: 0x5DBD4D0, clubs: 0x5DBD640 },
    Build { id: "PE-6B1323E5-17587000", label: "Game Pass 0.9.2667.0 Windows", writes_tested: false, current_date: 0x54019E0, staff: 0x545ED40, clubs: 0x545EEB0 },
    // 15 Aralık: 27.2.1
    // Canlı test (26 Ara 2026, Beşiktaş test save'i, 8 Eylül 2028): discover same:true, kulüp ve tarih FM
    // ekranıyla aynı, 102 hafta okundu; 15 Eylül 2028'in 2. seansı 4 → 201, geri okumada yalnızca o slot
    // değişti, undo takvimi bayt bayt geri döndürdü. Test edilmedi: FM antrenman ekranında görünmesi, oyun
    // ilerleyince ya da kaydet/yükle sonrası kalıcılık, 27.2.1'de BepInEx köprüsü (kurulu değildi).
    Build { id: "PE-6B1BD38E-188FF000", label: "Steam 27314995 Windows", writes_tested: true, current_date: 0x5884560, staff: 0x58D9710, clubs: 0x58D9880 },
    Build { id: "82818D44-7C55-3BFB-A26A-8A1DCE7805C9", label: "Steam 27314995 macOS arm64", writes_tested: false, current_date: 0x57EDE40, staff: 0x580F100, clubs: 0x580F270 },
    Build { id: "0C3C149C-84F0-3E0D-92F7-773921574D79", label: "Steam 27314995 macOS Intel", writes_tested: false, current_date: 0x5D9D7C0, staff: 0x5DBD4D0, clubs: 0x5DBD640 },
    Build { id: "PE-6B1BD113-178F4000", label: "Game Pass 0.9.2701.0 Windows", writes_tested: false, current_date: 0x54019E0, staff: 0x545ED40, clubs: 0x545EEB0 },
];

/// In elk gemeten buildprofiel (alle platforms) staat het paar van de clublijst
/// precies zo ver achter dat van de staflijst.
const STAFF_TO_CLUBS: u64 = 0x170;

/// De vaste plekken van de geladen game_plugin, als adressen: uit het profiel van de build, of
/// (onbekende build, na een FM-patch) zelf opgezocht.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Statics {
    pub staff: u64,
    pub clubs: u64,
    pub date: Option<u64>,
    /// zelf opgezocht in plaats van uit een profiel
    pub discovered: bool,
}

pub(crate) fn statics(img: &mem::Image) -> Option<Statics> {
    if let Some(b) = profile(img.id.as_deref()) {
        return Some(Statics { staff: img.start + b.staff, clubs: img.start + b.clubs, date: Some(img.start + b.current_date), discovered: false });
    }
    if let Some((base, st)) = with_state(|s| s.discovered) {
        if base == img.start {
            return Some(st);
        }
    }
    // zonder geladen save is er niets te vinden: niet bij elke verbindingscontrole het hele image lezen
    let now = std::time::Instant::now();
    let wait = with_state(|s| s.discover_failed.is_some_and(|t| now.duration_since(t).as_secs() < 20));
    if wait {
        return None;
    }
    match discover(img) {
        Some(st) => {
            with_state(|s| s.discovered = Some((img.start, st)));
            Some(st)
        }
        None => {
            with_state(|s| s.discover_failed = Some(now));
            None
        }
    }
}

/// Een (begin, end)-paar van een lijst pointers.
fn ptr_pair(b: u64, e: u64) -> bool {
    mem::is_ptr(b) && mem::is_ptr(e) && e > b && (e - b) % 8 == 0 && (e - b) / 8 <= 400_000
}

fn read_ptr_list(pair: u64) -> Option<Vec<u64>> {
    let (b, e) = (mem::u64_at(pair)?, mem::u64_at(pair + 8)?);
    if !ptr_pair(b, e) {
        return None;
    }
    let bytes = mem::read_bytes(b, (e - b) as usize)?;
    Some(bytes.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect())
}

/// Zoekt de staf- en clublijst in een build zonder profiel: twee (begin, end)-paren op de vaste
/// onderlinge afstand, waarvan het tweede clubs bevat (UID + naam) en het eerste een manager wiens
/// keten (contract → team → club → financiën) klopt en bij een club uit die lijst uitkomt.
fn discover(img: &mem::Image) -> Option<Statics> {
    let span = STAFF_TO_CLUBS as usize + 16;
    // (kleinste van beide lijsten, adres van het staf-paar)
    let mut cands: Vec<(u64, u64)> = Vec::new();
    mem::for_each_chunk(img.start, img.end, 8 << 20, span, &mut |a, buf| {
        if buf.len() < span {
            return;
        }
        let w = |i: usize| u64::from_le_bytes(buf[i..i + 8].try_into().unwrap());
        let mut i = (8 - (a % 8) as usize) % 8;
        while i + span <= buf.len() {
            let (b, e) = (w(i), w(i + 8));
            if b != 0 && ptr_pair(b, e) {
                let c = i + STAFF_TO_CLUBS as usize;
                let (cb, ce) = (w(c), w(c + 8));
                if ptr_pair(cb, ce) {
                    cands.push(((e - b).min(ce - cb) / 8, a + i as u64));
                }
            }
            i += 8;
        }
    });
    // Gemeten op de Mac (build 26577676, 12 nov 2026): 1.945 zulke dubbele paren in __DATA, het echte
    // (21.852 stafleden, 22.141 clubs) op één na het grootste. De grootste dus eerst, en niet eindeloos.
    cands.sort_unstable_by(|x, y| y.cmp(x));
    cands.dedup();
    cands.truncate(512);
    for (_, staff) in cands {
        let clubs = staff + STAFF_TO_CLUBS;
        let Some(club_list) = read_ptr_list(clubs) else { continue };
        let sample: Vec<u64> = club_list.iter().copied().filter(|p| mem::is_ptr(*p)).take(32).collect();
        let named = sample.iter().filter(|c| club_name(**c).is_some() && mem::u32_at(**c + CLUB_UID).is_some_and(|u| u != 0)).count();
        if sample.is_empty() || named * 2 < sample.len() {
            continue;
        }
        let Some(staff_list) = read_ptr_list(staff) else { continue };
        let Some(chain) = staff_list.into_iter().filter(|p| mem::is_ptr(*p)).find_map(check_chain) else { continue };
        if !club_list.contains(&chain.club) {
            continue;
        }
        let date = discover_date(img, staff, &chain);
        return Some(Statics { staff, clubs, date, discovered: true });
    }
    None
}

/// De plek van de spel-datum in een build zonder profiel. De datum is een eigen variabele een
/// stuk vóór de lijsten; de afstand tot de staflijst verschuift meestal per patch hooguit een paar
/// honderd bytes (Mac arm64 0x38 tot 0x158), maar 27.1 verschoof hem 0x1480 (Steam Windows) en
/// 0x14A0 (Game Pass): na zo'n sprong vindt de zoektocht de datum niet zonder nieuw profiel. Gezocht
/// wordt dus rond de afstanden van de bekende builds van hetzelfde platform, en de waarde moet
/// een datum zijn die past bij de datum van het team (rond de laatste wedstrijd: niet later, en
/// hooguit een half jaar eerder). Niets gevonden: None, dan geldt de datum van het team.
/// Gemeten op de Mac (build 26577676): 21 datum-achtige waarden in __DATA, waarvan precies één
/// binnen 0x400 van een bekende afstand; de spel-datum heeft vlagbits boven de dag (0x19).
fn discover_date(img: &mem::Image, staff: u64, chain: &Chain) -> Option<u64> {
    let windows = mem::abi() == Abi::Msvc;
    let ord = |d: FmDate| d.year as i64 * 366 + d.doy as i64;
    let team = date_via_team(chain.team).filter(|d| d.year >= 2000).map(ord);
    let fits = |a: u64| -> bool {
        let Some(d) = FmDate::read(a).filter(|d| (2020..=2150).contains(&d.year)) else { return false };
        team.is_none_or(|t| ord(d) >= t && ord(d) - t <= 200)
    };
    let mut best: Option<(u64, u64)> = None; // (afwijking, adres)
    for b in BUILDS.iter().filter(|b| b.id.starts_with("PE-") == windows) {
        let dist = b.staff - b.current_date;
        let Some(center) = staff.checked_sub(dist).filter(|c| *c >= img.start) else { continue };
        for step in 0..=0x100u64 {
            for a in [center.wrapping_sub(step * 4), center + step * 4] {
                if a >= img.start && a + 4 <= staff && fits(a) && best.is_none_or(|(d, _)| step * 4 < d) {
                    best = Some((step * 4, a));
                }
            }
            if best.is_some_and(|(d, _)| d <= step * 4) {
                break;
            }
        }
    }
    best.map(|(_, a)| a)
}

/// Aanpassen toestaan op een build die (nog) niet live getest is; de gebruiker zet dit zelf aan.
static ALLOW_UNTESTED: AtomicBool = AtomicBool::new(false);

pub fn set_allow_untested(on: bool) {
    ALLOW_UNTESTED.store(on, Ordering::Release);
}

pub fn allow_untested() -> bool {
    ALLOW_UNTESTED.load(Ordering::Acquire)
}

pub(crate) fn profile(id: Option<&str>) -> Option<&'static Build> {
    BUILDS.iter().find(|b| Some(b.id) == id)
}

// ---- toestand ---------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Patch {
    pub addr: u64,
    pub old: Vec<u8>,
    pub new: Vec<u8>,
}

/// Eén wijziging zoals hij ongedaan kan worden gemaakt.
#[derive(Clone, Debug, Default)]
pub(crate) struct Change {
    pub label: String,
    /// geschreven alleen als het geheugen nog het verwachte bevat; ongedaan maken net zo
    pub patches: Vec<Patch>,
    /// zoals `patches`, maar ongedaan maken slaat ze over als de game ze intussen heeft veranderd
    /// (de opstellingen)
    pub soft: Vec<Patch>,
    /// geldbedragen (i32) die met zoveel veranderen; ongedaan maken trekt het verschil eraf van
    /// wat er dan staat, want de game boekt elke dag zelf bij en af
    pub deltas: Vec<(u64, i64)>,
}

#[derive(Default)]
struct State {
    human: Option<u64>,
    /// per team: (adres van de team-pointer in het trainingsblok, afstand tot de weeklijst)
    training_block: std::collections::HashMap<u64, (u64, u64)>,
    /// keuze van de gebruiker bij meer dan één menselijke manager: UID van zijn club
    chosen_club: Option<u32>,
    /// keuze van de gebruiker voor de training: plek in de teamlijst van de club (None = het team
    /// uit het contract van de manager)
    chosen_team: Option<usize>,
    human_vtables: Vec<u64>,
    /// vtables van HUMAN_NON_PLAYER_MANAGER (None = nog niet gezocht; de zoektocht kost ~1,5 s)
    manager_vtables: Option<Vec<u64>>,
    undo: Vec<Change>,
    /// (begin van game_plugin, de zelf opgezochte vaste plekken) op een build zonder profiel
    discovered: Option<(u64, Statics)>,
    discover_failed: Option<std::time::Instant>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(State::default))
}

/// (build-id van game_plugin, of aanpassen op deze build live getest is).
pub fn build() -> (Option<String>, bool) {
    let id = mem::game_plugin().and_then(|i| i.id);
    // Linux (Proton): het profiel van de Windows-build geldt (zelfde binary), maar schrijven is
    // onder Wine nog niet live getest: dan alleen met `allow_untested`
    let tested = profile(id.as_deref()).is_some_and(|b| b.writes_tested) && !mem::untested_host();
    (id, tested)
}

/// Onderzoek: zoekt de vaste plekken zoals op een onbekende build, ook als de build bekend is, om de
/// uitkomst met het profiel te vergelijken. Geeft RVA's en de duur.
pub fn discover_report() -> Result<serde_json::Value, String> {
    let img = mem::game_plugin().ok_or("game_plugin niet geladen / not loaded")?;
    let t = std::time::Instant::now();
    let found = discover(&img);
    let ms = t.elapsed().as_millis() as u64;
    let rva = |a: u64| format!("{:#x}", a - img.start);
    let prof = profile(img.id.as_deref());
    Ok(serde_json::json!({
        "ms": ms,
        "found": found.map(|s| serde_json::json!({"staff": rva(s.staff), "clubs": rva(s.clubs), "date": s.date.map(rva)})),
        "profile": prof.map(|b| serde_json::json!({"staff": format!("{:#x}", b.staff), "clubs": format!("{:#x}", b.clubs), "date": format!("{:#x}", b.current_date)})),
        "same": match (found, prof) {
            (Some(s), Some(b)) => Some(s.staff == img.start + b.staff && s.clubs == img.start + b.clubs && s.date == Some(img.start + b.current_date)),
            _ => None,
        },
    }))
}

/// De naam van de build als hij bekend is ("Steam 26577676 Windows").
pub fn build_label() -> Option<&'static str> {
    let id = mem::game_plugin().and_then(|i| i.id);
    profile(id.as_deref()).map(|b| b.label)
}

/// "profile", "discovered" of None: zonder te zoeken (dat doet de eerste echte opdracht).
pub fn statics_source() -> Option<&'static str> {
    let img = mem::game_plugin()?;
    if profile(img.id.as_deref()).is_some() {
        return Some("profile");
    }
    with_state(|s| s.discovered).filter(|(base, _)| *base == img.start).map(|_| "discovered")
}

/// Wordt gebruikt na het opnieuw verbinden met FM (Windows): alles wat onthouden is, is weg.
pub fn reset() {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    *g = None;
}

/// Mag er op deze build geschreven worden?
pub(crate) fn writes_allowed() -> Result<(), String> {
    let (id, tested) = build();
    if !tested && !allow_untested() {
        if mem::untested_host() {
            return Err(format!(
                "schrijven onder Linux/Proton is nog niet getest ({}): alleen lezen. Zet in Instellingen → FM-verbinding 'Schrijven toestaan op niet-geteste FM-versie' aan om het toch te proberen. / Writing under Linux/Proton is not verified yet ({0}): read-only. Turn on 'Allow writes on untested FM build' in Settings → FM connection to try anyway.",
                id.unwrap_or_else(|| "?".into())
            ));
        }
        return Err(format!(
            "deze FM-versie ({}) is nog niet getest: alleen lezen. Zet in Instellingen → FM-verbinding 'Schrijven toestaan op niet-geteste FM-versie' aan om het toch te proberen. / This FM build ({0}) is not verified yet: read-only. Turn on 'Allow writes on untested FM build' in Settings → FM connection to try anyway.",
            id.unwrap_or_else(|| "?".into())
        ));
    }
    Ok(())
}

fn add_i32(addr: u64, by: i64) -> Result<(), String> {
    let now = mem::i32_at(addr).ok_or_else(|| format!("{addr:#x} niet leesbaar"))?;
    let next = i32::try_from(now as i64 + by).map_err(|_| "bedrag past niet / amount out of range".to_string())?;
    mem::write_checked(addr, &now.to_le_bytes(), &next.to_le_bytes())
}

/// Yapısal olarak 7 aşamada doğrulanmış antrenman takvimi yazması: yeni FM27 yamalarında
/// takvim düzeni (ardışık Pazartesiler, geçerli seans kodları, tarih ve eski bayt eşleşmesi)
/// doğrulandığında genel sürüm kilidine takılmadan güvenle yazar.
fn apply_verified_training(patches: Vec<Patch>) -> Result<usize, String> {
    let n = patches.len();
    apply_change_inner(Change { label: "training".to_string(), patches, ..Default::default() }, true)?;
    Ok(n)
}

/// Schrijft een wijziging (eerst `soft`, dan `patches`, dan de bedragen). Lukt één stap niet,
/// dan wordt alles wat al geschreven is teruggezet.
fn apply_change_inner(change: Change, verified_training: bool) -> Result<(), String> {
    if !verified_training {
        writes_allowed()?;
    }
    let mut done: Vec<&Patch> = Vec::new();
    let mut paid: Vec<(u64, i64)> = Vec::new();
    let rollback = |done: &[&Patch], paid: &[(u64, i64)]| {
        for (a, by) in paid.iter().rev() {
            let _ = add_i32(*a, -by);
        }
        for d in done.iter().rev() {
            let _ = mem::write_checked(d.addr, &d.new, &d.old);
        }
    };
    for p in change.soft.iter().chain(&change.patches) {
        if let Err(e) = mem::write_checked(p.addr, &p.old, &p.new) {
            rollback(&done, &paid);
            return Err(e);
        }
        done.push(p);
    }
    for (a, by) in &change.deltas {
        if let Err(e) = add_i32(*a, *by) {
            rollback(&done, &paid);
            return Err(e);
        }
        paid.push((*a, *by));
    }
    with_state(|s| s.undo.push(change.clone()));
    Ok(())
}

pub fn undo_last() -> Result<String, String> {
    let Some(change) = with_state(|s| s.undo.pop()) else {
        return Err("niets om ongedaan te maken".into());
    };
    for (a, by) in change.deltas.iter().rev() {
        add_i32(*a, -by)?;
    }
    for p in change.patches.iter().rev() {
        mem::write_checked(p.addr, &p.new, &p.old)?;
    }
    for p in change.soft.iter().rev() {
        let _ = mem::write_checked(p.addr, &p.new, &p.old);
    }
    Ok(change.label)
}

// ---- manager en club --------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub struct Chain {
    pub human: u64,
    pub contract: u64,
    pub team: u64,
    pub club: u64,
    pub finance: u64,
}

fn check_chain(h: u64) -> Option<Chain> {
    let l = layout();
    let contract = mem::u64_at(h + l.staff_contract + l.human_shift)?;
    if !mem::is_ptr(contract) {
        return None;
    }
    // het contract wijst terug naar het identiteitsblok van de manager
    if mem::u64_at(contract + CONTRACT_OWNER)? != h + l.staff_identity + l.human_shift {
        return None;
    }
    let team = mem::u64_at(contract + CONTRACT_TEAM)?;
    if !mem::is_ptr(team) {
        return None;
    }
    let club = mem::u64_at(team + TEAM_CLUB)?;
    if !mem::is_ptr(club) {
        return None;
    }
    let finance = mem::u64_at(club + CLUB_FINANCE)?;
    if !mem::is_ptr(finance) || !finance_looks_real(finance) {
        return None;
    }
    Some(Chain { human: h, contract, team, club, finance })
}

pub(crate) fn finance_looks_real(f: u64) -> bool {
    let corp = FIN_CORPORATE.iter().filter_map(|o| mem::u8_at(f + o)).find(|c| (1..=20).contains(c));
    let (Some(tp), Some(corp), Some(tb), Some(wb), Some(twb)) = (
        mem::f32_at(f + FIN_TICKET),
        corp,
        mem::i32_at(f + FIN_TRANSFER),
        mem::i32_at(f + FIN_WAGE),
        mem::i32_at(f + FIN_TOTAL_WAGE),
    ) else {
        return false;
    };
    tp.is_finite() && (1.0..=1000.0).contains(&tp) && (1..=20).contains(&corp) && tb >= -1 && wb >= 0 && twb >= 0
}

/// Zoekt de manager via de vtables van db::HUMAN_NON_PLAYER (RTTI).
fn humans_via_rtti(img: &mem::Image) -> Vec<Chain> {
    let vts = with_state(|s| s.human_vtables.clone());
    let vts = if vts.is_empty() {
        let v = rtti::vtables_of(img, &rtti::decorated("db", "HUMAN_NON_PLAYER"));
        with_state(|s| s.human_vtables = v.clone());
        v
    } else {
        vts
    };
    if vts.is_empty() {
        return Vec::new();
    }
    rtti::instances(&vts, 64).into_iter().filter_map(check_chain).collect()
}

/// Zoekt de manager in de staflijst van het spel (vaste plek per build, of zelf opgezocht).
fn humans_via_staff(img: &mem::Image) -> Vec<Chain> {
    let read = || {
        let pair = statics(img)?.staff;
        let (begin, end) = (mem::u64_at(pair)?, mem::u64_at(pair + 8)?);
        if !mem::is_ptr(begin) || end < begin || (end - begin) % 8 != 0 || (end - begin) / 8 > 400_000 {
            return None;
        }
        mem::read_bytes(begin, (end - begin) as usize)
    };
    let Some(bytes) = read() else { return Vec::new() };
    bytes
        .chunks_exact(8)
        .map(|c| u64::from_le_bytes(c.try_into().unwrap()))
        .filter(|p| mem::is_ptr(*p)) // lege plekken overslaan
        .filter_map(check_chain)
        .collect()
}

/// Laatste redmiddel op Windows, als de staflijst en de RTTI van `db::HUMAN_NON_PLAYER` niets
/// opleveren (dat object begint daar met een vbptr, niet met een vtable). `HUMAN_NON_PLAYER_MANAGER`
/// is een gewoon object met een vtable op offset 0 dat de menselijke managers in een lijst houdt;
/// op Game Pass 0.9.2435.0 gemeten op +0x18, met één element. Elk (begin, end)-paar in het begin
/// van het object dat op een korte pointerlijst lijkt, wordt geprobeerd; `check_chain` beslist.
/// Gevonden en aangeleverd door arhxmmmmm (fork forked-fm27-trainer, MIT).
fn humans_via_manager_list(img: &mem::Image) -> Vec<Chain> {
    let vts = match with_state(|s| s.manager_vtables.clone()) {
        Some(v) => v,
        None => {
            let mut names = rtti::decorated("db", "HUMAN_NON_PLAYER_MANAGER");
            names.extend([".?AVHUMAN_NON_PLAYER_MANAGER@@".to_string(), ".?AUHUMAN_NON_PLAYER_MANAGER@@".to_string()]);
            let v = rtti::vtables_of(img, &names);
            with_state(|s| s.manager_vtables = Some(v.clone()));
            v
        }
    };
    for obj in rtti::instances(&vts, 64) {
        let Some(bytes) = mem::read_bytes(obj, 0x200) else { continue };
        let words: Vec<u64> = bytes.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
        for w in words.windows(2) {
            let (begin, end) = (w[0], w[1]);
            if !mem::is_ptr(begin) || end <= begin || (end - begin) % 8 != 0 || (end - begin) / 8 > 64 {
                continue;
            }
            let Some(list) = mem::read_bytes(begin, (end - begin) as usize) else { continue };
            let found: Vec<Chain> = list.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).filter(|p| mem::is_ptr(*p)).filter_map(check_chain).collect();
            if !found.is_empty() {
                return found;
            }
        }
    }
    Vec::new()
}

/// Alle menselijke managers met een club (een save kan er meer dan één hebben), elk één keer.
fn humans() -> Result<Vec<Chain>, String> {
    let img = mem::game_plugin().ok_or("game_plugin niet geladen (laadt FM nog?) / game_plugin not loaded yet")?;
    let or = |a: Vec<Chain>, f: &dyn Fn() -> Vec<Chain>| if a.is_empty() { f() } else { a };
    // op Windows eerst de staflijst (geen RTTI nodig), op de Mac eerst de geteste RTTI-weg
    let mut found = match mem::abi() {
        Abi::Msvc => or(or(humans_via_staff(&img), &|| humans_via_rtti(&img)), &|| humans_via_manager_list(&img)),
        Abi::Itanium => or(humans_via_rtti(&img), &|| humans_via_staff(&img)),
    };
    let mut seen = std::collections::HashSet::new();
    found.retain(|c| seen.insert(c.human));
    if found.is_empty() {
        return Err("geen menselijke manager met club gevonden. Is er een save geladen? / No human manager with a club found. Is a save loaded?".into());
    }
    Ok(found)
}

/// Vindt (en onthoudt) de menselijke manager: die van de gekozen club als de gebruiker er een
/// gekozen heeft en die er nog is, anders de eerste.
pub fn chain() -> Result<Chain, String> {
    if let Some(h) = with_state(|s| s.human) {
        if let Some(c) = check_chain(h) {
            return Ok(c);
        }
    }
    let all = humans()?;
    let want = with_state(|s| s.chosen_club);
    let c = want.and_then(|u| all.iter().find(|c| mem::u32_at(c.club + CLUB_UID) == Some(u))).unwrap_or(&all[0]);
    with_state(|s| s.human = Some(c.human));
    Ok(*c)
}

const CLUB_TEAMS: u64 = 0x18;
/// u8 soort team (FMLibreEditor: 0 eerste elftal, 10 onder 21, 12 onder 18) en u8 leeftijdsgrens
/// (100 = geen).
const TEAM_KIND: u64 = 0x28;
const TEAM_AGE_LIMIT: u64 = 0x2C;

fn club_teams(club: u64) -> Vec<u64> {
    pointer_list(club + CLUB_TEAMS, 64).map(|(_, v)| v).unwrap_or_default()
}

/// Het team waarvan de app de training leest en schrijft: het gekozen team van de club, anders
/// het team uit het contract van de manager.
fn training_team(c: &Chain) -> u64 {
    with_state(|s| s.chosen_team).and_then(|i| club_teams(c.club).get(i).copied()).filter(|t| mem::u64_at(t + TEAM_CLUB) == Some(c.club)).unwrap_or(c.team)
}

pub(crate) fn is_youth_selected() -> bool {
    chain().map(|c| training_team(&c) != c.team).unwrap_or(false)
}

#[derive(Serialize)]
pub struct ManagerInfo {
    pub club_uid: u32,
    pub club: String,
    pub selected: bool,
}

#[derive(Serialize)]
pub struct TeamInfo {
    pub index: usize,
    pub kind: u8,
    pub age_limit: u8,
    pub players: usize,
    /// het team uit het contract van de manager
    pub own: bool,
    pub selected: bool,
}

#[derive(Serialize)]
pub struct Teams {
    pub managers: Vec<ManagerInfo>,
    pub teams: Vec<TeamInfo>,
}

/// De menselijke managers in de save en de teams van de club van de gekozen manager.
pub fn teams() -> Result<Teams, String> {
    let c = chain()?;
    let managers = humans()?
        .iter()
        .map(|h| ManagerInfo { club_uid: mem::u32_at(h.club + CLUB_UID).unwrap_or(0), club: club_name(h.club).unwrap_or_default(), selected: h.human == c.human })
        .collect();
    let chosen = training_team(&c);
    let teams = club_teams(c.club)
        .into_iter()
        .enumerate()
        .filter(|(_, t)| mem::u64_at(t + TEAM_CLUB) == Some(c.club))
        .map(|(index, t)| TeamInfo {
            index,
            kind: mem::u8_at(t + TEAM_KIND).unwrap_or(0),
            age_limit: mem::u8_at(t + TEAM_AGE_LIMIT).unwrap_or(100),
            players: pointer_list(t + TEAM_PLAYERS, 400).map(|(_, v)| v.len()).unwrap_or(0),
            own: t == c.team,
            selected: t == chosen,
        })
        .collect();
    Ok(Teams { managers, teams })
}

/// Kiest de manager (op de UID van zijn club) en het team voor de training. Zonder `club` blijft
/// de manager; `team` None = het eigen team van de manager.
pub fn select_team(club: Option<u32>, team: Option<usize>) -> Result<Teams, String> {
    // een club zonder menselijke manager (een oude keuze uit een andere save) verandert niets
    let club = match club {
        Some(u) if humans()?.iter().any(|c| mem::u32_at(c.club + CLUB_UID) == Some(u)) => Some(u),
        _ => None,
    };
    with_state(|s| {
        if let Some(u) = club {
            if s.chosen_club != Some(u) {
                s.chosen_club = Some(u);
                s.human = None;
            }
        }
        s.chosen_team = team;
    });
    teams()
}

#[derive(Serialize)]
pub struct ClubInfo {
    pub uid: u32,
    pub manager_runtime_id: u32,
    pub name: String,
    pub balance: i32,
    pub transfer_budget: i32,
    pub wage_budget: i32,
    pub total_wage_budget: i32,
}

/// Naam van een club (FM-string, soms via nog een pointer).
pub(crate) fn club_name(club: u64) -> Option<String> {
    mem::u64_at(club + CLUB_NAME)
        .and_then(mem::fm_string)
        .or_else(|| mem::u64_at(club + CLUB_NAME).and_then(mem::u64_at).and_then(mem::fm_string))
}

pub fn club() -> Result<ClubInfo, String> {
    let c = chain()?;
    let l = layout();
    let name = club_name(c.club).unwrap_or_else(|| "?".into());
    let manager_runtime_id = mem::u32_at(c.human + l.staff_identity + l.human_shift + 0x08).unwrap_or(0);
    Ok(ClubInfo {
        uid: mem::u32_at(c.club + CLUB_UID).unwrap_or(0),
        manager_runtime_id,
        name,
        balance: mem::i32_at(c.finance + FIN_BALANCE).unwrap_or(0),
        transfer_budget: mem::i32_at(c.finance + FIN_TRANSFER).unwrap_or(0),
        wage_budget: mem::i32_at(c.finance + FIN_WAGE).unwrap_or(0),
        total_wage_budget: mem::i32_at(c.finance + FIN_TOTAL_WAGE).unwrap_or(0),
    })
}

// ---- selectie ---------------------------------------------------------------

#[derive(Serialize, Clone)]
pub struct Injury {
    pub name: Option<String>,
}

#[derive(Serialize, Clone)]
pub struct PlayerInfo {
    pub uid: u32,
    pub runtime_id: u32,
    pub name: String,
    pub age: Option<u8>,
    pub morale: u8,
    pub condition: u16,
    pub sharpness: u16,
    pub happiness: Option<i16>,
    pub unhappy_reasons: bool,
    pub injuries: Vec<Injury>,
    pub bans: u32,
    /// transferwaarde en vraagprijs in pond (-1 = geen vraagprijs)
    pub value: i32,
    pub asking_price: i32,
    /// salaris in pond per week en einde contract
    pub wage: Option<i32>,
    pub contract_ends: Option<FmDate>,
    /// op de transferlijst (bit 0) of huurlijst (bit 1)
    pub listed: u8,
    /// speler-trainer: (nog) niet te verkopen
    pub player_coach: bool,
    #[serde(skip)]
    pub addr: u64,
    #[serde(skip)]
    pub shift: u64,
}

fn name_entry(entry: u64) -> Option<String> {
    if !mem::is_ptr(entry) {
        return None;
    }
    mem::fm_string(mem::u64_at(entry)?)
}

/// Het contract van een speler, als het terugwijst naar zijn identiteitsblok.
pub(crate) fn player_contract(p: u64, shift: u64) -> Option<u64> {
    let l = layout();
    let ct = mem::u64_at(p + l.p_contract + shift).filter(|c| mem::is_ptr(*c))?;
    (mem::u64_at(ct + CONTRACT_OWNER)? == p + l.p_identity + shift).then_some(ct)
}

/// Gewone speler (0) of speler-trainer (extra blok): het contract dat terugwijst beslist,
/// anders de klassenaam.
fn player_shift(p: u64, class: Option<&str>) -> u64 {
    let coach = layout().player_coach_shift;
    if player_contract(p, 0).is_some() {
        return 0;
    }
    if player_contract(p, coach).is_some() {
        return coach;
    }
    if class.is_some_and(|c| c.contains("PLAYER_AND_NON_PLAYER")) { coach } else { 0 }
}

fn read_player_for_teams(p: u64, allowed_teams: &[u64], today: Option<FmDate>) -> Option<PlayerInfo> {
    let l = layout();
    let p_team = mem::u64_at(p + l.p_team)?;
    if !allowed_teams.contains(&p_team) {
        return None;
    }
    let class = rtti::class_name(p);
    if class.as_deref().is_some_and(|c| !c.contains("PLAYER")) {
        return None;
    }
    let shift = player_shift(p, class.as_deref());
    let uid = mem::u32_at(p + l.p_uid + shift)?;
    let runtime_id = mem::u32_at(p + (l.p_uid - 4) + shift).unwrap_or(0);
    let age = FmDate::read(p + l.p_first + shift + 0x38).and_then(|bd| {
        let t = today?;
        let mut yrs = t.year as i32 - bd.year as i32;
        if t.doy < bd.doy {
            yrs -= 1;
        }
        (13..=55).contains(&yrs).then_some(yrs as u8)
    });
    let common = mem::u64_at(p + l.p_common + shift).and_then(name_entry);
    let first = mem::u64_at(p + l.p_first + shift).and_then(name_entry);
    let last = mem::u64_at(p + l.p_last + shift).and_then(name_entry);
    let name = common.unwrap_or_else(|| match (first, last) {
        (Some(f), Some(l)) => format!("{f} {l}"),
        (f, l) => f.or(l).unwrap_or_else(|| format!("UID {uid}")),
    });
    let morale = mem::u8_at(p + l.p_morale)?;
    let (mut happiness, mut unhappy) = (None, false);
    let (mut wage, mut contract_ends, mut listed) = (None, None, 0);
    if let Some(ct) = player_contract(p, shift) {
        // i8, -100..100 (FMLibreEditor: happiness 0x5A, playing-time happiness 0x5C)
        happiness = mem::u8_at(ct + CONTRACT_HAPPINESS).map(|v| v as i8 as i16);
        unhappy = mem::u64_at(ct + CONTRACT_UNHAPPINESS).is_some_and(|x| x != 0);
        wage = mem::i32_at(ct + CONTRACT_WAGE);
        contract_ends = FmDate::read(ct + CONTRACT_EXPIRES);
        listed = mem::u8_at(ct + CONTRACT_LISTING).unwrap_or(0) & 0b11;
    }
    let mut injuries = Vec::new();
    let mut bans = 0;
    if let Some((_, recs)) = injury_list(p) {
        for r in recs {
            let name = mem::u64_at(r + INJ_KIND)
                .filter(|k| mem::is_ptr(*k))
                .and_then(|k| mem::u64_at(k + INJ_KIND_NAME))
                .and_then(|n| mem::fm_string(n).or_else(|| mem::u64_at(n).and_then(mem::fm_string)));
            injuries.push(Injury { name });
        }
    }
    if let Some((_, recs)) = absence_list(p) {
        bans = recs.iter().filter(|e| mem::u16_at(**e + BAN_MARKER) == Some(0xFFFF)).count() as u32;
    }
    Some(PlayerInfo {
        uid,
        runtime_id,
        name,
        age,
        morale,
        condition: mem::u16_at(p + l.p_condition).unwrap_or(0),
        sharpness: mem::u16_at(p + l.p_sharpness).unwrap_or(0),
        happiness,
        unhappy_reasons: unhappy,
        injuries,
        bans,
        value: mem::i32_at(p + l.p_value).unwrap_or(0),
        asking_price: mem::i32_at(p + l.p_asking).unwrap_or(-1),
        wage,
        contract_ends,
        listed,
        player_coach: shift != 0,
        addr: p,
        shift,
    })
}

/// (adres van de lijstkop, elementen) van een (begin, end, cap)-lijst met pointers.
pub(crate) fn pointer_list(header: u64, max: usize) -> Option<(u64, Vec<u64>)> {
    let begin = mem::u64_at(header)?;
    let end = mem::u64_at(header + 8)?;
    if begin == 0 && end == 0 {
        return Some((header, Vec::new()));
    }
    if !mem::is_ptr(begin) || end < begin || (end - begin) % 8 != 0 || ((end - begin) / 8) as usize > max {
        return None;
    }
    let n = ((end - begin) / 8) as usize;
    let bytes = mem::read_bytes(begin, n * 8)?;
    let v: Vec<u64> = bytes.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect();
    v.iter().all(|x| mem::is_ptr(*x)).then_some((header, v))
}

fn injury_record(p: u64) -> Option<u64> {
    mem::u64_at(p + layout().p_injuries).filter(|r| mem::is_ptr(*r))
}

fn injury_list(p: u64) -> Option<(u64, Vec<u64>)> {
    pointer_list(injury_record(p)?, 16)
}

fn absence_list(p: u64) -> Option<(u64, Vec<u64>)> {
    pointer_list(injury_record(p)? + ABSENCES, 32)
}

fn read_player(p: u64, team: u64, today: Option<FmDate>) -> Option<PlayerInfo> {
    read_player_for_teams(p, &[team], today)
}

/// De spelers van een team (alleen wie zelf naar dat team wijst), op naam.
pub(crate) fn squad_of(team: u64) -> Result<Vec<PlayerInfo>, String> {
    let (_, players) = pointer_list(team + TEAM_PLAYERS, 200).ok_or("spelerslijst van het team niet leesbaar / team's player list not readable")?;
    let today = date_via_static().or_else(|| date_via_team(team));
    let mut out: Vec<PlayerInfo> = players.into_iter().filter_map(|p| read_player(p, team, today)).collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

pub fn squad() -> Result<Vec<PlayerInfo>, String> {
    squad_of(chain()?.team)
}

#[derive(Serialize)]
pub struct TeamSquadInfo {
    pub index: usize,
    pub kind: u8,
    pub age_limit: u8,
    pub own: bool,
    pub players: Vec<PlayerInfo>,
}

/// Seçili kulübün tüm aktif takımlarının (As Takım, U19/U21/B) kadrolarını tek seferde döner.
pub fn all_squads() -> Result<Vec<TeamSquadInfo>, String> {
    let c = chain()?;
    let today = date_via_static().or_else(|| date_via_team(c.team));
    let teams = club_teams(c.club);
    let mut allowed = teams.clone();
    if !allowed.contains(&c.team) {
        allowed.push(c.team);
    }
    let mut out = Vec::new();
    for (index, t) in teams.into_iter().enumerate() {
        if mem::u64_at(t + TEAM_CLUB) != Some(c.club) {
            continue;
        }
        let players = if t == c.team {
            squad_of(c.team).unwrap_or_default()
        } else if let Some((_, ptrs)) = pointer_list(t + TEAM_PLAYERS, 250) {
            let mut seen = std::collections::HashSet::new();
            let mut list: Vec<PlayerInfo> = ptrs
                .into_iter()
                .filter_map(|p| read_player_for_teams(p, &allowed, today))
                .filter(|info| seen.insert(info.uid))
                .collect();
            list.sort_by(|a, b| a.name.cmp(&b.name));
            list
        } else {
            Vec::new()
        };
        if players.is_empty() {
            continue;
        }
        out.push(TeamSquadInfo {
            index,
            kind: mem::u8_at(t + TEAM_KIND).unwrap_or(0),
            age_limit: mem::u8_at(t + TEAM_AGE_LIMIT).unwrap_or(100),
            own: t == c.team,
            players,
        });
    }
    Ok(out)
}

/// Seçili antrenman takımının (As Takım veya U18/U19/U21/B) kadrosunu döner.
pub fn training_squad() -> Result<Vec<PlayerInfo>, String> {
    let c = chain()?;
    let team = training_team(&c);
    if team == c.team {
        return squad_of(c.team);
    }
    let (_, players) = pointer_list(team + TEAM_PLAYERS, 250).ok_or("spelerslijst van het team niet leesbaar / team's player list not readable")?;
    let today = date_via_static().or_else(|| date_via_team(team));
    let mut allowed = club_teams(c.club);
    if !allowed.contains(&team) {
        allowed.push(team);
    }
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<PlayerInfo> = players
        .into_iter()
        .filter_map(|p| read_player_for_teams(p, &allowed, today))
        .filter(|info| seen.insert(info.uid))
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

// ---- training -----------------------------------------------------------------
//
// TRAINING_MANAGER houdt per team een blok bij waarin de team-pointer staat en, 0x28 verder,
// een lijst (begin, end, cap) met pointers naar weekrecords van 0x60 bytes:
//   +0x00 pointer naar de naam van het schema (FM-string)
//   +0x0C u16 dag-van-het-jaar (lage 9 bits) + u16 jaar  (maandag van de week)
//   +0x10 7 dagblokken van 8 bytes: u16 0, u16 sessie 1, u16 sessie 2, u16 extra
// Gemeten op FM27 macOS (Steam-build 26340721) en gecontroleerd tegen de kalender in de save; op
// Windows (8 nov 2026) live gemeten: dezelfde afstand 0x28. Voor het geval een build afwijkt, zoekt
// de app op Windows ook 0x08–0x80 af, met een strenge controle van de weeklijst (geldige datums,
// precies een week uit elkaar, geldige sessiecodes).

const TB_WEEKS: u64 = 0x28;
const WEEK_DATE: u64 = 0x0C;
const WEEK_DAYS: u64 = 0x10;
const TEAM_SCHEDULE: u64 = 0xA0;
const SCHEDULE_DATE: u64 = 0x94;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, serde::Deserialize)]
pub struct FmDate {
    pub year: u16,
    pub doy: u16,
}

impl FmDate {
    pub(crate) fn read(addr: u64) -> Option<FmDate> {
        let raw = mem::u16_at(addr)?;
        let year = mem::u16_at(addr + 2)?;
        let doy = raw & 0x1FF;
        ((1900..=2200).contains(&year) && (1..=366).contains(&doy)).then_some(FmDate { year, doy })
    }
    fn is_leap(y: u16) -> bool {
        (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
    }
    /// Datum `n` dagen later.
    pub fn plus(self, n: u16) -> FmDate {
        let mut d = FmDate { year: self.year, doy: self.doy + n };
        let len = if Self::is_leap(d.year) { 366 } else { 365 };
        if d.doy > len {
            d.doy -= len;
            d.year += 1;
        }
        d
    }
}

/// Een datum die het team bijhoudt: dicht bij de spel-datum tijdens het seizoen, maar niet gelijk
/// (alleen als reserve).
fn date_via_team(team: u64) -> Option<FmDate> {
    let s = mem::u64_at(team + TEAM_SCHEDULE).filter(|p| mem::is_ptr(*p))?;
    FmDate::read(s + SCHEDULE_DATE)
}

/// De spel-datum op zijn vaste plek in game_plugin (per build, FMLibreEditor).
fn date_via_static() -> Option<FmDate> {
    let img = mem::game_plugin()?;
    FmDate::read(statics(&img)?.date?).filter(|d| d.year >= 2000)
}

pub fn game_date() -> Result<FmDate, String> {
    let c = chain()?;
    // De vaste plek van de build eerst: de datum bij het team is een andere (rond de laatste
    // wedstrijd), wat buiten het seizoen weken kan schelen (gezien op 28 juli: team 23 mei).
    let d = date_via_static().or_else(|| date_via_team(c.team));
    d.ok_or_else(|| "spel-datum niet leesbaar / game date not readable".into())
}

/// Of een sessiecode in een veilig bereik valt: bewust ruim, alles tot en met 600 (FM27's codes: 0–10,
/// 100–109, 200–203, 220–244, 300–304, 320–322, 400–402, 500, 600; FM's eigen kalender gebruikt ook 209).
/// Een strengere lijst zou weken met een onbekende (nieuwe) code afkeuren; set_week laat zo'n dag ongemoeid.
fn known_code(c: u16) -> bool {
    c <= 600
}

/// Een weekrecord: een geldige maandag en sessiecodes in de dagblokken. Het eerste woord van een
/// dagblok wordt niet gecontroleerd: het is 0 in de eerste gemeten saves, maar in andere saves
/// staat er een groter getal (gezien: 0xEB00–0xEF00, hoge byte loopt per dag op). De app leest of
/// schrijft dat woord nooit. Een enkele onbekende code (een leeg vak, een nieuw soort dag) keurt
/// de week niet af: `set_week` laat zo'n dag toch ongemoeid.
fn week_ok(rec: u64) -> bool {
    if !mem::is_ptr(rec) || FmDate::read(rec + WEEK_DATE).is_none() {
        return false;
    }
    let Some(b) = mem::read_bytes(rec + WEEK_DAYS, 56) else { return false };
    let words: Vec<u16> = b.chunks_exact(2).map(|x| u16::from_le_bytes([x[0], x[1]])).collect();
    let codes: Vec<u16> = words.chunks_exact(4).flat_map(|d| d[1..].to_vec()).collect();
    let known = codes.iter().filter(|c| known_code(**c)).count();
    // een echte week heeft altijd rust/herstel, wedstrijden of trainingen (codes boven 0)
    let nonzero = codes.iter().filter(|c| known_code(**c) && **c != 0).count();
    known * 3 >= codes.len() * 2 && nonzero >= 5
}

/// Lengte van de weeklijst: FM houdt de weken van het seizoen bij (en mogelijk de geschiedenis).
const MAX_WEEKS: usize = 2_000;

fn weeks_header_ok(hdr: u64) -> Option<Vec<u64>> {
    let (_, list) = pointer_list(hdr, MAX_WEEKS)?;
    if list.is_empty() || !week_ok(list[0]) || !week_ok(*list.last()?) {
        return None;
    }
    // de maandagen lopen op (eerste, tweede en laatste week)
    let first = FmDate::read(list[0] + WEEK_DATE)?;
    let last = FmDate::read(*list.last()? + WEEK_DATE)?;
    if list.len() >= 2 {
        let second = FmDate::read(list[1] + WEEK_DATE)?;
        if !(first < second && second <= last) {
            return None;
        }
    }
    Some(list)
}

/// Strenger, voor een afstand die nog niet gemeten is: elke week geldig, met oplopende maandagen.
fn weeks_header_strict(hdr: u64) -> Option<Vec<u64>> {
    let list = weeks_header_ok(hdr)?;
    if list.len() < 2 || !list.iter().all(|r| week_ok(*r)) {
        return None;
    }
    let dates: Vec<FmDate> = list.iter().filter_map(|r| FmDate::read(r + WEEK_DATE)).collect();
    (dates.len() == list.len() && dates.windows(2).all(|w| w[0] < w[1])).then_some(list)
}

fn weeks_at(hdr: u64, delta: u64) -> Option<Vec<u64>> {
    if delta == TB_WEEKS { weeks_header_ok(hdr) } else { weeks_header_strict(hdr) }
}

/// Afstanden van de team-pointer tot de weeklijst die geprobeerd worden: eerst de gemeten 0x28.
fn tb_candidates() -> Vec<u64> {
    let mut v = vec![TB_WEEKS];
    if mem::abi() == Abi::Msvc {
        v.extend((0x08..=0x80).step_by(8).filter(|d| *d != TB_WEEKS));
    }
    v
}

/// Lijkt `hdr` op een weeklijst (lijst van pointers naar records met een geldige maandag), maar
/// keurt de controle hem af? Dan waarom, kort, voor in de foutmelding: zo kan een gebruiker
/// melden wat er in zijn save anders is.
fn weeks_rejection(hdr: u64) -> Option<String> {
    let begin = mem::u64_at(hdr)?;
    let end = mem::u64_at(hdr + 8)?;
    if !mem::is_ptr(begin) || end <= begin || (end - begin) % 8 != 0 || (end - begin) / 8 > 100_000 {
        return None;
    }
    let n = (end - begin) / 8;
    let first = mem::u64_at(begin).filter(|r| mem::is_ptr(*r))?;
    FmDate::read(first + WEEK_DATE)?;
    if n as usize > MAX_WEEKS {
        return Some(format!("{n} weken"));
    }
    let last = mem::u64_at(end - 8)?;
    let bad = [first, last].into_iter().find(|r| !week_ok(*r))?;
    let date = FmDate::read(bad + WEEK_DATE).map(|d| format!("{}/{}", d.year, d.doy)).unwrap_or_else(|| "?".into());
    let days: Vec<String> = mem::read_bytes(bad + WEEK_DAYS, 56)
        .map(|b| b.chunks_exact(8).map(|d| format!("{:?}", d.chunks_exact(2).map(|x| u16::from_le_bytes([x[0], x[1]])).collect::<Vec<_>>())).collect())
        .unwrap_or_default();
    Some(format!("{n} weken, week {date}: {}", days.join(" ")))
}

/// De weeklijst van het team van de manager (adres van de lijstkop).
///
/// Elke plek in de heap die naar het team wijst, is een kandidaat; het trainingsblok heeft de
/// weeklijst 0x28 verder. Er wordt niet meer bij een vast aantal treffers gestopt: bij een grote
/// club (veel wedstrijden, historie, nieuws) wijzen tienduizenden plekken naar het team, en het
/// trainingsblok kan daar ver achter liggen.
fn training_weeks_header(team: u64) -> Result<u64, String> {
    if let Some((b, d)) = with_state(|s| s.training_block.get(&team).copied()) {
        if mem::u64_at(b) == Some(team) && weeks_at(b + d, d).is_some() {
            return Ok(b + d);
        }
    }
    let set: std::collections::HashSet<u64> = [team].into_iter().collect();
    let others: Vec<u64> = tb_candidates().into_iter().filter(|d| *d != TB_WEEKS).collect();
    let (mut hits, mut found, mut fallback, mut rejected) = (0usize, None, None, Vec::<String>::new());
    mem::scan_u64_each(&set, &mut |a, _| {
        hits += 1;
        // snel voorfilteren: één leesactie voor alle afstanden, alleen een echte lijstkop verder bekijken
        let Some(buf) = mem::read_bytes(a, 0x90) else { return false };
        let word = |o: u64| u64::from_le_bytes(buf[o as usize..o as usize + 8].try_into().unwrap());
        let list_like = |d: u64| {
            let (b, e) = (word(d), word(d + 8));
            mem::is_ptr(b) && e > b && (e - b) % 8 == 0
        };
        if !list_like(TB_WEEKS) && others.iter().all(|d| !list_like(*d)) {
            return false;
        }
        if list_like(TB_WEEKS) && weeks_at(a + TB_WEEKS, TB_WEEKS).is_some() {
            found = Some((a, TB_WEEKS));
            return true;
        }
        if rejected.len() < 2 && list_like(TB_WEEKS) {
            if let Some(why) = weeks_rejection(a + TB_WEEKS) {
                rejected.push(why);
            }
        }
        // een andere afstand alleen als reserve: de gemeten 0x28 verderop gaat voor
        if fallback.is_none() {
            fallback = others.iter().find(|d| list_like(**d) && weeks_at(a + **d, **d).is_some()).map(|d| (a, *d));
        }
        false
    });
    if let Some((a, d)) = found.or(fallback) {
        with_state(|s| {
            s.training_block.insert(team, (a, d));
        });
        return Ok(a + d);
    }
    let detail = if rejected.is_empty() { String::new() } else { format!("; afgekeurd / rejected: {}", rejected.join(" | ")) };
    let other = chain().is_ok_and(|c| c.team != team);
    let hint = if other { " FM houdt voor dit team geen eigen kalender bij, of jij regelt de training van dit team niet. / FM keeps no calendar of its own for this team, or you do not run this team's training." } else { "" };
    Err(format!(
        "trainingskalender van het team niet gevonden / training calendar not found (team ×{hits}{detail}).{hint}"
    ))
}

#[derive(Serialize)]
pub struct Week {
    pub addr: String,
    pub start: FmDate,
    pub days: Vec<[u16; 3]>,
}

fn read_week(rec: u64) -> Option<Week> {
    let start = FmDate::read(rec + WEEK_DATE)?;
    let b = mem::read_bytes(rec + WEEK_DAYS, 56)?;
    let days = b
        .chunks_exact(8)
        .map(|d| {
            let u = |i: usize| u16::from_le_bytes([d[i], d[i + 1]]);
            [u(2), u(4), u(6)]
        })
        .collect();
    Some(Week { addr: format!("{rec:#x}"), start, days })
}

pub fn training_weeks() -> Result<(FmDate, Vec<Week>), String> {
    let c = chain()?;
    let hdr = training_weeks_header(training_team(&c))?;
    let list = weeks_header_ok(hdr).ok_or("weeklijst niet leesbaar")?;
    let today = game_date()?;
    Ok((today, list.into_iter().filter_map(read_week).collect()))
}

/// Schrijft de sessies van één week, alleen voor dagen ná de huidige spel-datum. Wedstrijd-
/// en reisdagen (500/402) blijven altijd zoals FM ze heeft gezet. `allow_locked` (isteğe bağlı, varsayılan
/// kapalı): yarı profesyonel kulübün kilitli "Yok" (600) slotlarına da yazılır; 600 olmayan slota 600 asla.
pub fn set_week(start: FmDate, days: &[[u16; 3]], allow_locked: bool) -> Result<usize, String> {
    if days.len() != 7 {
        return Err("een week heeft 7 dagen".into());
    }
    // Test edilmemiş FM sürümünde, kullanıcı izin vermedikçe yazma yok. Eskiden takvimde ≥ 2 geçerli
    // hafta varsa izinsiz yazılıyordu; kilit artık yalnızca uygulamaya bağlı değil, agent'ta da tam.
    writes_allowed()?;
    let c = chain()?;
    let hdr = training_weeks_header(training_team(&c))?;
    let list = weeks_header_ok(hdr).ok_or("weeklijst niet leesbaar")?;
    let today = game_date()?;
    let rec = list
        .into_iter()
        .find(|r| FmDate::read(r + WEEK_DATE) == Some(start))
        .ok_or("die week staat (nog) niet in de kalender van FM")?;
    let cur = read_week(rec).ok_or("week niet leesbaar")?;
    let mut patches = Vec::new();
    for d in 0..7u16 {
        let date = start.plus(d);
        if date <= today {
            continue; // vandaag en eerder: niet meer aanpassen
        }
        let old = cur.days[d as usize];
        if old.iter().any(|x| *x == 500 || *x == 402) {
            continue; // wedstrijd of reis: van FM
        }
        if old.iter().any(|x| !known_code(*x)) {
            continue; // iets wat de app niet kent: niet aankomen
        }
        let want = days[d as usize];
        if want.iter().any(|x| *x == 500 || *x == 402 || *x > 600) {
            continue;
        }
        // Kod 600 ("Yok", yarı profesyonel kulüplerde FM'nin kilitli slotu): FM onu geri alır, kullanıcı
        // da değiştiremez. Böyle bir slota dokunma (yalnızca `allow_locked` isteğiyle yazılır); 600 olmayan
        // bir slota da 600 yazma.
        let mut new = old;
        for s in 0..3 {
            if want[s] != 600 && (old[s] != 600 || allow_locked) {
                new[s] = want[s];
            }
        }
        if new == old {
            continue;
        }
        let addr = rec + WEEK_DAYS + d as u64 * 8 + 2;
        let ob: Vec<u8> = old.iter().flat_map(|x| x.to_le_bytes()).collect();
        let nb: Vec<u8> = new.iter().flat_map(|x| x.to_le_bytes()).collect();
        patches.push(Patch { addr, old: ob, new: nb });
    }
    let n = patches.len();
    if n > 0 {
        apply_verified_training(patches)?;
    }
    Ok(n)
}
