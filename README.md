<p align="center">
  <a href="README.md">English</a> · <a href="README.tr.md">Türkçe</a>
</p>

<p align="center">
  <img src="docs/images/icon.png" width="104" height="104" alt="FM27 Training Assistant icon">
</p>

<h1 align="center">FM27 Training Assistant</h1>

<p align="center">
  A no-cheat desktop training assistant for Football Manager 27 that reads your team's tactical gaps, builds tailored schedules, and keeps individual workloads safe.
</p>

<p align="center">
  <img alt="Version" src="https://img.shields.io/github/v/release/cilek14/fm27-trainer?color=10b981">
  <img alt="Windows" src="https://img.shields.io/badge/Windows-10%2F11-0078D4?logo=windows">
  <img alt="macOS" src="https://img.shields.io/badge/macOS-13%2B%20Universal-111111?logo=apple">
  <img alt="License" src="https://img.shields.io/badge/license-GPL--3.0-blue">
</p>

<p align="center">
  <strong>Download:</strong>
  <a href="https://github.com/cilek14/fm27-trainer/releases/latest/download/FM27-Training-Assistant-Windows.zip"><strong>Windows (.zip)</strong></a>
  &nbsp;·&nbsp;
  <a href="https://github.com/cilek14/fm27-trainer/releases/latest/download/FM27-Training-Assistant-macOS.dmg"><strong>macOS (.dmg)</strong></a>
  &nbsp;·&nbsp;
  <a href="https://buymeacoffee.com/cilek14">☕ Buy Me a Coffee</a>
</p>

<p align="center">
  <sub>Supported UI languages: English · Türkçe · Deutsch · Nederlands · Français · Italiano · Español</sub>
</p>

---

<p align="center">
  <img src="docs/images/home-en.png" alt="FM27 Training Assistant — This week screen" width="92%">
</p>

<!-- docs/images/demo.gif -->

## How it works

Everything lives in five focused views (**This week**, **Team analysis**, **Calendar**, **Players**, **Tactics**) and works in three steps:

### 1. Read

Open FM27 and load your save — the app captures all 4 Tactical Effectiveness components, 17 underlying factors, squad condition, tactical bottlenecks, and active youth squads.
Readings are saved per club so you can track `▲/▼` progress and the trend chart across your save (`Settings` remembers your club history).

<p align="center">
  <img src="docs/images/overview-en.png" alt="Team analysis — 4 components, trend chart, and 17 aligned factors" width="90%">
</p>

### 2. Plan

Pick your tactic style (`Auto (balanced)`, `Gegenpress`, `Possession`, `Wing & fast attack`, `Low block & counter`), special camp mode (`Standard (auto)`, `Pre-season fitness`, `Player development`, `Derby / final prep`), and pre-season intensity (`Heavy`, `Balanced`, `Tactical`) across all 59 official FM27 training sessions.
Busy 2+ match weeks or low squad condition automatically add extra rest, while First Team and U18/U19/U21/U23/B squads get dedicated schedules and **Academy Dev Mode**.

<p align="center">
  <img src="docs/images/calendar-en.png" alt="Calendar — weekly and seasonal schedule synced with FM27" width="90%">
</p>

### 3. Apply and protect

Write the generated week into FM27's calendar with one click, and enable **Auto-keep on plan** so any assistant manager override is restored automatically.
Semi-pro clubs: FM's locked *None* slots are left alone by default; the opt-in **Settings → Planner → Also write to semi-pro off days ("None" slots)** writes there too. That is not possible by hand in FM and goes beyond the no-cheat rule; whether those sessions actually train players is unmeasured.
On **Players** and **Tactics**, apply injury-safe individual intensity (`Protective` / `Balanced` / `Development`), natural-position **Additional Focus**, and optional In-Possession / Out-of-Possession tactic role sync.

<p align="center">
  <img src="docs/images/players-en.png" alt="Players — condition, injury risk, recommended intensity, and Additional Focus" width="90%">
</p>

> **What's new in v1.5.0:** Full support for Youth & Reserve teams (`U18/U19/U21/U23/B`) with Academy Dev Mode, interactive Pre-season & fitness camp intensity choice, Individual Intensity + position-aware Additional Focus + optional tactic role sync, and a redesigned UI.

---

## Is it a cheat?

**No.** Every action performed by FM27 Training Assistant mirrors manual training decisions available inside the game:

| ✅ What it does | ❌ What it never does |
|---|---|
| Writes weekly training sessions into FM27's calendar | Never boosts player attributes (CA/PA, pace, etc.) |
| Sets Individual Intensity, Additional Focus & optional role training via native UI events | Never edits morale, condition, fatigue, match sharpness, or tactical understanding |
| Reads squad, fixtures, age, condition, and attributes **read-only** | Never touches budgets, transfers, injuries, or bans |

