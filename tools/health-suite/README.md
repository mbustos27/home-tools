# health-suite

Personal health tools for Windows 11, written in Rust. Everything stays on the PC: no account, no cloud, no telemetry.

## hs-meds: medications and reminders

A small window and a tray icon. Each medication shows when its next dose is due and counts down to it. When a dose comes due,
a Windows notification appears with **Taken**, **Snooze** and **Skip** buttons and stays on screen until one is used.



### What it does

- **Three kinds of schedule.** At set times ("8:00 AM, 8:00 PM"), every few hours counted from the last logged dose, or as needed.
  For as-needed, you can enter your own gap and daily limit; the list shows when those limits allow the next one. It never suggests a dose.
- **A course that ends stops asking.** An every-few-hours medication with no dose logged for a day after it came due shows as paused,
  with no reminders, and starts again at the next logged dose. A clock-time dose likewise stays open for 24 hours.
- **Medication list built in.** Typing a name searches about 20,000 US prescription and over-the-counter drugs (brand and generic,
  strength, form, active ingredients). Picking one fills the name and dose. It works offline: the list is part of the program.
- **Ingredient totals.** For medications picked from the list, each card shows how much of each active ingredient was taken in the
  last 24 hours, across every product that contains it ("Acetaminophen: 1,000 mg in the last 24 h"). You can set your own limit per
  ingredient in Settings and the card marks a total over it. The app has no built-in maximums: label limits differ between products
  and prescriptions.
- **On hand count.** Enter how many you have; each logged dose takes its "how many per dose" off, and undo puts it back. The card
  shows how long that lasts at the schedule ("18 on hand · about 3 days at this schedule, to Tue Dec 29"), marked at 7 days or
  fewer. `meds edit NAME --on-hand 30` starts a new count.
- **Log a dose** with one press, or at another time ("Taken at 7:45 PM"; `745p`, `19:45` and `7:45` all work).
  Every log has Undo. A dose logged from the notification and the window at the same time counts once.
- **Reminders** repeat every 10 minutes, up to 6 times, until answered (both adjustable). Doses that came due while the PC was off
  or asleep arrive as one notification, not a flood.
- **History** of the last 14 days, including clock-time doses that were never logged.
- **Closing the window keeps reminders running** in the tray. Quit from the tray menu or Settings.
- **Light in the background:** the tray and reminders run in their own process (a few MB). The window is a second process that ends when it is closed.
- **Daylight saving and time zones** follow Windows' own settings. "8:00 AM" stays 8:00 AM; "every 8 hours" stays 8 elapsed hours.

### Your data

One SQLite file at `%LOCALAPPDATA%\health-suite\meds.db`. Medication names, doses and notes are encrypted (AES-256-GCM from Windows CNG);
the key is locked to your Windows account with DPAPI. On first start the app shows a **recovery code**: it opens the data on another PC,
after a Windows reinstall, or from a backup copy (Settings > Back up a copy). Without the code, a copy cannot be read.

Each day it runs, the app also keeps a copy in `copies` beside the data file, one for each weekday. If the data file is ever damaged,
the window says so and offers those copies (`meds restore` does the same). They are on the same drive: Back up a copy is for another one.

### Run

```powershell
cargo build --release
.\target\release\hs-meds.exe
```

Options: `--hidden` (start in the tray without opening the window), `--data DIR`, `--theme light|dark`, and for pictures `--screenshot PNG [--demo] [--screen today|history|settings|add]`.

### Command line

`meds.exe` (built next to `hs-meds.exe`) works on the same data, also while the app runs:

```powershell
meds search tylenol 500
meds add --rx 209459 --every 6 --per-dose 2      # code from search; or: meds add "Med A" --times "8:00 AM, 8:00 PM"
meds link "Med A" --rx 197806                    # link a medication added by hand, for ingredient totals
meds today [--json]                              # doses due now or within 12 hours; --json for a launcher
meds list                                        # next due, last dose, 24-hour ingredient totals
meds log Tylenol --at "8:00 AM"                  # or --skip; without --at, now
meds log Tylenol --at "8:00 AM" --date 12/14     # an earlier day: 12/14, 2026-12-14, yesterday; a future time is refused
meds snooze "Med A"                              # quiet the reminder of a dose that is due
meds history --days 3                            # each entry has an id; add a name for one medication
meds undo                                        # the last entry made; meds undo Tylenol, or meds undo --id 12
meds edit "Med A" --dose "2 tablets" --every 8   # changes only what is given; "" empties a field
meds remove "Med A" --yes                        # stop tracking (without --yes it only asks); the history stays
meds settings --snooze-minutes 15 --start-with-windows on   # without options: shows the settings
meds limit acetaminophen 3000                    # your own 24-hour limit; none takes it off
meds backup --to D:\Backups                      # Documents unless --to
meds restore                                     # the weekday copies; meds restore Friday --yes puts one in place
meds notifications                               # open the Windows notification settings
meds quit                                        # stop the app and its reminders
```

