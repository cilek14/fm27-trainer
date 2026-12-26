//! Tests tegen een gesimuleerd FM-geheugen: de spellogica met de Windows- en de Mac-indeling,
//! en de MSVC-RTTI-herkenning tegen een echte MSVC-DLL (testdata/rtti_test.dll).

use serde_json::{Value, json};

use crate::game::{self, Layout};
use crate::mem::sys::{Block, with};
use crate::mem::{self, Abi, Image};
use crate::rtti;

/// De module heeft globale toestand (de gevonden manager, de undo-stapel, de toestemming):
/// tests lopen daarom na elkaar.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[must_use]
fn reset(abi: Abi) -> std::sync::MutexGuard<'static, ()> {
    let guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    with(|s| {
        s.abi = abi;
        s.blocks.clear();
        s.images.clear();
        s.fm_exe = None;
        s.untested_host = false;
    });
    game::reset();
    game::set_allow_untested(false);
    guard
}

/// Een stuk gesimuleerde heap met een eenvoudige allocator.
struct Heap {
    start: u64,
    data: Vec<u8>,
    next: usize,
}

impl Heap {
    fn new(start: u64, size: usize) -> Heap {
        Heap { start, data: vec![0; size], next: 0x100 }
    }
    fn alloc(&mut self, size: usize) -> u64 {
        let a = self.next;
        self.next = (self.next + size + 15) & !15;
        assert!(self.next <= self.data.len(), "heap vol");
        self.start + a as u64
    }
    fn put(&mut self, addr: u64, b: &[u8]) {
        let o = (addr - self.start) as usize;
        self.data[o..o + b.len()].copy_from_slice(b);
    }
    fn w64(&mut self, a: u64, v: u64) {
        self.put(a, &v.to_le_bytes())
    }
    fn w32(&mut self, a: u64, v: u32) {
        self.put(a, &v.to_le_bytes())
    }
    fn w16(&mut self, a: u64, v: u16) {
        self.put(a, &v.to_le_bytes())
    }
    fn w8(&mut self, a: u64, v: u8) {
        self.put(a, &[v])
    }
    fn fm_string(&mut self, s: &str) -> u64 {
        let a = self.alloc(4 + s.len());
        self.w32(a, s.len() as u32);
        self.put(a + 4, s.as_bytes());
        a
    }
    /// Naam-entry: pointer naar een FM-string.
    fn name(&mut self, s: &str) -> u64 {
        let st = self.fm_string(s);
        let e = self.alloc(8);
        self.w64(e, st);
        e
    }
    /// (begin, end, cap)-lijst met pointers op `hdr`.
    fn list(&mut self, hdr: u64, items: &[u64]) {
        let arr = self.alloc(items.len().max(1) * 8);
        for (i, p) in items.iter().enumerate() {
            self.w64(arr + i as u64 * 8, *p);
        }
        self.w64(hdr, arr);
        self.w64(hdr + 8, arr + items.len() as u64 * 8);
        self.w64(hdr + 16, arr + items.len() as u64 * 8);
    }
    fn install(self, private: bool) {
        with(|s| s.blocks.push(Block { start: self.start, data: self.data, private }));
    }
}

fn date_bytes(year: u16, doy: u16) -> [u8; 4] {
    let mut b = [0u8; 4];
    b[..2].copy_from_slice(&doy.to_le_bytes());
    b[2..].copy_from_slice(&year.to_le_bytes());
    b
}

fn call(req: Value) -> Result<Value, String> {
    crate::dispatch(&req)
}

/// Wat de test in het geheugen heeft gezet, om achteraf te controleren.
struct World {
    weeks: Vec<u64>,
}

/// Bouwt een FM-wereld: manager → contract → team → club → financiën, twee spelers (een gewone en
/// een speler-trainer), blessures, een schorsing en drie trainingsweken vanaf ma 15 maart 2027.
/// `game_plugin` is het image (met de vaste plekken), `tb_delta` de afstand van de team-pointer
/// tot de weeklijst in het trainingsblok.
fn build_world(l: &Layout, plugin_base: u64, staff_rva: u64, date_rva: Option<u64>, tb_delta: u64) -> World {
    let mut h = Heap::new(0x2_0000_0000, 1 << 20);
    let mut statics = Heap::new(plugin_base + (staff_rva & !0xFFF), 0x2000);
    statics.next = 0x2000; // niet alloceren, alleen schrijven

    // club en financiën
    let finance = h.alloc(0x900);
    h.put(finance + 0x0C, &25_000_000i32.to_le_bytes());
    h.put(finance + 0x7C4, &12_000_000i32.to_le_bytes());
    h.put(finance + 0x808, &900_000i32.to_le_bytes());
    h.put(finance + 0x814, &850_000i32.to_le_bytes());
    h.put(finance + 0x864, &45.0f32.to_le_bytes());
    h.w8(finance + 0x8A9, 15);
    let club = h.alloc(0x160);
    h.w32(club + 0x0C, 992);
    let cname = h.fm_string("AFC Ajax");
    h.w64(club + 0xC0, cname);
    h.w64(club + 0x150, finance);
    let team = h.alloc(0xB0);
    h.w64(team + 0x30, club);

    // de menselijke manager en zijn contract; op +0x440 het HUMAN_NON_PLAYER-subobject (vtable)
    let human = h.alloc(0x600);
    let contract = h.alloc(0x80);
    h.w64(human + l.staff_contract + l.human_shift, contract);
    let hvt = fake_class(mem::abi(), plugin_base, "db", "HUMAN_NON_PLAYER");
    h.w64(human + 0x440, hvt);
    h.w64(contract + 0x08, human + l.staff_identity + l.human_shift);
    h.w64(contract + 0x10, team);
    // andere staf zonder club
    let other = h.alloc(0x600);
    let staff_arr = h.alloc(3 * 8);
    h.w64(staff_arr, other);
    h.w64(staff_arr + 8, human);
    h.w64(staff_arr + 16, other);
    let pair = plugin_base + staff_rva;
    statics.w64(pair, staff_arr);
    statics.w64(pair + 8, staff_arr + 24);

    // speler 1: gewoon, geblesseerd, ontevreden
    let p1 = h.alloc(0x500);
    h.w64(p1 + l.p_team, team);
    h.w16(p1 + l.p_sharpness, 6700);
    h.w16(p1 + l.p_condition, 9000);
    h.w8(p1 + l.p_morale, 9);
    let n = h.name("Kenneth");
    h.w64(p1 + l.p_first, n);
    let n = h.name("Taylor");
    h.w64(p1 + l.p_last, n);
    h.w32(p1 + l.p_uid, 111);
    let c1 = h.alloc(0x80);
    h.w64(p1 + l.p_contract, c1);
    h.w64(c1 + 0x08, p1 + l.p_identity);
    h.w8(c1 + 0x5A, (-4i8) as u8);
    h.w8(c1 + 0x5B, 0x60); // de byte erna hoort er niet bij
    h.w64(c1 + 0x30, 0xDEAD_BEE8);
    let inj_rec = h.alloc(0x40);
    h.w64(p1 + l.p_injuries, inj_rec);
    let kind = h.alloc(0x20);
    let kname = h.fm_string("Hamstring Strain");
    h.w64(kind + 0x18, kname);
    let inj = h.alloc(0x30);
    h.w64(inj + 0x08, kind);
    h.list(inj_rec, &[inj]);

    // speler 2: speler-trainer (identiteit, namen en contract 0xF8 verder), geschorst
    let s = l.player_coach_shift;
    let p2 = h.alloc(0x600);
    h.w64(p2 + l.p_team, team);
    h.w8(p2 + l.p_morale, 14);
    let n = h.name("Jordan Henderson");
    h.w64(p2 + l.p_common + s, n);
    h.w32(p2 + l.p_uid + s, 222);
    let c2 = h.alloc(0x80);
    h.w64(p2 + l.p_contract + s, c2);
    h.w64(c2 + 0x08, p2 + l.p_identity + s);
    let rec2 = h.alloc(0x40);
    h.w64(p2 + l.p_injuries, rec2);
    h.list(rec2, &[]);
    let ban = h.alloc(0x20);
    h.w16(ban + 0x16, 0xFFFF);
    let callup = h.alloc(0x20);
    h.list(rec2 + 0x18, &[ban, callup]);

    // tactisch begrip: speler 1 kent instelling 10 (en voor Passing Style ook 19) en heeft volle
    // lijsten; speler 2 kent 10 behalve voor Passing Style, met in elke lijst ruimte over
    let tu1 = h.alloc(0xE0);
    let tu2 = h.alloc(0xE0);
    for a in 0..6u64 {
        let items: &[u32] = if a == 0 { &[0x4F6 << 20 | 10 << 14 | 4384, 19 << 14 | 600] } else { &[10 << 14 | 5000] };
        let arr = h.alloc(items.len() * 4);
        for (i, it) in items.iter().enumerate() {
            h.w32(arr + i as u64 * 4, *it);
        }
        let blk = tu1 + a * 0x20;
        h.w64(blk, arr);
        h.w64(blk + 8, arr + items.len() as u64 * 4);
        h.w64(blk + 16, arr + items.len() as u64 * 4);
        h.w64(blk + 0x18, a);
        // speler 2: voor Passing Style nog niets (lege lijst met ruimte voor twee items), verder 10
        let arr = h.alloc(8);
        h.w32(arr, 0xDEAD_0000); // rommel in het ongebruikte deel, zoals in FM
        h.w32(arr + 4, 0xDEAD_0000);
        let n = if a == 0 { 0 } else { h.w32(arr, 10 << 14 | 2500); 1 };
        let blk = tu2 + a * 0x20;
        h.w64(blk, arr);
        h.w64(blk + 8, arr + 4 * n);
        h.w64(blk + 16, arr + 8);
        h.w64(blk + 0x18, a);
    }
    // vormen: Pressing Trap (bit 13 van de instelling uit) en Out Of Possession Shape (aan)
    let shapes = h.alloc(32);
    for (i, setting) in [0x18B4u16, 0x3934].iter().enumerate() {
        let it = shapes + i as u64 * 16;
        h.w16(it, *setting);
        h.put(it + 2, &[0xF6, 0xF4, 0xF0, 0xF0, 0xF0, 0xF0, 0xF0, 0xF0, 0xF0, 0xF0, 0xF0]);
        h.w16(it + 0x0E, 3984);
    }
    h.w64(tu1 + 0xC0, shapes);
    h.w64(tu1 + 0xC8, shapes + 32);
    h.w64(tu1 + 0xD0, shapes + 32);
    h.put(tu1 + 0xD8, &date_bytes(2026, 286));
    h.put(tu2 + 0xD8, &date_bytes(2026, 286));
    h.w64(p1 + l.p_understanding, tu1);
    h.w64(p2 + l.p_understanding, tu2);

    // iemand van een ander team in de lijst: hoort niet in de selectie
    let stranger = h.alloc(0x500);
    h.w64(stranger + l.p_team, 0x5_0000_0000);
    h.list(team + 0x38, &[p1, p2, stranger]);

    // spel-datum: di 16 maart 2027 (dag 75), via het team én (als die er is) de vaste plek
    let sched = h.alloc(0xA0);
    h.put(sched + 0x94, &date_bytes(2027, 75));
    h.w64(team + 0xA0, sched);
    if let Some(rva) = date_rva {
        let mut d = Heap::new(plugin_base + (rva & !0xFFF), 0x1000);
        d.next = 0x1000;
        d.put(plugin_base + rva, &date_bytes(2027, 75));
        d.install(false);
    }

    // trainingsblok: team-pointer, dan op `tb_delta` de weeklijst
    let tb = h.alloc(0x100);
    h.w64(tb, team);
    let sname = h.fm_string("Tactical Focus - Balanced");
    let mut weeks = Vec::new();
    for w in 0..3u16 {
        let rec = h.alloc(0x60);
        h.w64(rec, sname);
        h.put(rec + 0x0C, &date_bytes(2027, 74 + 7 * w));
        for d in 0..7u64 {
            let base = rec + 0x10 + d * 8;
            h.w16(base + 2, 300); // Rest
            h.w16(base + 4, 300);
            h.w16(base + 6, 300);
        }
        // zaterdag wedstrijd
        h.w16(rec + 0x10 + 5 * 8 + 4, 500);
        weeks.push(rec);
    }
    h.list(tb + tb_delta, &weeks);

    h.install(true);
    statics.install(false);
    World { weeks }
}