One exception, off by default: the optional **Also write to semi-pro off days ("None" slots)** setting writes into slots FM locks for semi-pro clubs, which goes beyond what you can do by hand in the game.

---

## Install

### Windows (10 / 11)

1. Download [**FM27-Training-Assistant-Setup.exe**](https://github.com/cilek14/fm27-trainer/releases/latest/download/FM27-Training-Assistant-Setup.exe) and run it. It installs the app for your user (no admin rights), adds a Start menu shortcut and opens the app.
2. *(Recommended — game plugin)* If **BepInEx 6 (Unity IL2CPP)** is installed in FM27, the app finds your FM27 folder (Steam or Game Pass) and installs the game plugin (`FM27Trainer.Bridge.dll`) by itself — close FM27 first. It also keeps the plugin up to date with every app update. If BepInEx is missing, the app tells you and links to these instructions.
3. Load your save in FM27 — the app connects automatically and reads Tactical Effectiveness and individual training without opening those screens.

> Prefer no installer? [**FM27-Training-Assistant-Windows.zip**](https://github.com/cilek14/fm27-trainer/releases/latest/download/FM27-Training-Assistant-Windows.zip) is the same app as a portable exe; it installs the game plugin the same way.
> Windows SmartScreen may warn because the app is not code-signed: choose **More info → Run anyway**.
> Without the BepInEx plugin, Team analysis falls back cleanly to Windows screen text recognition.

### macOS (13+ Ventura or newer — Apple Silicon & Intel Universal)

1. Download [**FM27-Training-Assistant-macOS.dmg**](https://github.com/cilek14/fm27-trainer/releases/latest/download/FM27-Training-Assistant-macOS.dmg) and drag **`FM27 Training Assistant.app`** into **Applications**.
2. Because the app is open-source and not notarized with a paid Apple Developer ID, run this once in Terminal after moving it to Applications (or use **System Settings → Privacy & Security → Open Anyway**):
   ```bash
   xattr -cr "/Applications/FM27 Training Assistant.app"
   ```
3. The macOS build ships with `libfm27_agent.dylib` and native Apple Vision screen reading. If using screen capture fallback, enable `FM27 Training Assistant` under **System Settings → Privacy & Security → Screen Recording**.

---

## Compatibility

| Store / Platform | Read data | Write training plan | Notes |
|---|---|---|---|
| **Steam (Windows)** | Tested | Tested | Tested builds: `26340721`, `26385295`, `26577676`, `26797085`, `27314995` (FM27 27.2.1) (`writes_tested: true` in `agent/src/game.rs`). On `27314995` one calendar session was written, read back and undone; it was not checked on FM's training screen or after advancing or reloading the save, and the BepInEx bridge was not tested on it. Other newer builds and unknown builds stay read-only until allowed (see below) |
| **Game Pass / Xbox app (Windows)** | Tested | On (not live tested) | Live read verified. Writing on for `0.9.2409.0` and `0.9.2435.0` (locations from FMLibreEditor, not live tested by us); newer builds locked |
| **Steam (macOS Apple Silicon)** | Tested | Tested | Verified on builds `26340721`, `26577676`, `26620374` (`26385295` and newer builds untested / read-only) |
| **Steam (macOS Intel)** | Untested | Untested (read-only by default) | All Intel builds mark `writes_tested: false` |

**Recognised but not tested** (up to FM27 27.2.1, 15 Dec 2026; locations from [FMLibreEditor](https://github.com/tozmoz/FMLibreEditor), neither reading nor writing tried by us, writing locked by default):

- Steam Windows: `26620374`, `27154886`
- Game Pass / Xbox app: `0.9.2524.0`, `0.9.2562.0`, `0.9.2667.0`, `0.9.2701.0`
- Epic Games (Windows): `27.1.0`
- macOS Apple Silicon: `26797085`, `27154886`, `27314995`
- macOS Intel: `26620374`, `26797085`, `27154886`, `27314995`

On any FM version that has not been tested (recognised as above, or unknown after a new patch) the app can still read your data and produce a plan, but nothing is written to FM: calendar writing, auto-keep and individual intensity stay off (the Calendar page shows *Untested FM build*) until you turn on **`Allow writes on untested FM build`** under **`Settings → FM connection`** (it stays on until you turn it off; back up your save first). Once on, the app writes only after checking the calendar structure and the old value of every day it changes. The calendar is written week by week: a failed week is rolled back and writing stops there; weeks already written stay.

---

## Troubleshooting

### Not connecting checklist

1. Make sure **FM27 is running** and a **save is actively loaded** (not on the start menu).
2. Open the **Tactical Effectiveness** breakdown screen in FM27 at least once.
3. If using the optional game plugin on Windows, open **Settings → Game plugin** (or the connect steps): it shows the FM27 folder, whether BepInEx is installed and whether the plugin is up to date. Close FM27 so the app can install or update it, then start FM27 again.
4. For youth/reserve schedules (`U18/U19/U21/U23/B`), confirm you hold training responsibility for that squad under **Staff → Responsibilities** inside FM27.

### Sending diagnostic files

If something fails to read or looks wrong, attach these files from your app data folder (also shown with a one-click **Open folder** button in **`Settings → Folders`**):

- `last-analysis.txt`
- `last-breakdown.png`
- `last-capture.png`

Folder locations:
- **Windows:** `%APPDATA%\FM27 Trainer` (`C:\Users\<user>\AppData\Roaming\FM27 Trainer`)
- **macOS:** `~/Library/Application Support/FM27 Trainer`

👉 [**Open a bug report on GitHub**](https://github.com/cilek14/fm27-trainer/issues/new)

---

## FAQ

<details>
<summary><strong>Windows Defender / my browser shows a virus warning</strong></summary>

This is a **false positive**. The Windows executable is unsigned and uses Win32 APIs to attach to `fm.exe` and read training/squad memory — heuristics that Defender and Chromium browsers commonly flag on open-source game tools without a paid EV code-signing certificate. You can inspect the entire Rust and C# source code in this repository, build from source yourself, or verify downloads against `SHA256SUMS.txt` on each release. If Defender quarantines the archive, add an exclusion for the extracted folder in **Windows Security → Virus & threat protection**.

</details>

<details>
<summary><strong>SmartScreen: "Windows protected your PC"</strong></summary>

Because the binary is not signed with an Authenticode certificate, Windows SmartScreen asks for confirmation on first run. Click **More info**, verify the file name (`FM27 Training Assistant.exe`), and click **Run anyway**.

</details>

<details>
<summary><strong>Will this corrupt my save file?</strong></summary>

Before anything is written to FM27's calendar, the app validates the week layout, session IDs, and original memory bytes, and automatically reverts if a check fails. Changes stay in memory only until you click **Save** inside Football Manager — though keeping a backup before major pre-season writes is always good practice.

</details>

<details>
<summary><strong>macOS shows "developer cannot be verified" (Gatekeeper)</strong></summary>

macOS applies a quarantine attribute to `.dmg`/`.app` bundles downloaded from the internet without Apple notarization. After dragging the app into `/Applications`, run `xattr -cr "/Applications/FM27 Training Assistant.app"` once in Terminal or click **Open Anyway** in **System Settings → Privacy & Security**.

</details>

<details>
<summary><strong>Why doesn't it force every player into their tactic role by default?</strong></summary>

Versatile squad players covering secondary positions shouldn't be pushed into training roles that clash with their best attributes. By default, **Players** recommends **Additional Focus** for each player's natural position and weakest key attributes (avoiding heavy physical drills for injured or `32+` veterans). If you want tactic role training synced too, enable In-Possession / Out-of-Possession role sync explicitly in the Players view.

</details>

<details>
<summary><strong>What happens when FM27 gets a game update?</strong></summary>

A new FM build has not been tested, so the app treats it as untested: it still reads your data and plans, but writes nothing to FM (calendar, auto-keep, individual intensity) until you turn on **Allow writes on untested FM build** in **Settings → FM connection**. This lock applies to every untested build, recognised or not, not only when a check fails. With the setting on, every write is still validated first.

</details>

---

<details>
<summary><strong>For developers</strong></summary>

```bash
# Desktop app & agent tests (Rust)
cargo test --workspace
cargo build --release -p fm27-trainer

# macOS Universal .app & .dmg bundle (run on macOS)
./release.sh

# Optional BepInEx 6 IL2CPP bridge (.NET 6 / .NET 8 SDK; requires a local FM27 + BepInEx interop install)
dotnet build bridge/FM27Trainer.Bridge.csproj -c Release -p:FM27Dir="PATH_TO_FM27"
```

| Path | Contents |
|---|---|
| `app/` | Desktop app: planner, calendar, history trend chart, individual & tactics views |
| `agent/` | Read-only FM27 memory reader + structurally verified training-calendar writer |
| `bridge/` | Optional BepInEx 6 IL2CPP plugin (`v0.9.2`, built into `bridge/dist/` and embedded in the app): exact tactical data + intensity/focus/role events |

Technical notes: [docs/TECHNICAL.md](docs/TECHNICAL.md)

</details>

## Credits and license

- License: [GNU General Public License v3.0 (GPL-3.0)](LICENSE)
- Original upstream project: [SemHiel2003/fm27-trainer](https://github.com/SemHiel2003/fm27-trainer) by **Sem Hiel** — full notice in [LICENSE-UPSTREAM-MIT](LICENSE-UPSTREAM-MIT).
- Research & layouts: FMSuperScout, FMLibreEditor, fm-lens, fmsave. Font: Inter (SIL OFL). Icons: Phosphor (MIT). See [THIRD_PARTY.md](THIRD_PARTY.md).