`meds --help` lists every option. Changes reach the running app at once. The recovery code is shown only in the app (Settings).

### Medication list source

`crates/hs-meds/data/rxnorm.tsv` comes from NLM's [RxNorm Current Prescribable Content](https://www.nlm.nih.gov/research/umls/rxnorm/docs/prescribe.html)
(public domain, no license needed). To refresh it from a newer monthly release, unzip `rrf/RXNCONSO.RRF` and run
`cargo run --release --example rxnorm_import -- path\to\RXNCONSO.RRF crates\hs-meds\data\rxnorm.tsv`.

Windows notifications need the app to be named once in the current user's registry (`HKCU\Software\Classes\AppUserModelId\HealthSuite.Meds`);
the app does that itself on start. "Start with Windows" in Settings adds or removes a per-user Run entry.

### Build and test

Rust stable. On the GNU toolchain, `gate.ps1` adds WinLibs (gcc, dlltool) to PATH; on MSVC it needs nothing extra.

```powershell
.\gate.ps1
```

The gate runs `cargo fmt --check`, clippy with warnings as errors, and all tests. The tests drive the real window (egui_kittest): they find
buttons by their text, click and type, and check what is on screen, with a fake clock and a fake notifier, so no real notification appears.

## hs: appointments and coverage search

A command-line tool next to hs-meds. Many health plans have no appointments API, so visits are typed in or read from pasted text, and leave as an .ics calendar file.

```powershell
hs appt add --date 12/20 --time 3:30pm --what "Dermatology" --where "Bldg B"   # --minutes 30, --notes "..."
hs appt list            # upcoming, soonest first; --all includes past visits
hs appt paste --clipboard              # reads a copied confirmation email or text and shows what it found
hs appt paste --clipboard --save       # adds it; or: hs appt paste --file mail.txt --time 8am --save
hs appt edit 3 --time 4pm              # changes only what is given: --date --time --what --where --minutes --notes
hs appt rm 3            # by the number in the list
hs appt export --out kp.ics   # open the file to add the visits to Windows Calendar, Outlook or Google Calendar
hs cover add "C:\path\to\2026-EOC.pdf"   # your plan's Evidence of Coverage, from myplan.example
hs cover search physical therapy           # pages that mention every word, with page numbers
hs cover page 2026-EOC 42                  # the whole text of one page
hs cover list / hs cover rm <name>
```

Times: `3:30 PM`, `330p`, `15:30`, `noon`; `3:30` with no AM/PM is refused. Dates: `12/20` (the next Dec 20), `2026-12-20`, `today`, `tomorrow`.

`hs appt paste` looks for a date, a time with AM/PM, a length, and labeled lines (Department, Provider, Location). A missing date or time is
reported and nothing is saved; flags fill or correct any field. With no length in the text it uses 30 minutes and says so.
"3:30 - 4:00 PM" gives the start and the length. "Arrive 15 minutes early" is not a length, and a check-in time is used only when the text
has no other time.
Dates in email headers (From, Sent, "On ..., X wrote:") are not used; a date in the Subject is used only when the body has none. When the
text holds more than one possible visit, it lists them and saves nothing until `--date` (or `--time`, for one day) picks one.
Text can also be piped in (`Get-Clipboard | hs appt paste`), but Windows PowerShell 5.1 turns accented letters into `?` on the way;
`--clipboard` and `--file` (UTF-8, or UTF-16 with a byte order mark) keep them.

**Data.** `%LOCALAPPDATA%\health-suite\appts.db`: what, where and notes are encrypted with the same data key as hs-meds, so the hs-meds
recovery code covers both. Date, time and length are plain so lists sort without the key. `coverage.db` holds the plan PDF text unencrypted
(plan documents are public). Scanned PDFs with no text layer need OCR first.