/// Het hele traject zoals de app het doorloopt, voor één platformindeling.
fn run_world(w: &World) {
    let ping = call(json!({"cmd": "ping"})).unwrap();
    assert_eq!(ping["pid"], 4242);

    let club = call(json!({"cmd": "club"})).unwrap();
    assert_eq!(club["name"], "AFC Ajax");
    assert_eq!(club["uid"], 992);
    assert_eq!(club["transfer_budget"], 12_000_000);

    let squad = call(json!({"cmd": "squad"})).unwrap();
    let squad = squad.as_array().unwrap();
    assert_eq!(squad.len(), 2, "alleen de spelers van het eigen team: {squad:?}");
    let jordan = &squad[0];
    let kenneth = &squad[1];
    assert_eq!(kenneth["name"], "Kenneth Taylor");
    assert_eq!(kenneth["uid"], 111);
    assert_eq!(kenneth["morale"], 9);
    assert_eq!(kenneth["condition"], 9000);
    assert_eq!(kenneth["sharpness"], 6700);
    assert_eq!(kenneth["happiness"], -4);
    assert_eq!(kenneth["unhappy_reasons"], true);
    assert_eq!(kenneth["injuries"][0]["name"], "Hamstring Strain");
    assert_eq!(jordan["name"], "Jordan Henderson", "speler-trainer: namen liggen verder");
    assert_eq!(jordan["uid"], 222);
    assert_eq!(jordan["bans"], 1);

    // datum en kalender
    let d = call(json!({"cmd": "game_date"})).unwrap();
    assert_eq!(d, json!({"year": 2027, "doy": 75}));
    let tw = call(json!({"cmd": "training_weeks"})).unwrap();
    let weeks = tw["weeks"].as_array().unwrap();
    assert_eq!(weeks.len(), 3);
    assert_eq!(weeks[0]["start"], json!({"year": 2027, "doy": 74}));
    assert_eq!(weeks[0]["days"][5], json!([300, 500, 300]));

    // de week aanpassen: ma (verleden) en di (vandaag) blijven, za (wedstrijd) blijft
    let req = json!({"cmd": "set_week", "start": {"year": 2027, "doy": 74}, "days": vec![[4u16, 5, 1]; 7]});
    let build_tested = call(json!({"cmd": "ping"})).unwrap()["known_build"].as_bool().unwrap();
    if !build_tested {
        // niet-geteste build: eerst geweigerd (en niets veranderd), daarna bewust toegestaan
        assert!(call(req.clone()).unwrap_err().contains("alleen lezen"));
        call(json!({"cmd": "allow_untested", "on": true})).unwrap();
    }
    let r = call(req).unwrap();
    assert_eq!(r["days"], 4, "wo, do, vr en zo");
    let day = |rec: u64, d: u64| -> [u16; 3] {
        let b = rec + 0x10 + d * 8;
        [mem::u16_at(b + 2).unwrap(), mem::u16_at(b + 4).unwrap(), mem::u16_at(b + 6).unwrap()]
    };
    assert_eq!(day(w.weeks[0], 0), [300, 300, 300], "maandag ligt in het verleden");
    assert_eq!(day(w.weeks[0], 1), [300, 300, 300], "vandaag blijft");
    assert_eq!(day(w.weeks[0], 2), [4, 5, 1]);
    assert_eq!(day(w.weeks[0], 5), [300, 500, 300], "wedstrijddag blijft van FM");
    assert_eq!(day(w.weeks[0], 6), [4, 5, 1]);
    call(json!({"cmd": "undo"})).unwrap();
    assert_eq!(day(w.weeks[0], 2), [300, 300, 300], "undo zet de training terug");

}

/// Een PE-header van game_plugin.dll zoals FM27 Steam-build 26340721 hem heeft.
fn fake_pe_header(base: u64) -> Vec<u8> {
    let mut b = vec![0u8; 0x400];
    b[0..2].copy_from_slice(b"MZ");
    b[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    let nt = 0x80;
    b[nt..nt + 4].copy_from_slice(b"PE\0\0");
    b[nt + 6..nt + 8].copy_from_slice(&1u16.to_le_bytes()); // 1 sectie
    b[nt + 8..nt + 12].copy_from_slice(&0x6AE5_65AFu32.to_le_bytes());
    b[nt + 20..nt + 22].copy_from_slice(&240u16.to_le_bytes());
    let opt = nt + 24;
    b[opt..opt + 2].copy_from_slice(&0x20Bu16.to_le_bytes());
    b[opt + 24..opt + 32].copy_from_slice(&base.to_le_bytes());
    b[opt + 56..opt + 60].copy_from_slice(&0x1821_C000u32.to_le_bytes());
    let sec = opt + 240;
    b[sec..sec + 6].copy_from_slice(b".data\0");
    b[sec + 8..sec + 12].copy_from_slice(&0x0100_0000u32.to_le_bytes());
    b[sec + 12..sec + 16].copy_from_slice(&0x0500_0000u32.to_le_bytes());
    b
}

#[test]
fn windows_layout_end_to_end() {
    let _g = reset(Abi::Msvc);
    let base = 0x7FF6_0000_0000u64;
    with(|s| s.blocks.push(Block { start: base, data: fake_pe_header(base), private: false }));
    let (segments, id) = mem::pe_layout(base).expect("PE-header");
    assert_eq!(id, "PE-6AE565AF-1821C000", "build-id zoals FMLibreEditor hem noemt");
    assert_eq!(segments[0].name, ".data");
    with(|s| s.images.push(Image { path: r"C:\Steam\steamapps\common\Football Manager 27\fm_Data\Plugins\x86_64\game_plugin.dll".into(), id: Some(id), start: base, end: base + 0x1821_C000, segments }));
    assert!(mem::game_plugin().is_some());

    // trainingsblok op 0x30 in plaats van 0x28: de Windows-versie moet hem toch vinden
    let w = build_world(&game::WIN, base, 0x5705818, Some(0x56AF378), 0x30);
    // de vaste datum wint op Windows: maak die van het team anders om dat te zien
    run_world(&w);
    let ping = call(json!({"cmd": "ping"})).unwrap();
    assert_eq!(ping["platform"], "windows");
    assert_eq!(ping["known_build"], true, "de Windows-build is live getest (8 nov 2026)");
    assert_eq!(ping["untested_writes"], false, "op de geteste Windows-build is geen toestemming nodig");
}

#[test]
fn mac_layout_end_to_end() {
    let _g = reset(Abi::Itanium);
    let base = 0x1_2000_0000u64;
    with(|s| s.images.push(Image { path: "/x/game_plugin.bundle/Contents/MacOS/game_plugin".into(), id: Some("F4540355-2186-39CB-9119-C706A6A35346".into()), start: base, end: base + 0x6000_0000, segments: Vec::new() }));
    let w = build_world(&game::MAC, base, 0x56D2E60, None, 0x28);
    run_world(&w);
    let ping = call(json!({"cmd": "ping"})).unwrap();
    assert_eq!(ping["known_build"], true);
    assert_eq!(ping["untested_writes"], false, "op de geteste Mac-build is geen toestemming nodig");
}

/// Game Pass (Xbox-app) met een grote club: tienduizenden plekken wijzen naar het team vóór het
/// trainingsblok, en een dag heeft iets wat de app niet kent (een vlag in het eerste woord en een
/// leeg vak). De kalender moet toch gevonden worden; die ene dag blijft ongemoeid.
#[test]
fn game_pass_big_club_calendar() {
    let _g = reset(Abi::Msvc);
    let base = 0x7FF6_0000_0000u64;
    with(|s| s.images.push(Image { path: r"C:\XboxGames\Football Manager 27\Content\fm_Data\Plugins\x86_64\game_plugin.dll".into(), id: Some("PE-6AE563A1-175DA000".into()), start: base, end: base + 0x175D_A000, segments: Vec::new() }));
    let w = build_world(&game::WIN, base, 0x5683E08, Some(0x56257C8), 0x28);
    let ping = call(json!({"cmd": "ping"})).unwrap();
    assert_eq!(ping["known_build"], true, "Game Pass 0.9.2409.0 is bekend");
    assert_eq!(call(json!({"cmd": "game_date"})).unwrap(), json!({"year": 2027, "doy": 75}), "datum op de vaste plek van Game Pass");

    let chain = call(json!({"cmd": "chain"})).unwrap();
    let team = u64::from_str_radix(chain["team"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
    let mut noise = Heap::new(0x1_0000_0000, 30_000 * 16 + 0x200);
    for _ in 0..30_000 {
        let a = noise.alloc(16);
        noise.w64(a, team);
    }
    with(|s| s.blocks.insert(0, Block { start: noise.start, data: noise.data, private: true }));

    // woensdag van de eerste week: vlag 1 in het eerste woord, 0xFFFF in het derde vak
    let wed = w.weeks[0] + 0x10 + 2 * 8;
    assert!(mem::sys::write_raw(wed, &1u16.to_le_bytes()));
    assert!(mem::sys::write_raw(wed + 6, &0xFFFFu16.to_le_bytes()));

    let tw = call(json!({"cmd": "training_weeks"})).expect("kalender achter 30.000 verwijzingen");
    assert_eq!(tw["weeks"].as_array().unwrap().len(), 3);
    let req = json!({"cmd": "set_week", "start": {"year": 2027, "doy": 74}, "days": vec![[4u16, 5, 1]; 7]});
    call(req).unwrap();
    let day = |rec: u64, d: u64| -> Vec<u16> { (0..4).map(|i| mem::u16_at(rec + 0x10 + d * 8 + i * 2).unwrap()).collect() };
    assert_eq!(day(w.weeks[0], 2), [1, 300, 300, 0xFFFF], "onbekende dag blijft zoals FM hem had");
    assert_eq!(day(w.weeks[0], 3), [0, 4, 5, 1], "donderdag krijgt het plan");
}

/// Een save waarin het eerste woord van elk dagblok geen 0 is maar 0xEB00–0xEF00 (gemeld op
/// Windows, v0.2.4, week 2027/228). De kalender moet gevonden worden, en `set_week` schrijft alleen
/// de drie sessievakken: het eerste woord blijft zoals FM het had.
#[test]
fn calendar_with_large_first_word() {
    let _g = reset(Abi::Msvc);
    let base = 0x7FF6_0000_0000u64;
    with(|s| s.images.push(Image { path: r"C:\fm\game_plugin.dll".into(), id: Some("PE-6AE565AF-1821C000".into()), start: base, end: base + 0x1821_C000, segments: Vec::new() }));
    let w = build_world(&game::WIN, base, 0x5705818, Some(0x56AF378), 0x28);
    let reported: [[u16; 4]; 7] = [
        [60160, 302, 0, 4],
        [60416, 200, 1, 5],
        [60416, 304, 2, 6],
        [60672, 200, 3, 7],
        [60928, 201, 202, 203],
        [60928, 303, 200, 300],
        [61184, 301, 300, 300],
    ];
    for rec in &w.weeks {
        for (d, words) in reported.iter().enumerate() {
            let bytes: Vec<u8> = words.iter().flat_map(|x| x.to_le_bytes()).collect();
            assert!(mem::sys::write_raw(rec + 0x10 + d as u64 * 8, &bytes));
        }
    }

    let tw = call(json!({"cmd": "training_weeks"})).expect("kalender met groot eerste woord");
    assert_eq!(tw["weeks"].as_array().unwrap().len(), 3);
    assert_eq!(tw["weeks"][0]["days"][2], json!([304, 2, 6]));

    let req = json!({"cmd": "set_week", "start": {"year": 2027, "doy": 74}, "days": vec![[4u16, 5, 1]; 7]});
    call(req).unwrap();
    let day = |rec: u64, d: u64| -> Vec<u16> { (0..4).map(|i| mem::u16_at(rec + 0x10 + d * 8 + i * 2).unwrap()).collect() };
    assert_eq!(day(w.weeks[0], 1), [60416, 200, 1, 5], "vandaag blijft");
    assert_eq!(day(w.weeks[0], 2), [60416, 4, 5, 1], "eerste woord blijft, sessies krijgen het plan");
    assert_eq!(day(w.weeks[0], 6), [61184, 4, 5, 1]);
}

/// Yarı profesyonel kulüp: FM'nin kilitli "Yok" slotları kod 600'dür. `set_week` onlara yazmaz ve
/// 600 olmayan bir slota 600 yazmaz; üç slotu da 600 olan gün hiç değişmez.
#[test]
fn set_week_keeps_locked_600_slots() {
    let _g = reset(Abi::Msvc);
    let base = 0x7FF6_0000_0000u64;
    with(|s| s.images.push(Image { path: r"C:\fm\game_plugin.dll".into(), id: Some("PE-6AE565AF-1821C000".into()), start: base, end: base + 0x1821_C000, segments: Vec::new() }));
    let w = build_world(&game::WIN, base, 0x5705818, Some(0x56AF378), 0x28);
    let set = |rec: u64, d: u64, c: [u16; 3]| {
        let bytes: Vec<u8> = c.iter().flat_map(|x| x.to_le_bytes()).collect();
        assert!(mem::sys::write_raw(rec + 0x10 + d * 8 + 2, &bytes));
    };
    set(w.weeks[0], 2, [600, 600, 600]); // wo: hele dag op slot
    set(w.weeks[0], 3, [300, 600, 600]); // do: alleen sessie 1 open
    let mut days = vec![[4u16, 5, 1]; 7];
    days[6] = [600, 5, 1]; // zo: de app vraagt 600 in een open vak
    let req = json!({"cmd": "set_week", "start": {"year": 2027, "doy": 74}, "days": days});
    let r = call(req).unwrap();
    assert_eq!(r["days"], 3, "do, vr en zo; wo blijft helemaal van FM");
    let day = |rec: u64, d: u64| -> [u16; 3] {
        let b = rec + 0x10 + d * 8;
        [mem::u16_at(b + 2).unwrap(), mem::u16_at(b + 4).unwrap(), mem::u16_at(b + 6).unwrap()]
    };
    assert_eq!(day(w.weeks[0], 2), [600, 600, 600]);
    assert_eq!(day(w.weeks[0], 3), [4, 600, 600]);
    assert_eq!(day(w.weeks[0], 4), [4, 5, 1]);
    assert_eq!(day(w.weeks[0], 6), [300, 5, 1], "geen 600 in een open vak");
}

/// İsteğe bağlı `allow_locked`: kilitli 600 slotlarına da yazılır (üç slotu 600 olan gün dahil), ama 600
/// olmayan bir slota yine 600 yazılmaz; maç/seyahat günleri ve 500/402/600 dışı istekler eskisi gibi.
#[test]
fn set_week_allow_locked_writes_600_slots() {
    let _g = reset(Abi::Msvc);
    let base = 0x7FF6_0000_0000u64;
    with(|s| s.images.push(Image { path: r"C:\fm\game_plugin.dll".into(), id: Some("PE-6AE565AF-1821C000".into()), start: base, end: base + 0x1821_C000, segments: Vec::new() }));
    let w = build_world(&game::WIN, base, 0x5705818, Some(0x56AF378), 0x28);
    let set = |rec: u64, d: u64, c: [u16; 3]| {
        let bytes: Vec<u8> = c.iter().flat_map(|x| x.to_le_bytes()).collect();
        assert!(mem::sys::write_raw(rec + 0x10 + d * 8 + 2, &bytes));
    };
    set(w.weeks[0], 2, [600, 600, 600]); // wo: hele dag op slot
    set(w.weeks[0], 3, [300, 600, 600]); // do
    set(w.weeks[0], 5, [600, 500, 600]); // za: wedstrijd, blijft van FM
    let mut days = vec![[4u16, 5, 1]; 7];
    days[3] = [4, 600, 2]; // do: 600 in een kilitli vak = niets veranderen daar
    days[6] = [600, 5, 1]; // zo: 600 in een open vak
    let req = json!({"cmd": "set_week", "start": {"year": 2027, "doy": 74}, "days": days, "allow_locked": true});
    let r = call(req).unwrap();
    assert_eq!(r["days"], 4, "wo, do, vr en zo");
    let day = |rec: u64, d: u64| -> [u16; 3] {
        let b = rec + 0x10 + d * 8;
        [mem::u16_at(b + 2).unwrap(), mem::u16_at(b + 4).unwrap(), mem::u16_at(b + 6).unwrap()]
    };
    assert_eq!(day(w.weeks[0], 2), [4, 5, 1], "hele dag op slot wordt geschreven");
    assert_eq!(day(w.weeks[0], 3), [4, 600, 2]);
    assert_eq!(day(w.weeks[0], 5), [600, 500, 600], "wedstrijddag blijft");
    assert_eq!(day(w.weeks[0], 6), [300, 5, 1], "geen 600 in een open vak");
}

#[test]
fn unknown_build_is_read_only() {
    let _g = reset(Abi::Msvc);
    let base = 0x7FF6_0000_0000u64;
    with(|s| s.images.push(Image { path: "game_plugin.dll".into(), id: Some("PE-00000000-1000".into()), start: base, end: base + 0x1000, segments: Vec::new() }));
    // geen bekende build: geen staflijst, geen RTTI → geen manager, en zeker geen schrijfacties
    assert!(call(json!({"cmd": "club"})).unwrap_err().contains("manager"));
    assert_eq!(call(json!({"cmd": "ping"})).unwrap()["known_build"], false);
}

/// Kurulum sihirbazı için çalışan FM'nin exe yolu (salt okuma).
#[test]
fn fm_process_reports_running_fm_and_its_exe() {
    let _g = reset(Abi::Msvc);
    let r = call(json!({"cmd": "fm_process"})).unwrap();
    assert_eq!(r["running"], true, "simülasyonda FM hep çalışıyor (pid 4242)");
    assert_eq!(r["exe"], serde_json::Value::Null, "yol bilinmiyorsa null");
    with(|s| s.fm_exe = Some(r"D:\Steam\steamapps\common\Football Manager 27\fm.exe".into()));
    let r = call(json!({"cmd": "fm_process"})).unwrap();
    assert_eq!(r["exe"], r"D:\Steam\steamapps\common\Football Manager 27\fm.exe");
}

/// Kurulum kartı FM'yi arayüz thread'inden sorar: uzun bir opdracht (takvim taraması) `request`'in kilidini
/// tutarken bile `fm_exe` beklememeli, yoksa arayüz donar.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn fm_exe_does_not_wait_for_request_lock() {
    let _g = reset(Abi::Msvc);
    let _busy = crate::REQUEST_LOCK.lock().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    // simülasyon thread'e özel: yolu yeni thread'de ver
    std::thread::spawn(move || {
        with(|s| s.fm_exe = Some(r"D:\FM27m.exe".into()));
        tx.send(crate::fm_exe()).ok()
    });
    let got = rx.recv_timeout(std::time::Duration::from_secs(2)).expect("fm_exe kilidi bekledi");
    assert_eq!(got.as_deref(), Some(r"D:\FM27m.exe"));
}

/// Steam 26797085 Windows: profil bilinir ve yazma live test edildi (29 Kas 2026, set_week + undo);
/// ping `known_build == true` vermeli, uygulamanın yazma kilidi bu build için açılır.
#[test]
fn build_26797085_profile_is_write_tested() {
    let id = "PE-6AFF57A2-1849A000";
    let b = game::BUILDS.iter().find(|b| b.id == id).expect("profil yok");
    assert!(b.writes_tested);
    assert_eq!(b.clubs - b.staff, 0x170);
    assert_eq!(game::BUILDS.iter().filter(|b| b.id == id).count(), 1);
    let _g = reset(Abi::Msvc);
    let base = 0x7FF6_0000_0000u64;
    with(|s| s.images.push(Image { path: "game_plugin.dll".into(), id: Some(id.into()), start: base, end: base + 0x1000, segments: Vec::new() }));
    let p = call(json!({"cmd": "ping"})).unwrap();
    assert_eq!(p["known_build"], true);
    assert_eq!(p["build_label"], "Steam 26797085 Windows");
    assert_eq!(p["statics"], "profile");
}

/// Steam 27314995 Windows (FM 27.2.1): yazma live test edildi (26 Ara 2026, set_week + undo);
/// ping `known_build == true` vermeli, uygulamanın yazma kilidi bu build için açılır.
#[test]
fn build_27314995_windows_profile_is_write_tested() {
    let id = "PE-6B1BD38E-188FF000";
    let b = game::BUILDS.iter().find(|b| b.id == id).expect("profil yok");
    assert!(b.writes_tested);
    assert_eq!(b.clubs - b.staff, 0x170);
    assert_eq!(game::BUILDS.iter().filter(|b| b.id == id).count(), 1);
    let _g = reset(Abi::Msvc);
    let base = 0x7FF6_0000_0000u64;
    with(|s| s.images.push(Image { path: "game_plugin.dll".into(), id: Some(id.into()), start: base, end: base + 0x1000, segments: Vec::new() }));
    let p = call(json!({"cmd": "ping"})).unwrap();
    assert_eq!(p["known_build"], true);
    assert_eq!(p["build_label"], "Steam 27314995 Windows");
    assert_eq!(p["statics"], "profile");
}

/// Laadt een PE-bestand in het gesimuleerde geheugen op zijn ImageBase (zoals Windows het mapt).
fn map_pe(file: &[u8]) -> u64 {
    let u16le = |o: usize| u16::from_le_bytes(file[o..o + 2].try_into().unwrap()) as usize;
    let u32le = |o: usize| u32::from_le_bytes(file[o..o + 4].try_into().unwrap()) as usize;
    let nt = u32le(0x3C);
    let nsec = u16le(nt + 6);
    let opt = nt + 24;
    let opt_size = u16le(nt + 20);
    let base = u64::from_le_bytes(file[opt + 24..opt + 32].try_into().unwrap());
    let size = u32le(opt + 56);
    let headers = u32le(opt + 60);
    let mut img = vec![0u8; size];
    img[..headers].copy_from_slice(&file[..headers]);
    for i in 0..nsec {
        let s = opt + opt_size + i * 40;
        let (vsize, va, rawsize, rawptr) = (u32le(s + 8), u32le(s + 12), u32le(s + 16), u32le(s + 20));
        let n = rawsize.min(vsize.max(rawsize)).min(file.len() - rawptr);
        img[va..va + n].copy_from_slice(&file[rawptr..rawptr + n]);
    }
    with(|s| s.blocks.push(Block { start: base, data: img, private: false }));
    let (segments, id) = mem::pe_layout(base).unwrap();
    with(|s| s.images.push(Image { path: r"C:\fm\game_plugin.dll".into(), id: Some(id), start: base, end: base + size as u64, segments }));
    base
}

#[test]
fn msvc_rtti_on_a_real_dll() {
    let _g = reset(Abi::Msvc);
    map_pe(include_bytes!("../testdata/rtti_test.dll"));
    let img = mem::game_plugin().unwrap();
    assert!(img.segments.iter().any(|s| s.name == ".rdata"));

    let names = rtti::decorated("db", "HUMAN_NON_PLAYER");
    assert_eq!(names[0], ".?AVHUMAN_NON_PLAYER@db@@");
    let vts = rtti::vtables_of(&img, &names);
    assert_eq!(vts.len(), 1, "precies één primaire vtable: {vts:x?}");

    // objecten op de heap herkennen
    let mut h = Heap::new(0x3_0000_0000, 0x1000);
    let obj = h.alloc(0x40);
    h.w64(obj, vts[0]);
    let coach_vts = rtti::vtables_of(&img, &rtti::decorated("db", "PLAYER_AND_NON_PLAYER"));
    assert_eq!(coach_vts.len(), 1);
    let coach = h.alloc(0x40);
    h.w64(coach, coach_vts[0]);
    h.install(true);

    assert_eq!(rtti::class_name(obj).as_deref(), Some(".?AVHUMAN_NON_PLAYER@db@@"));
    assert_eq!(rtti::demangle(".?AVHUMAN_NON_PLAYER@db@@"), "db::HUMAN_NON_PLAYER");
    assert_eq!(rtti::class_name(coach).as_deref(), Some(".?AVPLAYER_AND_NON_PLAYER@db@@"));
    assert_eq!(rtti::instances(&vts, 10), vec![obj]);

    let census: Vec<String> = rtti::census(&img, "PLAYER", 100).into_iter().map(|(n, _)| rtti::demangle(&n)).collect();
    for c in ["db::HUMAN_NON_PLAYER", "db::PLAYER", "db::PLAYER_AND_NON_PLAYER"] {
        assert!(census.iter().any(|n| n == c), "{c} ontbreekt in {census:?}");
    }
    assert!(!census.iter().any(|n| n.contains("OTHER")), "filter werkt");
}

#[test]
fn itanium_names() {
    let _g = reset(Abi::Itanium);
    assert_eq!(rtti::decorated("db", "HUMAN_NON_PLAYER"), vec!["N2db16HUMAN_NON_PLAYERE".to_string()]);
    assert_eq!(rtti::demangle("N2db16HUMAN_NON_PLAYERE"), "db::HUMAN_NON_PLAYER");
}

// ---- spelers verkopen -------------------------------------------------------------------------

/// Zet een klasse met RTTI in het gesimuleerde image zoals de compiler van het platform dat doet,
/// en geeft de vtable. `base` is het begin van het image; de secties komen erbij.
fn fake_class(abi: Abi, base: u64, ns: &str, class: &str) -> u64 {
    match abi {
        Abi::Itanium => {
            let name = format!("N{}{}{}{}E", ns.len(), ns, class.len(), class);
            let mut text = Heap::new(base + 0x10_0000, 0x1000);
            let t = text.alloc(name.len() + 2);
            text.put(t + 1, name.as_bytes());
            let mut data = Heap::new(base + 0x20_0000, 0x1000);
            let ti = data.alloc(16);
            data.w64(ti, 0x1234_5670); // vtable van __class_type_info: doet hier niet ter zake
            data.w64(ti + 8, t + 1);
            let vt_block = data.alloc(48);
            data.w64(vt_block, 0); // offset-to-top
            data.w64(vt_block + 8, ti);
            data.w64(vt_block + 16, 0xAAAA_0000);
            let vt = vt_block + 16;
            with(|s| {
                let img = s.images.iter_mut().find(|i| i.start == base).unwrap();
                img.segments.push(mem::Segment { name: "__TEXT".into(), start: text.start, end: text.start + 0x1000 });
                img.segments.push(mem::Segment { name: "__DATA_CONST".into(), start: data.start, end: data.start + 0x1000 });
            });
            text.install(false);
            data.install(false);
            vt
        }
        Abi::Msvc => {
            let name = format!(".?AV{class}@{ns}@@");
            let mut data = Heap::new(base + 0x10_0000, 0x1000);
            let td = data.alloc(16 + name.len() + 1);
            data.w64(td, 0x7FF0_0000_1000); // vftable van type_info
            data.put(td + 16, name.as_bytes());
            let mut rdata = Heap::new(base + 0x20_0000, 0x1000);
            let col = rdata.alloc(24);
            rdata.w32(col, 1);
            rdata.w32(col + 12, (td - base) as u32);
            rdata.w32(col + 20, (col - base) as u32);
            let vt_block = rdata.alloc(32);
            rdata.w64(vt_block, col);
            rdata.w64(vt_block + 8, 0x7FF0_0000_2000);
            with(|s| {
                let img = s.images.iter_mut().find(|i| i.start == base).unwrap();
                img.segments.push(mem::Segment { name: ".data".into(), start: data.start, end: data.start + 0x1000 });
                img.segments.push(mem::Segment { name: ".rdata".into(), start: rdata.start, end: rdata.start + 0x1000 });
            });
            data.install(false);
            rdata.install(false);
            vt_block + 8
        }
    }
}

struct Market {
    u21_week: u64,
    milan_week: u64,
}

/// Ajax (de menselijke manager) met Wijndal (aanvoerder, ook in de U21-lijst), twee andere spelers
/// en een speler-trainer; AC Milan met een selectie die nog ruimte heeft; een club met een volle
/// selectie; AC Milan Women; en de opstellingen van Ajax en van een nationaal team.
fn build_market(abi: Abi, l: &Layout, base: u64, staff_rva: u64, clubs_rva: u64, date_rva: Option<u64>) -> Market {
    let mut h = Heap::new(0x2_0000_0000, 1 << 20);
    let mut statics = Heap::new(base + (staff_rva & !0xFFF), 0x2000);
    statics.next = 0x2000;

    let finance = |h: &mut Heap, balance: i32, budget: i32| {
        let f = h.alloc(0x900);
        h.put(f + 0x0C, &balance.to_le_bytes());
        h.put(f + 0x7C4, &budget.to_le_bytes());
        h.put(f + 0x808, &900_000i32.to_le_bytes());
        h.put(f + 0x814, &850_000i32.to_le_bytes());
        h.put(f + 0x864, &45.0f32.to_le_bytes());
        h.w8(f + 0x8AD, 15); // de plek van build 26620374; de eigen club hierboven heeft de oude
        f
    };
    let club = |h: &mut Heap, uid: u32, name: &str, fin: u64, women: u8| {
        let c = h.alloc(0x160);
        h.w32(c + 0x0C, uid);
        let n = h.fm_string(name);
        h.w64(c + 0xC0, n);
        h.w64(c + 0x150, fin);
        h.w8(c + 0xB9, women);
        c
    };
    let team = |h: &mut Heap, club: u64| {
        let t = h.alloc(0xB0);
        h.w64(t + 0x30, club);
        t
    };
    // een speler (shift 0x0 of de speler-trainer-shift) bij `team`, met contract
    let player = |h: &mut Heap, team: u64, uid: u32, person: u32, name: &str, shift: u64| {
        let p = h.alloc(0x600);
        h.w64(p + l.p_team, team);
        h.w8(p + l.p_morale, 12);
        let n = h.name(name);
        h.w64(p + l.p_common + shift, n);
        h.w32(p + l.p_uid + shift, uid);
        h.w32(p + l.p_identity + shift + 8, person);
        h.put(p + l.p_value, &8_000_000i32.to_le_bytes());
        let c = h.alloc(0xC8);
        h.w64(p + l.p_contract + shift, c);
        h.w64(c + 0x08, p + l.p_identity + shift);
        h.w64(c + 0x10, team);
        h.w64(c + 0x18, team);
        h.put(c + 0x20, &20_000i32.to_le_bytes());
        h.w8(c + 0x26, 1);
        h.put(c + 0x44, &date_bytes(2024, 183 | 0x4000));
        h.put(c + 0x48, &date_bytes(2029, 181));
        h.put(c + 0x4C, &date_bytes(2024, 183 | 0x4000));
        h.w8(c + 0x57, 0b01);
        h.w8(c + 0x5D, 5);
        (p, c)
    };

    // Ajax
    let fin = finance(&mut h, 25_000_000, 12_000_000);
    let ajax = club(&mut h, 992, "AFC Ajax", fin, 0);
    let senior = team(&mut h, ajax);
    let u21 = team(&mut h, ajax);
    h.list(ajax + 0x18, &[senior, u21]);
    let (wijndal, _) = player(&mut h, senior, 37058888, 5001, "Owen Wijndal", 0);
    let (p3, _) = player(&mut h, senior, 2, 5003, "Davy Klaassen", 0);
    let (p4, _) = player(&mut h, senior, 3, 5004, "Daley Blind", 0);
    let (coach, _) = player(&mut h, senior, 4, 5002, "Jordi Cruijff", l.player_coach_shift);
    // de selectie van Ajax: 4 spelers in een blok van 144 bytes, met ruimte om iemand te kopen
    let ajax_block = h.alloc(144);
    for (i, q) in [p3, wijndal, p4, coach].iter().enumerate() {
        h.w64(ajax_block + i as u64 * 8, *q);
    }
    h.w64(senior + 0x38, ajax_block);
    h.w64(senior + 0x40, ajax_block + 32);
    h.w64(senior + 0x48, ajax_block + 32);
    h.list(u21 + 0x38, &[wijndal]);
    h.w64(senior + 0x88, wijndal + l.p_identity); // aanvoerder
    // de menselijke manager
    let human = h.alloc(0x600);
    let hc = h.alloc(0x80);
    h.w64(human + l.staff_contract + l.human_shift, hc);
    h.w64(hc + 0x08, human + l.staff_identity + l.human_shift);
    h.w64(hc + 0x10, senior);
    let staff = h.alloc(16);
    h.w64(staff, human);
    statics.w64(base + staff_rva, staff);
    statics.w64(base + staff_rva + 8, staff + 16);
    // soort team en leeftijdsgrens; een kalender voor het eerste elftal en een eigen voor de jeugd
    h.w8(senior + 0x2C, 100);
    h.w8(u21 + 0x28, 10);
    h.w8(u21 + 0x2C, 21);
    let calendar = |h: &mut Heap, team: u64, code: u16| {
        let tb = h.alloc(0x100);
        h.w64(tb, team);
        let mut weeks = Vec::new();
        for w in 0..2u16 {
            let rec = h.alloc(0x60);
            h.put(rec + 0x0C, &date_bytes(2027, 74 + 7 * w));
            for d in 0..7u64 {
                for k in 1..4u64 {
                    h.w16(rec + 0x10 + d * 8 + k * 2, code);
                }
            }
            weeks.push(rec);
        }
        h.list(tb + 0x28, &weeks);
        weeks[1]
    };
    calendar(&mut h, senior, 300);
    let u21_week = calendar(&mut h, u21, 301);
    let sched = h.alloc(0xA0);
    h.put(sched + 0x94, &date_bytes(2027, 76));
    h.w64(senior + 0xA0, sched);
    if let Some(rva) = date_rva {
        let mut d = Heap::new(base + (rva & !0xFFF), 0x1000);
        d.next = 0x1000;
        d.put(base + rva, &date_bytes(2027, 76));
        d.install(false);
    }

    // AC Milan: selectie van 3 in een blok van 144 bytes (ruimte voor 18)
    let milan_fin = finance(&mut h, 100_000_000, 30_000_000);
    let milan = club(&mut h, 45, "AC Milan", milan_fin, 0);
    let ms = team(&mut h, milan);
    h.list(milan + 0x18, &[ms]);
    // een tweede menselijke manager in dezelfde save, bij Milan
    let human2 = h.alloc(0x600);
    let hc2 = h.alloc(0x80);
    h.w64(human2 + l.staff_contract + l.human_shift, hc2);
    h.w64(hc2 + 0x08, human2 + l.staff_identity + l.human_shift);
    h.w64(hc2 + 0x10, ms);
    h.w64(staff + 8, human2);
    let milan_week = calendar(&mut h, ms, 302);
    h.w64(ms + 0xA0, sched);
    let block = h.alloc(144);
    for i in 0..3u64 {
        let (q, _) = player(&mut h, ms, 100 + i as u32, 6000 + i as u32, &format!("Milan player {i}"), 0);
        h.put(q + l.p_value, &(12_000_000i32 - i as i32 * 1_000_000).to_le_bytes());
        h.w64(block + i * 8, q);
    }
    h.w64(ms + 0x38, block);
    h.w64(ms + 0x40, block + 24);
    h.w64(ms + 0x48, block + 24);
    // een club met een volle selectie: na de capaciteit staat iets anders
    let full_fin = finance(&mut h, 1_000_000, 0);
    let full = club(&mut h, 77, "Volle Club", full_fin, 0);
    let fs = team(&mut h, full);
    h.list(full + 0x18, &[fs]);
    let fblock = h.alloc(144);
    let (q, _) = player(&mut h, fs, 200, 7000, "Full player", 0);
    h.w64(fblock, q);
    h.w64(fblock + 8, 0xDEAD_BEEF_0000);
    h.w64(fs + 0x38, fblock);
    h.w64(fs + 0x40, fblock + 8);
    h.w64(fs + 0x48, fblock + 8);
    let inter = club(&mut h, 46, "FC Internazionale Milano", 0, 0);
    let women = club(&mut h, 47, "AC Milan Women", 0, 1);
    let wt = team(&mut h, women);
    h.list(women + 0x18, &[wt]);
    h.list(wt + 0x38, &[]);
    let clubs = h.alloc(5 * 8);
    for (i, c) in [ajax, milan, full, inter, women].iter().enumerate() {
        h.w64(clubs + i as u64 * 8, *c);
    }
    statics.w64(base + clubs_rva, clubs);
    statics.w64(base + clubs_rva + 8, clubs + 40);

    // opstellingen: die van Ajax, die van een nationaal team, en een vrijgegeven blok
    let vt = fake_class(abi, base, "simatch", "PREPARED_TACTICS_CREATOR_ARRAY");
    let selection = |h: &mut Heap, ids: &[u32], sound: bool, block: u64| {
        let o = h.alloc(0x90);
        h.w64(o, vt);
        if sound {
            let a = h.alloc(8);
            h.w64(a, block);
            h.w64(o + 8, a);
            h.w64(o + 16, a + 8);
            h.w64(o + 24, a + 8);
        }
        for i in 0..26u64 {
            h.w32(o + 0x28 + i * 4, *ids.get(i as usize).unwrap_or(&u32::MAX));
        }
        o
    };
    // het tactiekblok van Ajax: rolmaskers met bal en zonder bal (Windows 0x158/0x478, Mac 8
    // verder), de stijl, en de tabel die zegt welke plek zonder bal bij een plek met bal hoort
    let block = h.alloc(0x800);
    let d = l.p_positions - 0x148;
    let ip_bits = [12u64, 1, 1, 3, 3, 15, 57, 57, 27, 43, 40];
    let oop_bits = [1u64, 10, 5, 5, 10, 16, 38, 27, 27, 38, 42];
    for i in 0..11u64 {
        h.w64(block + 0x160 - d + i * 0x48, 1 << ip_bits[i as usize] | 1 << 21);
        h.w64(block + 0x480 - d + i * 0x48, 1 << oop_bits[i as usize] | 1 << 22);
    }
    h.put(block + 0x100, b"EGEG");
    h.put(block + 0x7A8 - d, &[0x1B, 0, 3, 2, 4, 1, 5, 7, 8, 6, 9, 10]);
    // Klaassen: natuurlijke aanvallende middenvelder met passing 90 (FM toont 18)
    h.w8(p3 + l.p_positions + 10, 20);
    h.w8(p3 + 0x15E + d, 90);
    let _our_selection = selection(&mut h, &[5003, 5001, 5004, 5002], true, block);
    let _national_selection = selection(&mut h, &[9001, 5001, 9002, 9003, 9004, 9005], true, 0);
    let _freed = selection(&mut h, &[5001, 5003, 5004], false, 0);

    h.install(true);
    statics.install(false);
    Market { u21_week, milan_week }
}

fn run_market(m: &Market) {
    // twee managers in de save en twee teams bij de club: kiezen wat de app bedient
    let t = call(json!({"cmd": "teams"})).unwrap();
    assert_eq!(t["managers"].as_array().unwrap().len(), 2);
    assert_eq!(t["managers"][0], json!({"club_uid": 992, "club": "AFC Ajax", "selected": true}));
    assert_eq!(t["managers"][1]["club"], "AC Milan");
    assert_eq!(t["teams"].as_array().unwrap().len(), 2);
    assert_eq!(t["teams"][0], json!({"index": 0, "kind": 0, "age_limit": 100, "players": 4, "own": true, "selected": true}));
    assert_eq!(t["teams"][1]["age_limit"], 21);
    let first_code = || call(json!({"cmd": "training_weeks"})).unwrap()["weeks"][0]["days"][0][0].clone();
    assert_eq!(first_code(), 300, "eerste elftal");
    assert_eq!(call(json!({"cmd": "training_squad"})).unwrap().as_array().unwrap().len(), 4);
    let t = call(json!({"cmd": "select", "team": 1})).unwrap();
    assert_eq!(t["teams"][1]["selected"], true);
    assert_eq!(first_code(), 301, "kalender van het jeugdteam");
    assert_eq!(call(json!({"cmd": "training_squad"})).unwrap().as_array().unwrap().len(), 1, "jeugdkadro wordt gelezen");
    assert_eq!(call(json!({"cmd": "squad"})).unwrap().as_array().unwrap().len(), 4, "de selectie blijft die van het eerste elftal");
    // schrijven gaat naar het gekozen team (week 2 ligt in de toekomst), en terug met undo
    let week2 = json!({"cmd": "set_week", "start": {"year": 2027, "doy": 81}, "days": vec![[4u16, 5, 1]; 7]});
    assert_eq!(call(week2.clone()).unwrap()["days"], 7);
    assert_eq!(mem::u16_at(m.u21_week + 0x10 + 2), Some(4));
    call(json!({"cmd": "undo"})).unwrap();
    assert_eq!(mem::u16_at(m.u21_week + 0x10 + 2), Some(301));
    // de andere manager: club, selectie en kalender van Milan
    let t = call(json!({"cmd": "select", "club": 45})).unwrap();
    assert_eq!(t["managers"][1]["selected"], true);
    assert_eq!(t["teams"].as_array().unwrap().len(), 1);
    assert_eq!(call(json!({"cmd": "club"})).unwrap()["name"], "AC Milan");
    assert_eq!(first_code(), 302);
    assert_eq!(call(week2).unwrap()["days"], 7);
    assert_eq!(mem::u16_at(m.milan_week + 0x10 + 2), Some(4));
    call(json!({"cmd": "undo"})).unwrap();
    // een club zonder menselijke manager kiezen verandert niets; daarna terug naar Ajax
    assert_eq!(call(json!({"cmd": "select", "club": 77})).unwrap()["managers"][1]["selected"], true);
    call(json!({"cmd": "select", "club": 992})).unwrap();
    assert_eq!(call(json!({"cmd": "club"})).unwrap()["name"], "AFC Ajax");
    assert_eq!(first_code(), 300);

    // de selectie toont waarde, salaris, contract en transferlijst
    let squad = call(json!({"cmd": "squad"})).unwrap();
    let w = squad.as_array().unwrap().iter().find(|p| p["uid"] == 37058888).unwrap();
    assert_eq!(w["value"], 8_000_000);
    assert_eq!(w["wage"], 20_000);
    assert_eq!(w["listed"], 1);
    assert_eq!(w["contract_ends"], json!({"year": 2029, "doy": 181}));
    assert_eq!(squad.as_array().unwrap().iter().find(|p| p["uid"] == 4).unwrap()["player_coach"], true);

    // de tactiek van de club: rollen per plek, de volgorde zonder bal, en attributen en posities
    let t = call(json!({"cmd": "tactics"})).unwrap();
    assert_eq!(t["current"], 0);
    assert_eq!(t["tactics"].as_array().unwrap().len(), 1);
    let tac = &t["tactics"][0];
    assert_eq!(tac["style"], "GEGE");
    let slots = tac["slots"].as_array().unwrap();
    assert_eq!(slots.iter().map(|s| s["ip"].as_u64().unwrap()).collect::<Vec<_>>(), [12, 1, 1, 3, 3, 15, 57, 57, 27, 43, 40]);
    // plek 1 (met bal) hoort bij plek 3 zonder bal: de dekkende centrale verdediger (bit 5)
    assert_eq!((slots[1]["oop"].as_u64(), slots[1]["oop_order"].as_u64()), (Some(5), Some(3)));
    assert_eq!((slots[4]["oop"].as_u64(), slots[4]["oop_order"].as_u64()), (Some(10), Some(1)));
    assert_eq!(slots[0]["uid"], 2, "Klaassen (persoon 5003) staat op de eerste plek");
    assert_eq!(slots[1]["uid"], 37058888);
    assert!(slots[4]["uid"].is_null(), "een lege plek heeft geen speler");
    let k = t["players"].as_array().unwrap().iter().find(|p| p["uid"] == 2).unwrap();
    assert_eq!(k["positions"][10], 20);
    assert_eq!(k["attributes"]["passing"], 18);
    assert_eq!(t["bench"].as_array().unwrap().len(), 0);

}

#[test]
fn teams_and_tactics_on_mac() {
    let _g = reset(Abi::Itanium);
    let base = 0x1_2000_0000u64;
    with(|s| s.images.push(Image { path: "/x/game_plugin".into(), id: Some("F4540355-2186-39CB-9119-C706A6A35346".into()), start: base, end: base + 0x6000_0000, segments: Vec::new() }));
    let m = build_market(Abi::Itanium, &game::MAC, base, 0x56D2E60, 0x56D2FD0, None);
    run_market(&m);
}

#[test]
fn teams_and_tactics_on_windows() {
    let _g = reset(Abi::Msvc);
    let base = 0x7FF6_0000_0000u64;
    with(|s| s.images.push(Image { path: r"C:\fm\game_plugin.dll".into(), id: Some("PE-6AE565AF-1821C000".into()), start: base, end: base + 0x1821_C000, segments: Vec::new() }));
    let m = build_market(Abi::Msvc, &game::WIN, base, 0x5705818, 0x5705988, Some(0x56AF378));
    run_market(&m);
}

/// Een build die de app niet kent (na een FM-patch): de staf- en clublijst en de datum worden
/// zelf opgezocht, zodat de app verbindt; aanpassen blijft uit tot de gebruiker het toestaat.
fn unknown_build_discovers(abi: Abi, l: &'static Layout, base: u64, id: &str, staff_rva: u64, date_rva: u64) {
    with(|s| s.images.push(Image { path: "/x/game_plugin.dll".into(), id: Some(id.into()), start: base, end: base + 0x1900_0000, segments: Vec::new() }));
    let m = build_market(abi, l, base, staff_rva, staff_rva + 0x170, Some(date_rva));
    // de vaste datum is een andere dan die van het team (dag 76): zo is te zien welke gelezen wordt
    assert!(mem::sys::write_raw(base + date_rva, &date_bytes(2027, 80)));
    // een datum die niet bij het team past, dichter bij de verwachte plek: mag niet gekozen worden
    assert!(mem::sys::write_raw(base + date_rva + 8, &date_bytes(2031, 12)));

    let ping = call(json!({"cmd": "ping"})).unwrap();
    assert_eq!(ping["known_build"], false);
    assert_eq!(call(json!({"cmd": "club"})).unwrap()["name"], "AFC Ajax");
    assert_eq!(call(json!({"cmd": "game_date"})).unwrap(), json!({"year": 2027, "doy": 80}));
    let err = game::writes_allowed().unwrap_err();
    assert!(err.contains("getest") || err.contains("tested"), "onbekende build is alleen lezen: {err}");
    assert_eq!(call(json!({"cmd": "ping"})).unwrap()["statics"], "discovered");
    // takvim birkaç geçerli hafta içerse de izin verilmeden set_week reddedilir ve hiçbir şey yazılmaz
    let before = call(json!({"cmd": "training_weeks"})).unwrap();
    let week = &before["weeks"][0];
    let err = call(json!({"cmd": "set_week", "start": week["start"], "days": vec![[4u16, 5, 1]; 7]})).unwrap_err();
    assert!(err.contains("getest") || err.contains("tested"), "izin olmadan yazma yok: {err}");
    assert_eq!(call(json!({"cmd": "training_weeks"})).unwrap()["weeks"], before["weeks"], "takvim değişmemeli");
    call(json!({"cmd": "allow_untested", "on": true})).unwrap();
    assert!(mem::sys::write_raw(base + date_rva, &date_bytes(2027, 76)));
    run_market(&m);
}

#[test]
fn unknown_windows_build_discovers_lists() {
    let _g = reset(Abi::Msvc);
    // Steam Windows houdt de datum 0x564A0 vóór de staflijst; hier 0x40 verschoven
    unknown_build_discovers(Abi::Msvc, &game::WIN, 0x7FF6_0000_0000, "PE-7A000000-19000000", 0x5911858, 0x5911858 - 0x564A0 - 0x40);
}

#[test]
fn unknown_mac_build_discovers_lists() {
    let _g = reset(Abi::Itanium);
    unknown_build_discovers(Abi::Itanium, &game::MAC, 0x1_2000_0000, "00000000-0000-0000-0000-000000000001", 0x5811E98, 0x5811E98 - 0x210E0 + 0x38);
}

/// De builds van 10 en 12 november 2026 zijn bekend, op hun eigen vaste plekken.
#[test]
fn november_builds_are_known() {
    for (abi, l, base, id, staff, date) in [
        (Abi::Msvc, &game::WIN, 0x7FF6_0000_0000u64, "PE-6AF38E5C-185FA000", 0x5820858u64, 0x57CA3B8u64),
        (Abi::Msvc, &game::WIN, 0x7FF6_0000_0000, "PE-6AE8B5A4-17CB9000", 0x5820858, 0x57CA3B8),
        (Abi::Msvc, &game::WIN, 0x7FF6_0000_0000, "PE-6AE8CF77-17969000", 0x53B7E28, 0x53597C8),
        (Abi::Itanium, &game::MAC, 0x1_2000_0000, "A8550B47-FDE0-3D0D-A6CB-1B63DEE8DA19", 0x576EE98, 0x574DDB8),
        (Abi::Itanium, &game::MAC, 0x1_2000_0000, "2A2D0ED6-324E-3D0D-A27D-10AEDBD0E270", 0x576EE98, 0x574DDB8),
    ] {
        let _g = reset(abi);
        with(|s| s.images.push(Image { path: "/x/game_plugin.dll".into(), id: Some(id.into()), start: base, end: base + 0x1900_0000, segments: Vec::new() }));
        let m = build_market(abi, l, base, staff, staff + 0x170, Some(date));
        assert_eq!(call(json!({"cmd": "ping"})).unwrap()["statics"], "profile", "{id}");
        assert_eq!(call(json!({"cmd": "game_date"})).unwrap(), json!({"year": 2027, "doy": 76}), "{id}");
        call(json!({"cmd": "allow_untested", "on": true})).unwrap();
        run_market(&m);
    }
}

/// 27.1–27.2 güncellemelerinin profilleri (FMLibreEditor): build tanınır. Yalnızca Steam 27314995 Windows
/// canlı test edildi; diğerlerinde yazma kilidi açık değildir.
#[test]
fn december_builds_are_known_and_only_27314995_windows_is_write_tested() {
    let new: [(&str, &str, u64, u64); 15] = [
        ("PE-6AF5C68F-18878000", "Steam 26620374 Windows", 0x587B900, 0x58268E0),
        ("864625AF-9AA9-3254-8EC5-47E9D486132A", "Steam 26620374 macOS Intel", 0x5D533B0, 0x5D33710),
        ("PE-6AF5C8C6-179AD000", "Game Pass 0.9.2524.0 Windows", 0x53FAED0, 0x539DD10),
        ("PE-6AF5C793-18095000", "Epic 27.1.0 Windows", 0x587B900, 0x58268E0),
        ("F53EAD40-BD51-307F-9BD8-BA24577BF2AF", "Steam 26797085 macOS arm64", 0x57B3000, 0x5791DC8),
        ("D1D81C1A-44AD-3342-B6D4-B8DDF2EA6B61", "Steam 26797085 macOS Intel", 0x5D4D380, 0x5D2D6F0),
        ("PE-6AFF583B-17624000", "Game Pass 0.9.2562.0 Windows", 0x53F8EF0, 0x539BD10),
        ("PE-6B132166-17FCC000", "Steam 27154886 Windows", 0x58D8710, 0x5883560),
        ("ACF6B30F-5992-3577-A193-257A78A01735", "Steam 27154886 macOS arm64", 0x580F100, 0x57EDE40),
        ("523F319A-C8DA-3ECC-AD7F-BCCFAA17FE67", "Steam 27154886 macOS Intel", 0x5DBD4D0, 0x5D9D7C0),
        ("PE-6B1323E5-17587000", "Game Pass 0.9.2667.0 Windows", 0x545ED40, 0x54019E0),
        ("PE-6B1BD38E-188FF000", "Steam 27314995 Windows", 0x58D9710, 0x5884560),
        ("82818D44-7C55-3BFB-A26A-8A1DCE7805C9", "Steam 27314995 macOS arm64", 0x580F100, 0x57EDE40),
        ("0C3C149C-84F0-3E0D-92F7-773921574D79", "Steam 27314995 macOS Intel", 0x5DBD4D0, 0x5D9D7C0),
        ("PE-6B1BD113-178F4000", "Game Pass 0.9.2701.0 Windows", 0x545ED40, 0x54019E0),
    ];
    for (id, label, staff, date) in new {
        let b = game::BUILDS.iter().find(|b| b.id == id).unwrap_or_else(|| panic!("profil yok: {label}"));
        assert_eq!((b.label, b.staff, b.clubs, b.current_date), (label, staff, staff + 0x170, date), "{label}");
        assert_eq!(b.writes_tested, id == "PE-6B1BD38E-188FF000", "{label}");
    }
    let ids: std::collections::HashSet<&str> = game::BUILDS.iter().map(|b| b.id).collect();
    assert_eq!(ids.len(), game::BUILDS.len(), "build id'leri tekil olmalı");
    assert!(game::BUILDS.iter().all(|b| b.clubs - b.staff == 0x170));
}

/// Test edilmemiş December build'leri (Windows 27.2.0, macOS arm64 27.2.1): vaste plekken uit het profiel;
/// `set_week` izin olmadan yazmaz, izinle yazar.
#[test]
fn untested_december_builds_read_from_profile_and_keep_writes_locked() {
    for (abi, l, base, id, staff, date) in [
        (Abi::Msvc, &game::WIN, 0x7FF6_0000_0000u64, "PE-6B132166-17FCC000", 0x58D8710u64, 0x5883560u64),
        (Abi::Itanium, &game::MAC, 0x1_2000_0000, "82818D44-7C55-3BFB-A26A-8A1DCE7805C9", 0x580F100, 0x57EDE40),
    ] {
        let _g = reset(abi);
        with(|s| s.images.push(Image { path: "/x/game_plugin.dll".into(), id: Some(id.into()), start: base, end: base + 0x1900_0000, segments: Vec::new() }));
        let m = build_market(abi, l, base, staff, staff + 0x170, Some(date));
        // profildeki tarih takımınkinden (gün 76) farklı: hangisinin okunduğu görülsün
        assert!(mem::sys::write_raw(base + date, &date_bytes(2027, 80)));
        let ping = call(json!({"cmd": "ping"})).unwrap();
        assert_eq!(ping["statics"], "profile", "{id}");
        assert_eq!(ping["known_build"], false, "{id}");
        assert_eq!(call(json!({"cmd": "game_date"})).unwrap(), json!({"year": 2027, "doy": 80}), "{id}");
        assert!(mem::sys::write_raw(base + date, &date_bytes(2027, 76)));
        let before = call(json!({"cmd": "training_weeks"})).unwrap();
        let week = &before["weeks"][0];
        let req = json!({"cmd": "set_week", "start": week["start"], "days": vec![[4u16, 5, 1]; 7]});
        let err = call(req.clone()).unwrap_err();
        assert!(err.contains("alleen lezen"), "{id}: {err}");
        assert_eq!(call(json!({"cmd": "training_weeks"})).unwrap()["weeks"], before["weeks"], "{id}: takvim değişmemeli");
        call(json!({"cmd": "allow_untested", "on": true})).unwrap();
        assert!(call(req).unwrap()["days"].as_u64().unwrap() > 0, "{id}");
        call(json!({"cmd": "undo"})).unwrap();
        assert_eq!(call(json!({"cmd": "training_weeks"})).unwrap()["weeks"], before["weeks"], "{id}: undo");
        run_market(&m);
    }
}

// ---- Linux (Proton): /proc ayrıştırma ve yazma kilidi ------------------------------------------

/// Proton altında fm.exe'nin /proc/<pid>/maps'i (kısaltılmış, gerçek biçim): boşluklu yollar,
/// başlık sayfası dosyadan, bölümler anonim (Wine hizasız bölümleri okur), [heap], [vsyscall].
const PROTON_MAPS: &str = "\
140000000-140001000 r--p 00000000 103:02 5242881                    /home/u/.local/share/Steam/steamapps/common/Football Manager 27/fm.exe
140001000-140200000 r-xp 00001000 103:02 5242881                    /home/u/.local/share/Steam/steamapps/common/Football Manager 27/fm.exe
6ffff0000000-6ffff0001000 r--p 00000000 103:02 5242990          /home/u/.local/share/Steam/steamapps/common/Football Manager 27/fm_Data/Plugins/x86_64/game_plugin.dll
6ffff0001000-6ffff8000000 rwxp 00000000 00:00 0
7f0000000000-7f0001000000 rw-p 00000000 00:00 0
7f1000000000-7f1000021000 rw-p 00000000 00:00 0                          [heap]
7f2000000000-7f2000100000 ---p 00000000 00:00 0
7f3000000000-7f3000010000 rw-s 00000000 00:05 1234                       /memfd:wine-mapping (deleted)
7f4000000000-7f4000001000 r--p 00000000 103:02 777                       /usr/lib/x86_64-linux-gnu/libc.so.6
7f4000001000-7f4000100000 r-xp 00001000 103:02 777                       /usr/lib/x86_64-linux-gnu/libc.so.6
7ffd00000000-7ffd00021000 rw-p 00000000 00:00 0                          [stack]
7ffd00100000-7ffd00102000 r-xp 00000000 00:00 0                          [vdso]
ffffffffff600000-ffffffffff601000 --xp 00000000 00:00 0                  [vsyscall]
";

#[test]
fn proc_maps_parsing() {
    use crate::mem::procfs::{self, MapLine};
    let maps = procfs::parse_maps(PROTON_MAPS);
    assert_eq!(maps.len(), 13);
    assert_eq!(
        maps[2],
        MapLine {
            start: 0x6ffff0000000,
            end: 0x6ffff0001000,
            prot: 1,
            shared: false,
            offset: 0,
            path: "/home/u/.local/share/Steam/steamapps/common/Football Manager 27/fm_Data/Plugins/x86_64/game_plugin.dll".into()
        },
        "boşluklu yol tam kalmalı"
    );
    assert_eq!(maps[3].prot, 7);
    assert_eq!(maps[3].path, "");
    assert!(procfs::is_private(&maps[3]) && procfs::is_private(&maps[4]) && procfs::is_private(&maps[5]), "anonim + [heap] = özel bellek");
    assert!(!procfs::is_private(&maps[7]), "paylaşılan memfd özel değil");
    assert!(!procfs::is_private(&maps[8]), "dosya eşlemesi özel değil");
    assert!(procfs::is_private(&maps[10]), "[stack] (Windows'ta da MEM_PRIVATE)");
    assert!(procfs::is_kernel(&maps[11]) && procfs::is_kernel(&maps[12]));
    assert_eq!(maps[6].prot, 0, "rezerve alan okunamaz");
    assert!(procfs::maps_game_plugin(&maps));
    assert!(!procfs::maps_game_plugin(&maps[..2]));

    // görüntüler: offset 0 satırı başlangıç; aynı dosyanın devam satırları sonu uzatır
    let imgs = procfs::file_images(&maps);
    let names: Vec<&str> = imgs.iter().map(|(p, _, _)| procfs::file_name(p)).collect();
    assert_eq!(names, ["fm.exe", "game_plugin.dll", "memfd:wine-mapping", "libc.so.6"]);
    assert_eq!((imgs[0].1, imgs[0].2), (0x140000000, 0x140200000));
    assert_eq!((imgs[1].1, imgs[1].2), (0x6ffff0000000, 0x6ffff0001000), "anonim bölümler SizeOfImage ile eklenir");
    assert_eq!(procfs::parse_maps("bozuk satır\n\n").len(), 0);
}

#[test]
fn proc_fm_process_detection() {
    use crate::mem::procfs;
    // modern Wine: comm = fm.exe, argv[0] = Windows yolu
    assert!(procfs::is_fm_process("fm.exe\n", b"C:\\Program Files\\fm.exe\0"));
    assert!(procfs::is_fm_process("FM.EXE", b""));
    // comm başka (kısaltılmış), argv[0] Z: yolu
    assert!(procfs::is_fm_process("wine64-preloade", b"Z:\\home\\u\\Football Manager 27\\fm.exe\0-foo\0"));
    // eski Wine: argv[0] = wine64-preloader, argv[1] = fm.exe
    assert!(procfs::is_fm_process("wine64-preloade", b"/usr/bin/wine64-preloader\0Z:\\x\\fm.exe\0"));
    // Steam/Proton başlatıcıları sayılmaz
    assert!(!procfs::is_fm_process("python3", b"python3\0/x/proton\0waitforexitandrun\0/x/fm.exe\0"));
    assert!(!procfs::is_fm_process("reaper", b"/x/reaper\0SteamLaunch\0AppId=4530370\0--\0/x/fm.exe\0"));
    assert!(!procfs::is_fm_process("steam", b"/usr/bin/steam\0"));
    assert!(!procfs::is_fm_process("myfm.exe", b"/x/myfm.exe\0"));

    // game_plugin'i yükleyen tercih edilir
    assert_eq!(procfs::choose_fm(&[(100, false), (200, true)]), Some(200));
    assert_eq!(procfs::choose_fm(&[(100, false), (200, false)]), Some(100));
    assert_eq!(procfs::choose_fm(&[]), None);

    // exe yolu: eşlenen dosya, yoksa Z: yolu Linux yoluna
    let maps = procfs::parse_maps(PROTON_MAPS);
    assert_eq!(procfs::fm_exe_path(&maps, b"").as_deref(), Some("/home/u/.local/share/Steam/steamapps/common/Football Manager 27/fm.exe"));
    assert_eq!(procfs::fm_exe_path(&[], b"Z:\\home\\u\\FM27\\fm.exe\0").as_deref(), Some("/home/u/FM27/fm.exe"));
    assert_eq!(procfs::fm_exe_path(&[], b"C:\\Games\\fm.exe\0").as_deref(), Some("C:\\Games\\fm.exe"));
    assert_eq!(procfs::fm_exe_path(&[], b"/x/reaper\0"), None);

    // /proc/<pid>/stat: ad parantez ve boşluk içerebilir; alan 22 = starttime
    let stat = "4242 (fm (x) .exe) S 1 4242 4242 0 -1 4194560 100 0 0 0 5 6 0 0 20 0 30 0 987654 123456 789";
    assert_eq!(procfs::stat_starttime(stat), Some(987654));
    assert_eq!(procfs::stat_starttime("bozuk"), None);
}

/// Linux/Proton: aynı Windows build'i ve profili (etiket aynı), ama yazma Wine altında canlı test
/// edilmedi: `known_build` false, `set_week` `allow_untested` olmadan yazmaz.
#[test]
fn linux_proton_host_keeps_writes_locked() {
    let _g = reset(Abi::Msvc);
    let base = 0x7FF6_0000_0000u64;
    with(|s| {
        s.untested_host = true;
        s.blocks.push(Block { start: base, data: fake_pe_header(base), private: false });
    });
    let (segments, id) = mem::pe_layout(base).unwrap();
    with(|s| s.images.push(Image { path: "/home/u/Football Manager 27/fm_Data/Plugins/x86_64/game_plugin.dll".into(), id: Some(id), start: base, end: base + 0x1821_C000, segments }));
    let w = build_world(&game::WIN, base, 0x5705818, Some(0x56AF378), 0x28);
    let ping = call(json!({"cmd": "ping"})).unwrap();
    assert_eq!(ping["build"], "PE-6AE565AF-1821C000");
    assert_eq!(ping["build_label"], "Steam 26340721 Windows", "Windows profili eşleşir");
    assert_eq!(ping["statics"], "profile");
    assert_eq!(ping["platform"], "windows", "bellek düzeni Windows'unki");
    assert_eq!(ping["host"], "linux-proton");
    assert_eq!(ping["host_writes_tested"], false);
    assert_eq!(ping["known_build"], false, "Linux'ta yazma kilidi açık kalmaz");
    // okuma çalışır, yazma izinsiz reddedilir
    assert_eq!(call(json!({"cmd": "game_date"})).unwrap(), json!({"year": 2027, "doy": 75}));
    let req = json!({"cmd": "set_week", "start": {"year": 2027, "doy": 74}, "days": vec![[4u16, 5, 1]; 7]});
    let err = call(req.clone()).unwrap_err();
    assert!(err.contains("Linux/Proton") && err.contains("alleen lezen"), "{err}");
    let week0 = w.weeks[0];
    assert_eq!(mem::u16_at(week0 + 0x10 + 2 * 8 + 2), Some(300), "hiçbir şey yazılmadı");
    call(json!({"cmd": "allow_untested", "on": true})).unwrap();
    assert_eq!(call(req).unwrap()["days"], 4);
    call(json!({"cmd": "undo"})).unwrap();
}
