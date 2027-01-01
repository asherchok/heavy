//! Sharing iOS simulators and Android emulators between sessions: who has which one, and who is coming back.
//!
//! Heavy only ever closes simulators it opened for an agent. Ones the user opened have no row here
//! and are never touched. While it has any open, a small helper (`heavy sim tidy`) closes unused ones.
use crate::android;
use crate::config::Config;
use crate::jobs::{footprint, missing, overdue, sleep, EX_CANCELLED, EX_DEADLOCK, EX_DECISION};
use crate::snapshot::{agent_of, session_names};
use crate::store::{now, Store, Tx};
use crate::sys::{self, Procs};
use crate::{ago, gb, say, session_id, Res, EX_USAGE};
use clap::Subcommand;
use rusqlite::{params, Row};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Instant;

pub const EX_BUSY: i32 = 6;
/// What closing an idle simulator gives back, at least.
const FREED_MB: f64 = 1.5 * 1024.0;
/// Reserved for a simulator that is about to open: about 1.2 GB idle, more with an app running.
const SIM_MB: f64 = 3.0 * 1024.0;
/// A Watch is much smaller: 0.7 to 1.1 GB with an app running.
const WATCH_MB: f64 = 1.5 * 1024.0;
/// A new simulator keeps growing for a while, so its reservation is counted for this long.
const WARM_UP: f64 = 60.0;
const MAX_BACK: f64 = 30.0 * 60.0;
/// A finished simulator nobody wants is closed after this long, or sooner when memory is short.
const IDLE_ROOMY: f64 = 600.0;
const IDLE_TIGHT: f64 = 30.0;
/// In use this long without a word: a waiting session may ask the user about it.
const LONG_USE: f64 = 3600.0;

#[derive(Subcommand)]
pub enum SimCmd {
    /// Get a simulator or Android emulator to use; prints its UDID or serial. Reuses a free one, or opens one if there is room
    Get {
        /// Model, such as "iPhone 17 Pro", "iPad", "Apple Vision Pro", "android", "android tablet" or "Pixel 9", or the
        /// name or UDID of one you had before. Leave out if any iPhone works (any Android phone, where there are no iPhones)
        #[arg(long)]
        device: Option<String>,
        /// OS version, such as 27.2, or an Android version or API level. Leave out if any version works
        #[arg(long)]
        os: Option<String>,
        /// Wait until one is free (run this in the background)
        #[arg(long)]
        wait: bool,
        /// Get a second one even though this session already has a match
        #[arg(long)]
        another: bool,
    },
    /// Say you have finished with a simulator, or when you will be back
    Done {
        udid: String,
        /// Coming back within this time, such as 20m (30m at most): keep it open
        #[arg(long, value_parser = parse_back)]
        back: Option<f64>,
        /// With --back: nobody else may use it meanwhile, because its state matters
        #[arg(long, requires = "back")]
        reserve: bool,
        /// Close it now
        #[arg(long, conflicts_with = "back")]
        close: bool,
        /// Release another session's simulator (user's call only)
        #[arg(long)]
        user_said_so: bool,
    },
    /// Show open simulators, who has them and who is coming back
    List {
        #[arg(long)]
        json: bool,
    },
    /// The user wants this one: Heavy will never close it or lend it out
    Keep { udid: String },
    /// Show recent simulator decisions and why they were made
    Log,
    #[command(hide = true)]
    Tidy,
}

fn parse_back(text: &str) -> Result<f64, String> {
    let t = text.trim().to_lowercase();
    let (n, unit) = match (t.strip_suffix('m'), t.strip_suffix('h')) {
        (Some(n), _) => (n, 60.0),
        (_, Some(n)) => (n, 3600.0),
        _ => (t.as_str(), 60.0),
    };
    match n.trim().parse::<f64>() {
        Ok(v) if v > 0.0 && v.is_finite() => Ok(v * unit),
        _ => Err("use a time such as 20m".into()),
    }
}

#[derive(Clone, Serialize)]
pub struct Device {
    pub udid: String,
    pub name: String,
    pub os: String,
    pub booted: bool,
    pub off: bool,
    /// Has the plain model name. Renamed ones are someone's own setup, used only when named exactly.
    /// Android's always have names of their own, so those go by model and shape instead.
    pub standard: bool,
    pub android: bool,
    /// Reserved while it opens.
    pub mb: f64,
    pub model: String,
    /// Android Studio's name for it.
    pub label: String,
    pub shape: &'static str,
    /// What adb calls an open Android one, such as emulator-5584.
    pub serial: Option<String>,
}

/// What Heavy knows about a simulator it opened or lent out.
#[derive(Clone, Serialize)]
pub struct Claim {
    pub udid: String,
    pub name: String,
    pub os: String,
    /// Heavy opened it, so Heavy may close it.
    pub opened: bool,
    /// booting, in_use, away (coming back), done, closing
    pub state: String,
    pub session: String,
    agent: i32,
    agent_start: String,
    pub since: f64,
    pub until: Option<f64>,
    pub shared: bool,
    booted_at: f64,
    /// Someone who lent it out and is expected back.
    pub back_session: Option<String>,
    pub back_until: Option<f64>,
    mb: f64,
    pub serial: Option<String>,
    adb: Option<String>,
}

impl Claim {
    fn read(r: &Row) -> rusqlite::Result<Claim> {
        Ok(Claim {
            udid: r.get("udid")?, name: r.get("name")?, os: r.get("os")?, opened: r.get("opened")?,
            state: r.get("state")?, session: r.get("session")?, agent: r.get("agent")?,
            agent_start: r.get("agent_start")?, since: r.get("since")?, until: r.get("until")?,
            shared: r.get("shared")?, booted_at: r.get("booted_at")?, back_session: r.get("back_session")?,
            back_until: r.get("back_until")?,
            // Only Android's table has these.
            mb: r.get("mb").unwrap_or(0.0), serial: r.get("serial").unwrap_or(None), adb: r.get("adb").unwrap_or(None),
        })
    }

    pub fn android(&self) -> bool {
        self.serial.is_some()
    }

    fn table(&self) -> &'static str {
        table(self.android())
    }

    /// Android's go by name as well as by serial.
    fn is(&self, id: &str) -> bool {
        self.udid.eq_ignore_ascii_case(id) || self.serial.as_ref().is_some_and(|s| s.eq_ignore_ascii_case(id))
    }

    /// What to call it when using it.
    fn id(&self) -> &str {
        self.serial.as_ref().unwrap_or(&self.udid)
    }

    fn held(&self) -> bool {
        matches!(self.state.as_str(), "booting" | "in_use" | "closing") || (self.state == "away" && !self.shared)
    }

    pub fn describe(&self, names: &HashMap<String, String>) -> String {
        let who = |id: &str| names.get(id).map_or("an ended session".to_string(), |n| format!("\"{n}\""));
        let minutes = |t: f64| format!("{}m", ((t - now()) / 60.0).ceil().max(1.0));
        let mut text = match self.state.as_str() {
            "booting" => format!("starting up for {}", who(&self.session)),
            "in_use" => format!("in use by {} for {}", who(&self.session), ago(self.since)),
            "closing" => "closing".into(),
            "away" => format!("{} is due back within {}, {}", who(&self.session),
                              minutes(self.until.unwrap_or(0.0)),
                              if self.shared { "others may use it" } else { "reserved" }),
            _ => format!("free for {}", ago(self.since)),
        };
        if let (Some(s), Some(t)) = (&self.back_session, self.back_until.filter(|t| *t > now())) {
            text += &format!("; {} expects it back within {}", who(s), minutes(t));
        }
        text
    }
}

fn simctl(cfg: &Config) -> Command {
    let mut c = match &cfg.simctl {
        Some(fake) => Command::new(fake),
        None => {
            let mut c = Command::new("/usr/bin/xcrun");
            c.arg("simctl");
            c
        }
    };
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c
}

/// Android's have a table of their own: a Heavy from before they were shared would take them for closed simulators.
fn table(android: bool) -> &'static str {
    if android { "droids" } else { "sims" }
}

/// Whether Xcode's simulators are installed. Looks for the tool first, since without Xcode, running it opens a window.
pub fn has_apple(cfg: &Config) -> bool {
    if cfg.simctl.is_some() || !cfg!(target_os = "macos") {
        return cfg.simctl.is_some();
    }
    let chosen = std::env::var("DEVELOPER_DIR").ok().filter(|d| !d.is_empty()).or_else(|| {
        let out = Command::new("/usr/bin/xcode-select").arg("-p").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    });
    chosen.is_some_and(|d| ["usr/bin/simctl", "Contents/Developer/usr/bin/simctl"].iter().any(|p| std::path::Path::new(&d).join(p).exists()))
}

/// Everything that is set up. Apple's are left out unless needed, since asking Xcode is slow and it may not be installed.
/// `must`: they are what is being asked for, so a problem with Xcode is worth reporting.
fn all_devices(cfg: &Config, apple: bool, must: bool) -> Res<Vec<Device>> {
    let mut all = android::devices(cfg)?;
    if apple && (must || has_apple(cfg)) {
        match devices(cfg) {
            Ok(list) => all.extend(list),
            Err(e) if must => return Err(e),
            Err(_) => {}
        }
    }
    Ok(all)
}

/// Apple's simulators.
pub fn devices(cfg: &Config) -> Res<Vec<Device>> {
    let out = simctl(cfg).args(["list", "-j", "devices"]).stdout(Stdio::piped()).output()?;
    if !out.status.success() {
        return Err("Xcode's simctl isn't working".into());
    }
    let plain = |s: &str| s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let data: Value = serde_json::from_slice(&out.stdout)?;
    let mut all = vec![];
    for (runtime, list) in data["devices"].as_object().into_iter().flatten() {
        // com.apple.CoreSimulator.SimRuntime.iOS-27-2 -> iOS 27.2
        let mut parts = runtime.rsplit('.').next().unwrap_or("").split('-');
        let platform = parts.next().unwrap_or("").replace("xrOS", "visionOS");
        let version: Vec<&str> = parts.take_while(|p| p.chars().all(|c| c.is_ascii_digit())).collect();
        for d in list.as_array().into_iter().flatten().filter(|d| d["isAvailable"] != false) {
            let text = |k: &str| d[k].as_str().unwrap_or("").to_string();
            let kind = text("deviceTypeIdentifier");
            all.push(Device {
                standard: plain(kind.rsplit('.').next().unwrap_or("")).starts_with(&plain(&text("name"))),
                udid: text("udid"),
                name: text("name"),
                os: format!("{platform} {}", version.join(".")),
                booted: text("state") == "Booted",
                off: text("state") == "Shutdown",
                android: false,
                mb: sim_mb(&text("name")),
                model: String::new(),
                label: String::new(),
                shape: "",
                serial: None,
            });
        }
    }
    Ok(all)
}

/// A model that isn't set up here but could be: its name, type, OS and runtime.
fn creatable(cfg: &Config, device: &str, os: Option<&str>) -> Res<Option<(String, String, String, String)>> {
    let out = simctl(cfg).args(["list", "-j", "runtimes"]).stdout(Stdio::piped()).output()?;
    let data: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let want = device.trim().to_lowercase();
    let mut found = vec![];
    for r in data["runtimes"].as_array().into_iter().flatten().filter(|r| r["isAvailable"] != false) {
        let text = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
        let on = text(r, "name");
        if os.is_some_and(|o| !version(&on).starts_with(&version(o))) {
            continue;
        }
        for d in r["supportedDeviceTypes"].as_array().into_iter().flatten() {
            let name = text(d, "name");
            if name.to_lowercase() == want {
                found.push((name, text(d, "identifier"), on.clone(), text(r, "identifier")));
            }
        }
    }
    Ok(found.into_iter().max_by_key(|f| version(&f.2)))
}

/// Sorts versions as numbers, so 27.10 comes after 27.9.
fn version(os: &str) -> Vec<u32> {
    os.split(|c: char| !c.is_ascii_digit()).filter_map(|p| p.parse().ok()).collect()
}

fn sim_mb(device: &str) -> f64 {
    if kind(device) == Some("watch") { WATCH_MB } else { SIM_MB }
}

fn kind(device: &str) -> Option<&'static str> {
    let name = device.to_lowercase();
    ["iphone", "ipad", "watch", "vision", "tv"].into_iter().find(|k| name.contains(k))
}

fn matches(d: &Device, device: &str, os: Option<&str>) -> bool {
    if d.android {
        return android::matches(d, device, os);
    }
    let (name, want) = (d.name.to_lowercase(), device.trim().to_lowercase());
    let os_ok = os.is_none_or(|o| {
        let want = version(o);
        version(&d.os).starts_with(&want)
            && !o.chars().any(|c| c.is_alphabetic() && !d.os.to_lowercase().contains(c.to_ascii_lowercase()))
    });
    os_ok && (name == want || d.udid.eq_ignore_ascii_case(device) || (d.standard && name.contains(&want)))
}

fn setup(t: &Tx) -> Res<()> {
    setup_db(t.db)
}

pub fn setup_db(db: &rusqlite::Connection) -> Res<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS sims(udid TEXT PRIMARY KEY, name TEXT, os TEXT, opened INT, state TEXT,
            session TEXT, agent INT, agent_start TEXT, since REAL, until REAL, shared INT DEFAULT 1,
            booted_at REAL, back_session TEXT, back_until REAL);
         CREATE TABLE IF NOT EXISTS droids(udid TEXT PRIMARY KEY, name TEXT, os TEXT, opened INT, state TEXT,
            session TEXT, agent INT, agent_start TEXT, since REAL, until REAL, shared INT DEFAULT 1,
            booted_at REAL, back_session TEXT, back_until REAL, mb REAL, serial TEXT, adb TEXT);
         CREATE TABLE IF NOT EXISTS sim_line(id INTEGER PRIMARY KEY AUTOINCREMENT, pid INT, start TEXT,
            device TEXT, os TEXT, session TEXT, ticket INT);
         CREATE TABLE IF NOT EXISTS sim_events(time REAL, session TEXT, name TEXT, text TEXT);",
    )?;
    Ok(())
}

fn claims(t: &Tx) -> Res<Vec<Claim>> {
    let mut all = vec![];
    for android in [false, true] {
        let mut q = t.db.prepare(&format!("SELECT * FROM {}", table(android)))?;
        let rows = q.query_map([], Claim::read)?;
        all.extend(rows.collect::<Result<Vec<_>, _>>()?);
    }
    for c in all.iter_mut().filter(|c| !c.android()) {
        c.mb = sim_mb(&c.name);
    }
    all.sort_by(|a, b| a.since.total_cmp(&b.since));
    Ok(all)
}

fn record(t: &Tx, session: &str, name: &str, text: &str) -> Res<()> {
    t.db.execute("INSERT INTO sim_events VALUES(?,?,?,?)", params![now(), session, name, text])?;
    t.db.execute("DELETE FROM sim_events WHERE time<?", [now() - 7.0 * 86400.0])?;
    Ok(())
}

/// The holder has finished: hand it back to whoever lent it, or mark it free.
fn release(t: &Tx, c: &Claim, since: f64) -> Res<()> {
    if let (Some(s), Some(until)) = (&c.back_session, c.back_until.filter(|u| *u > now())) {
        t.db.execute(
            &format!("UPDATE {} SET state='away', session=?, until=?, shared=1, since=?, agent=0, agent_start='', \
             back_session=NULL, back_until=NULL WHERE udid=?", c.table()),
            params![s, until, now(), c.udid],
        )?;
    } else if c.opened {
        t.db.execute(
            &format!("UPDATE {} SET state='done', since=?, until=NULL, shared=1, back_session=NULL, back_until=NULL WHERE udid=?", c.table()),
            params![since, c.udid],
        )?;
    } else {
        t.db.execute(&format!("DELETE FROM {} WHERE udid=?", c.table()), [&c.udid])?; // the user's own: just let go of it
    }
    Ok(())
}

/// Memory still promised to running jobs and to simulators that are warming up.
pub fn promised(t: &Tx) -> Res<f64> {
    setup(t)?;
    let jobs: f64 = t.jobs("WHERE state='running' OR (state='serving' AND started>?)", [now() - WARM_UP])?.iter()
        .map(|j| (j.mem - footprint(&j.known())).max(0.0))
        .sum();
    // One that was put aside again has stopped growing.
    let sims: f64 = claims(t)?.iter().filter(|c| c.opened && ((c.android() && c.state == "booting")
        || (matches!(c.state.as_str(), "booting" | "in_use") && now() - c.booted_at < WARM_UP))).map(|c| c.mb).sum();
    Ok(jobs + sims)
}

/// Why another simulator can't open now, or None if it can.
fn no_room(cfg: &Config, t: &Tx, needs: f64) -> Res<Option<String>> {
    if cfg.is_off() {
        return Ok(None);
    }
    let (m, promised) = (cfg.memory()?, promised(t)?);
    if m.available_mb - promised < needs + cfg.reserve_mb() {
        let also = if promised > 0.0 { format!(", {} of it already promised", gb(promised)) } else { String::new() };
        return Ok(Some(format!("opening another needs {} plus a {} margin, and {} is available{also}",
                               gb(needs), gb(cfg.reserve_mb()), gb(m.available_mb))));
    }
    Ok((m.pressure >= 2).then(|| format!("{} reports memory pressure", sys::NAME)))
}

/// Why memory that just came free can't go to a new simulator yet: a job was waiting for it. Never for long,
/// since that job's session may be the one asking.
fn kept_for_job(cfg: &Config, t: &Tx) -> Res<Option<String>> {
    let gave: Option<f64> = t.db.query_row("SELECT MAX(time) FROM sim_events WHERE text LIKE 'closed while its session%'", [], |r| r.get(0))?;
    let recent = |at: &f64| !cfg.is_off() && now() - at < cfg.made_way;
    if t.jobs("WHERE state IN ('running','lingering') LIMIT 1", [])?.is_empty() && recent(&t.last_ended()?.0) {
        if let Some(q) = t.queue()?.into_iter().find(|q| q.asked.is_none()) {
            if missing(cfg, t, &q)? <= FREED_MB {
                return Ok(Some(format!("#{} is about to start and needs the memory; it goes first, for a minute at most", q.id)));
            }
        }
    }
    // Simulators in use come free sooner or later; new ones mustn't take their place while a job has waited long.
    let busy = t.jobs("WHERE state IN ('running','lingering')", [])?;
    let held: f64 = busy.iter().map(|b| footprint(&b.known()).max(b.mem)).sum::<f64>()
        + claims(t)?.iter().filter(|c| c.opened).count() as f64 * FREED_MB;
    for q in t.queue()?.iter().filter(|q| !cfg.is_off() && overdue(cfg, q)) {
        let lacks = missing(cfg, t, q)?;
        if lacks <= held && lacks + SIM_MB > 0.0 {
            return Ok(Some(format!("#{} has waited long for memory and goes first; new simulators can open again once it has started, \
                                    or in {} minutes at most", q.id, (cfg.hold / 60.0).ceil())));
        }
    }
    let Some(at) = gave.filter(recent) else { return Ok(None) };
    let started = !t.jobs("WHERE started>? LIMIT 1", [at])?.is_empty();
    Ok((!started && !t.queue()?.is_empty()).then(||
        "a simulator was just closed so that a waiting job can start; that job goes first, for a minute at most".to_string()))
}

/// Bring notes up to date and pick simulators to close. Returns the ones to shut down.
/// `listed` is when `devices` was read: anything that changed since then is left for next time.
fn sweep(cfg: &Config, t: &Tx, procs: &Procs, devices: &[Device], listed: f64) -> Res<Vec<Claim>> {
    let names = session_names(cfg, procs);
    for c in claims(t)? {
        if !c.android() && !devices.iter().any(|d| !d.android) {
            continue; // nobody asked Xcode this time
        }
        let device = devices.iter().find(|d| d.udid == c.udid);
        let starting = c.state == "booting" && now() - c.booted_at < 180.0;
        // With another serial, it is one the user opened since.
        let open = device.is_some_and(|d| d.booted && d.serial == c.serial);
        if !open && !starting && c.since < listed {
            t.db.execute(&format!("DELETE FROM {} WHERE udid=?", c.table()), [&c.udid])?;
            if c.state != "closing" {
                record(t, &c.session, &c.name, "was closed outside Heavy")?;
            }
            continue;
        }
        let gone = c.agent > 0 && !names.contains_key(&c.session)
            && !procs.get(&c.agent).is_some_and(|p| p.start == c.agent_start);
        // The command that was opening it was killed, but the emulator itself carried on.
        let abandoned = c.state == "booting" && open && (gone || (c.android() && now() - c.booted_at > 190.0));
        if abandoned || (gone && matches!(c.state.as_str(), "in_use" | "away")) {
            record(t, &c.session, &c.name, "is free: its session closed")?;
            release(t, &c, now())?;
        } else if c.state == "away" && c.until.unwrap_or(0.0) <= now() {
            record(t, &c.session, &c.name, "is free: its session didn't come back in time")?;
            release(t, &c, c.until.unwrap_or(0.0))?;
        }
    }
    let tight = no_room(cfg, t, SIM_MB)?.is_some();
    let limit = if tight { IDLE_TIGHT } else { IDLE_ROOMY } * cfg.sim_speed;
    let mut close = vec![];
    for c in claims(t)? {
        let stuck = c.state == "closing" && now() - c.since > 60.0;
        if stuck || (c.opened && c.state == "done" && now() - c.since > limit) {
            if !stuck {
                record(t, &c.session, &c.name, if tight { "closed: unused and memory is short" } else { "closed: nobody used it" })?;
            }
            mark_closing(t, &c)?;
            close.push(c);
        }
    }
    // One that is only kept warm for its session makes way for a waiting job. The session that kept it may
    // itself be waiting for that job. One at a time, since closing one can be enough.
    let warm: Vec<Claim> = claims(t)?.into_iter().filter(|c| c.opened && c.state == "away" && c.shared).collect();
    let just_closed: bool = t.db.query_row("SELECT EXISTS(SELECT 1 FROM sim_events WHERE text LIKE 'closed%' AND time>?)",
                                           [now() - cfg.settle], |r| r.get(0))?;
    if close.is_empty() && !just_closed && !cfg.is_off() && starved(cfg, t, warm.len())? {
        if let Some(c) = warm.into_iter().max_by(|a, b| a.until.unwrap_or(0.0).total_cmp(&b.until.unwrap_or(0.0))) {
            record(t, &c.session, &c.name, "closed while its session was away: a waiting job needs the memory")?;
            mark_closing(t, &c)?;
            close.push(c);
        }
    }
    Ok(close)
}

/// Whether the next job in line that this many simulators could make room for won't fit even after the running ones end.
fn starved(cfg: &Config, t: &Tx, spare: usize) -> Res<bool> {
    let busy = t.jobs("WHERE state IN ('running','lingering')", [])?;
    if spare == 0 || (busy.is_empty() && now() - t.last_ended()?.0 < cfg.settle) {
        return Ok(false); // the last job's memory may still be coming free
    }
    let held: f64 = busy.iter().map(|b| footprint(&b.known()).max(b.mem)).sum();
    for q in t.queue()? {
        let gap = missing(cfg, t, &q)? - held;
        if gap <= spare as f64 * FREED_MB {
            return Ok(gap > 0.0 && now() - q.submitted >= cfg.settle);
        }
    }
    Ok(false)
}

fn mark_closing(t: &Tx, c: &Claim) -> Res<()> {
    t.db.execute(&format!("UPDATE {} SET state='closing', since=? WHERE udid=?", c.table()), params![now(), c.udid])?;
    Ok(())
}

fn shut_down(cfg: &Config, list: &[Claim]) {
    for c in list {
        if let Some(serial) = &c.serial {
            android::close(cfg, &c.udid, serial, c.adb.as_deref().unwrap_or("adb"), c.state == "closing");
        } else {
            let _ = simctl(cfg).args(["shutdown", &c.udid]).spawn(); // finishes on its own
        }
    }
}

enum Step {
    Have(Claim, &'static str),
    Boot(Device, Option<String>),
    Close(Claim),
    No { why: Vec<String>, ask: Option<String> },
}

struct Want<'a> {
    device: &'a str,
    os: Option<&'a str>,
    another: bool,
    session: &'a str,
    agent: (i32, String),
    wait_id: Option<i64>,
}

fn decide(cfg: &Config, t: &Tx, procs: &Procs, all: &[Device], w: &Want) -> Res<Step> {
    let mut fit: Vec<&Device> = all.iter().filter(|d| matches(d, w.device, w.os)).collect();
    let odd = |d: &Device| d.android && d.shape != "phone";
    fit.sort_by(|a, b| odd(a).cmp(&odd(b)).then(version(&b.os).cmp(&version(&a.os))).then(a.name.len().cmp(&b.name.len())).then(a.name.cmp(&b.name)));
    let rows = claims(t)?;
    let row = |d: &Device| rows.iter().find(|c| c.udid == d.udid);
    let take = |c: &Claim, d: &Device, how: &'static str| -> Res<Step> {
        let lender = (c.state == "away" && c.session != w.session).then(|| (c.session.clone(), c.until));
        let (back, until) = lender.map_or((c.back_session.clone(), c.back_until), |(s, u)| (Some(s), u));
        t.db.execute(
            &format!("UPDATE {} SET state='in_use', session=?, agent=?, agent_start=?, since=?, until=NULL, shared=1, \
             back_session=?, back_until=? WHERE udid=?", c.table()),
            params![w.session, w.agent.0, w.agent.1, now(), back, until, d.udid],
        )?;
        record(t, w.session, &d.name, how)?;
        let mut q = t.db.prepare(&format!("SELECT * FROM {} WHERE udid=?", c.table()))?;
        Ok(Step::Have(q.query_row([&d.udid], Claim::read)?, how))
    };
    // 1. One this session already has, or was coming back to.
    if !w.another {
        for d in &fit {
            if let Some(c) = row(d).filter(|c| c.session == w.session && matches!(c.state.as_str(), "in_use" | "away" | "done")) {
                let lent: bool = t.db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sim_events WHERE name=?1 AND session<>?2 AND text LIKE 'borrowed%' AND time>\
                     (SELECT IFNULL(MAX(time),0) FROM sim_events WHERE name=?1 AND session=?2))",
                    params![c.name, w.session], |r| r.get(0))?;
                return take(c, d, match c.state.as_str() {
                    "in_use" => "still yours",
                    _ if lent => "picked up again. Another session used it while you were away, so open your app again before you rely on what it shows",
                    _ => "picked up again",
                });
            }
        }
    }
    // 2. An open one that nobody needs, unless someone who has waited longer could use it.
    let mut ahead = vec![];
    {
        let mut q = t.db.prepare("SELECT id,pid,start,device,os FROM sim_line ORDER BY id")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let (id, pid, start): (i64, i32, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
            if procs.get(&pid).is_some_and(|p| p.start == start) && w.wait_id.is_none_or(|mine| id < mine) {
                ahead.push((r.get::<_, String>(3)?, r.get::<_, Option<String>>(4)?));
            }
        }
    }
    let promised_away = |d: &Device| ahead.iter().any(|(dev, os)| matches(d, dev, os.as_deref()));
    let free = |c: &Claim| c.state == "done" || (c.state == "away" && c.shared);
    let mut open: Vec<_> = fit.iter().filter(|d| d.booted).filter_map(|d| Some((*d, row(d).filter(|c| free(c))?))).collect();
    open.sort_by_key(|(_, c)| c.state != "done");
    let spare = open.iter().find(|(d, _)| !promised_away(d));
    if let Some((d, c)) = spare.filter(|(_, c)| c.state == "done") {
        return take(c, d, "reused: it was free");
    }
    // 3. Open another if there is room, closing a finished one first if that makes room.
    // Someone ahead who could also use the room goes first; they check every couple of seconds.
    let turn = !ahead.iter().any(|(dev, os)| all.iter().any(|d| d.off && row(d).is_none() && matches(d, dev, os.as_deref())));
    let closed = fit.iter().find(|d| d.off && row(d).is_none());
    let short = match no_room(cfg, t, closed.or(fit.first()).map_or(SIM_MB, |d| d.mb))? {
        None => kept_for_job(cfg, t)?,
        short => short,
    };
    if let (Some(d), None, true) = (closed, &short, turn) {
        let taken: Vec<String> = rows.iter().filter_map(|c| c.serial.clone()).chain(all.iter().filter_map(|d| d.serial.clone())).collect();
        let serial = if d.android { Some(android::free_serial(&taken).ok_or("adb can't see more emulators than are open now")?) } else { None };
        t.db.execute(
            &format!("INSERT INTO {}(udid,name,os,opened,state,session,agent,agent_start,since,booted_at) \
             VALUES(?,?,?,1,'booting',?,?,?,?,?)", table(d.android)),
            params![d.udid, d.name, d.os, w.session, w.agent.0, w.agent.1, now(), now()],
        )?;
        if d.android {
            let adb = android::adb(cfg).map(|p| p.to_string_lossy().into_owned());
            t.db.execute("UPDATE droids SET mb=?, serial=?, adb=? WHERE udid=?", params![d.mb, serial, adb, d.udid])?;
        }
        record(t, w.session, &d.name, "opening: no free match, and there is room")?;
        return Ok(Step::Boot((*d).clone(), serial));
    }
    // Borrow only when there is no other way: it can disturb what its session left on screen.
    if let Some((d, c)) = spare {
        return take(c, d, "borrowed: its session is away");
    }
    if closed.is_some() && turn {
        let promised = |c: &Claim| all.iter().any(|d| d.udid == c.udid && promised_away(d));
        if let Some(c) = rows.iter().find(|c| c.opened && c.state == "done" && !promised(c)) {
            record(t, w.session, &c.name, "closed to make room for a different simulator")?;
            mark_closing(t, c)?;
            return Ok(Step::Close(c.clone()));
        }
    }
    // 4. Not now: give the agent the facts so it can choose.
    let names = session_names(cfg, procs);
    let mut why: Vec<String> = fit.iter().filter_map(|d| Some(format!("{} ({}): {}", d.name, d.os, row(d)?.describe(&names)))).collect();
    if !ahead.is_empty() {
        why.push(format!("{} waiting ahead of you", ahead.len()));
    }
    let mine = fit.iter().filter(|d| d.booted && row(d).is_none()).count();
    if mine > 0 {
        why.push(format!("{mine} matching simulator(s) were opened by the user or outside Heavy, so Heavy won't lend them"));
    }
    if closed.is_some() {
        why.extend(short.clone());
        for c in rows.iter().filter(|c| c.session == w.session && c.opened && matches!(c.state.as_str(), "in_use" | "away")) {
            why.push(format!("you have {} open yourself: `heavy sim done {}` makes room if you can do without it", c.name, c.id()));
        }
    }
    let want_android = fit.iter().any(|d| d.android);
    if want_android && closed.is_none() {
        why.push(android::how_to_add(cfg, fit.first().map_or("", |d| d.shape)));
    }
    // An iPhone is no use to someone who needs a Watch.
    let wanted = fit.first().map_or(w.device, |d| d.name.as_str());
    let same_kind = |c: &Claim| c.android() == want_android && kind(wanted).is_none_or(|k| kind(&c.name) == Some(k));
    for c in rows.iter().filter(|c| free(c) && same_kind(c) && !fit.iter().any(|d| d.udid == c.udid)) {
        why.push(format!("free now if it would do instead: {} ({})", c.name, c.os));
    }
    let stubborn = fit.iter().filter_map(|d| row(d)).chain(rows.iter().filter(|_| short.is_some()))
        .find(|c| (c.state == "away" && !c.shared) || (c.state == "in_use" && now() - c.since > LONG_USE && c.session != w.session));
    let ask = stubborn.map(|c| format!("{} ({}) is {} [{}]", c.name, c.os, c.describe(&names), c.id()));
    Ok(Step::No { why, ask })
}

/// Whether any of Apple's have to be looked at: because Heavy has notes about some, or someone is waiting for one.
fn apple_needed(t: &Tx, droids: &[Device]) -> Res<bool> {
    setup(t)?;
    let mut q = t.db.prepare("SELECT device FROM sim_line")?;
    let wanted: Vec<String> = q.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    Ok(claims(t)?.iter().any(|c| !c.android()) || wanted.iter().any(|d| !android::is_wanted(droids, d)))
}

fn no_android_match(cfg: &Config, all: &[Device], device: &str, os: Option<&str>) {
    if cfg.android.is_none() {
        return say("Android's emulator isn't installed here (looked at ANDROID_HOME and the usual folder). Ask the user before installing it");
    }
    let here: Vec<String> = all.iter().map(|d| format!("{} ({}, {})", d.name, if d.model.is_empty() { d.shape } else { &d.model }, d.os)).collect();
    say(&format!("no Android device here matches \"{device}\"{}. {}. {}.", os.map_or(String::new(), |o| format!(" with version {o}")),
                 if here.is_empty() { "None are set up".into() } else { format!("Set up: {}", here.join(", ")) }, android::how_to_add(cfg, device)));
}

fn get(cfg: &Config, device: &str, os: Option<&str>, wait: bool, another: bool) -> Res<i32> {
    let session = session_id();
    let mut s = Store::open(cfg)?;
    s.locked(setup)?;
    sys::catch_stop_requests();
    let procs = sys::processes()?;
    let me = std::process::id() as i32;
    let mut w = Want { device, os, another, session: &session, agent: agent_of(cfg, &procs, &session), wait_id: None };
    let droids = android::devices(cfg)?;
    let want_android = android::is_wanted(&droids, device);
    let all = if want_android { droids } else { all_devices(cfg, true, has_apple(cfg))? };
    if want_android && !all.iter().any(|d| matches(d, device, os)) {
        no_android_match(cfg, &all, device, os);
        return Ok(EX_USAGE);
    }
    if !all.iter().any(|d| matches(d, device, os)) {
        let mut models: Vec<String> = all.iter().filter(|d| !d.android && !d.os.starts_with("watch")).map(|d| format!("{} ({})", d.name, d.os)).collect();
        models.sort();
        let could_be = if has_apple(cfg) { creatable(cfg, device, os)? } else { None };
        if let Some((name, kind, on, runtime)) = could_be {
            say(&format!("there is no {name} here yet, but one can be made from what is installed, with no download: \
                          `xcrun simctl create \"{name}\" {kind} {runtime}` ({on}). It adds a simulator to the user's Xcode, \
                          so ask them first, then run `heavy sim get --device \"{name}\"`. Or use one of these: {}.", models.join(", ")));
            return Ok(EX_USAGE);
        }
        say(&format!("no simulator here matches \"{device}\"{}. If it needs an OS version that isn't installed, ask the \
                      user before downloading it. Installed: {}.", os.map_or(String::new(), |o| format!(" with OS {o}")), models.join(", ")));
        return Ok(EX_USAGE);
    }
    let ticket: Option<i64> = std::env::var("HEAVY_TICKET").ok().and_then(|t| t.parse().ok());
    if wait {
        let start = procs.get(&me).ok_or("can't find this process")?.start.clone();
        w.wait_id = Some(s.locked(|t| {
            t.db.execute("INSERT INTO sim_line(pid,start,device,os,session,ticket) VALUES(?,?,?,?,?,?)",
                         params![me, start, device, os, session, ticket])?;
            Ok(t.db.last_insert_rowid())
        })?);
    }
    let out = seek(cfg, &mut s, &w, ticket, !want_android);
    if let Some(id) = w.wait_id {
        s.locked(|t| Ok(t.db.execute("DELETE FROM sim_line WHERE id=?", [id])?))?;
    }
    out
}

struct Waiter {
    id: i64,
    session: String,
    ticket: Option<i64>,
    device: String,
    os: Option<String>,
}

/// Simulator requests that can't be met because everyone who could help is waiting too. Starts from
/// all of them and drops each one that somebody still working could serve; what is left is a deadlock.
fn deadlocked(cfg: &Config, t: &Tx, procs: &Procs, all: &[Device]) -> Res<Vec<i64>> {
    let mut q = t.db.prepare("SELECT id,pid,start,session,ticket,device,os FROM sim_line")?;
    let mut line = vec![];
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let (pid, start): (i32, String) = (r.get(1)?, r.get(2)?);
        if procs.get(&pid).is_some_and(|p| p.start == start) {
            line.push(Waiter { id: r.get(0)?, session: r.get(3)?, ticket: r.get(4)?, device: r.get(5)?, os: r.get(6)? });
        }
    }
    let claims = claims(t)?;
    let (running, queued) = (t.jobs("WHERE state='running'", [])?, t.queue()?);
    let mut tight = HashMap::new();
    for w in &line {
        let size = all.iter().find(|d| d.off && matches(d, &w.device, w.os.as_deref())).map_or(SIM_MB, |d| d.mb);
        tight.insert(w.id, no_room(cfg, t, size)?.is_some());
    }
    let blockers = |w: &Waiter| -> Vec<&Claim> {
        let tight = tight[&w.id];
        let fits = |d: &Device| matches(d, &w.device, w.os.as_deref());
        let unopened = all.iter().any(|d| d.off && fits(d) && !claims.iter().any(|c| c.udid == d.udid));
        claims.iter().filter(|c| c.held() && (all.iter().any(|d| d.udid == c.udid && fits(d)) || (tight && unopened))).collect()
    };
    loop {
        let before = line.len();
        let stuck = |c: &Claim| {
            c.state == "in_use" && (line.iter().any(|w| w.session == c.session && w.ticket.is_none())
                || (queued.iter().any(|j| j.session == c.session)
                    && !running.is_empty() && running.iter().all(|r| line.iter().any(|w| w.ticket == Some(r.id)))))
        };
        let keep: Vec<bool> = line.iter().map(|w| {
            let b = blockers(w);
            !b.is_empty() && b.into_iter().all(stuck)
        }).collect();
        let mut keep = keep.into_iter();
        line.retain(|_| keep.next().unwrap_or(false));
        if line.len() == before {
            return Ok(line.iter().map(|w| w.id).collect());
        }
    }
}

fn seek(cfg: &Config, s: &mut Store, w: &Want, ticket: Option<i64>, apple: bool) -> Res<i32> {
    let (begun, mut last, mut closes) = (Instant::now(), String::new(), 0);
    let mut stuck: Option<Instant> = None;
    loop {
        if sys::stop_requested() {
            return Ok(EX_CANCELLED);
        }
        let droids = android::devices(cfg)?;
        let needed = apple || s.locked(|t| apple_needed(t, &droids))?;
        let (listed, procs, all) = (now(), sys::processes()?, all_devices(cfg, needed, apple)?);
        let (step, close, deadlock, in_job) = s.locked(|t| {
            let close = sweep(cfg, t, &procs, &all, listed)?;
            let step = decide(cfg, t, &procs, &all, w)?;
            let waiting = w.wait_id.is_some() && matches!(step, Step::No { .. });
            // Only the newest request gives up; that lets the others go on.
            let deadlock = waiting && deadlocked(cfg, t, &procs, &all)?.into_iter().max() == w.wait_id;
            let in_job = match ticket {
                Some(id) => t.job(id)?.is_some_and(|j| j.state == "running"),
                None => false,
            };
            Ok((step, close, deadlock, in_job))
        })?;
        shut_down(cfg, &close);
        match step {
            Step::Have(c, how) => {
                if let Some(serial) = c.serial.as_ref().filter(|s| !android::answers(c.adb.as_deref().unwrap_or("adb"), s)) {
                    s.locked(|t| {
                        record(t, w.session, &c.name, "closed: it stopped responding")?;
                        mark_closing(t, &c)
                    })?;
                    shut_down(cfg, std::slice::from_ref(&c));
                    say(&format!("{} ({serial}) isn't responding, so Heavy is closing it. Ask again in a minute", c.name));
                    return Ok(1);
                }
                let names = session_names(cfg, &procs);
                let lender = c.back_session.as_ref().filter(|b| *b != w.session).and(c.back_until.filter(|u| *u > now()));
                say(&format!("{} ({}) is yours, {how}.{}", c.name, c.os, lender.map_or(String::new(), |u| format!(
                    " It belongs to {}, due back within {}m: don't delete their app or data, and release it soon.",
                    names.get(c.back_session.as_deref().unwrap_or("")).map_or("another session".into(), |n| format!("\"{n}\"")),
                    ((u - now()) / 60.0).ceil()))));
                return finish(&c.udid, c.serial.as_deref(), c.adb);
            }
            Step::Boot(d, serial) => {
                let forget = |t: &Tx| -> Res<usize> { Ok(t.db.execute(&format!("DELETE FROM {} WHERE udid=?", table(d.android)), [&d.udid])?) };
                if d.android && in_job {
                    // It would count as part of the job, and keep it from ending.
                    s.locked(forget)?;
                    say("an emulator can't be opened from inside a Heavy job. Get it first with `heavy sim get`, then submit the job");
                    return Ok(EX_USAGE);
                }
                say(&format!("opening {} ({}) in the background", d.name, d.os));
                let mut why = String::new();
                let booted = match &serial {
                    Some(serial) => {
                        let opened = android::open(cfg, &d, serial).unwrap_or_else(|e| Err(e.to_string()));
                        opened.map_err(|e| why = format!(": {e}")).is_ok()
                    }
                    None => simctl(cfg).args(["boot", &d.udid]).status()?.success()
                        && simctl(cfg).args(["bootstatus", &d.udid]).status()?.success(),
                };
                let kept = s.locked(|t| {
                    if !booted {
                        forget(t)?;
                        return Ok(false);
                    }
                    Ok(t.db.execute(&format!("UPDATE {} SET state='in_use', since=? WHERE udid=? AND session=?", table(d.android)),
                                    params![now(), d.udid, w.session])? == 1)
                })?;
                if !kept {
                    say(&format!("{} didn't start{why}. Try again, or pick another model", d.name));
                    return Ok(1);
                }
                say(&format!("{} ({}) is yours, newly opened.", d.name, d.os));
                return finish(&d.udid, serial.as_deref(), android::adb(cfg).map(|p| p.to_string_lossy().into_owned()));
            }
            Step::Close(c) if closes < 4 => {
                closes += 1;
                say(&format!("closing {} to make room: nobody needs it", c.name));
                if c.android() {
                    shut_down(cfg, std::slice::from_ref(&c));
                    android::wait_closed(cfg, &c.udid);
                } else {
                    let _ = simctl(cfg).args(["shutdown", &c.udid]).status();
                }
                sleep(cfg.poll);
            }
            Step::Close(_) => sleep(cfg.poll),
            Step::No { why, ask } => {
                let text = why.join("; ");
                if w.wait_id.is_none() {
                    say(&format!("no simulator for you right now. {text}."));
                    say("Your options: run the same command with --wait, in the background, and it ends when one is \
                         yours; ask for a broader --device if any model would do; or do other work first.");
                    return Ok(EX_BUSY);
                }
                if !deadlock {
                    stuck = None;
                } else if stuck.get_or_insert_with(Instant::now).elapsed().as_secs_f64() >= cfg.settle {
                    s.locked(|t| record(t, w.session, w.device, "gave up: sessions were waiting on each other"))?;
                    say(&format!("DEADLOCK: {text}. Whoever has it is waiting for you, so neither of you can go on. {}",
                                 if in_job {
                                     "This job is keeping theirs from starting. Let it end, get the simulator \
                                      first with `heavy sim get`, then submit the job again."
                                 } else {
                                     "Release what you hold with `heavy sim done <udid>` (`heavy sim list` shows it), \
                                      then ask again."
                                 }));
                    return Ok(EX_DEADLOCK);
                }
                if in_job && begun.elapsed().as_secs_f64() >= cfg.park_after {
                    say(&format!("no simulator came free, and this job keeps everyone else waiting meanwhile. {text}. Let \
                                  it end, get the simulator first with `heavy sim get --wait`, then submit the job again."));
                    return Ok(EX_BUSY);
                }
                if let Some(ask) = ask.filter(|_| begun.elapsed().as_secs_f64() >= cfg.park_after) {
                    say(&format!("NEEDS A DECISION FROM THE USER: {ask}. Tell them this comes from Heavy, the resource \
                                  manager. They can let you keep waiting (run the same command again), or hand it over: \
                                  `heavy sim done <udid> --user-said-so`, then ask for it again."));
                    return Ok(EX_DECISION);
                }
                // Times in the text change every minute; only repeat it when something else does.
                let gist: String = text.chars().filter(|c| !c.is_ascii_digit()).collect();
                if gist != last {
                    say(&format!("waiting for a simulator. {text}."));
                    last = gist;
                }
                sleep(cfg.poll);
            }
        }
    }
}

fn finish(udid: &str, serial: Option<&str>, adb: Option<String>) -> Res<i32> {
    start_tidy()?;
    if let (Some(serial), Some(adb)) = (serial, adb) {
        say(&format!("Use it as `{adb} -s {serial}`. Set ANDROID_SERIAL={serial} for Gradle and other tools, or they may use every \
                      open emulator. It has no window; for a screenshot: `adb -s {serial} exec-out screencap -p > shot.png`. When you \
                      stop using it: `heavy sim done {serial}`, adding --back 20m if you will return, and --reserve if nobody may \
                      touch it meanwhile."));
        let _ = writeln!(std::io::stdout(), "{serial}");
        return Ok(0);
    }
    say(&format!("Use it by UDID, never \"booted\". When you stop using it: `heavy sim done {udid}`, adding --back 20m if \
                  you will return, and --reserve if nobody may touch it meanwhile."));
    let _ = writeln!(std::io::stdout(), "{udid}");
    Ok(0)
}

fn done(cfg: &Config, udid: &str, back: Option<f64>, reserve: bool, close: bool, user_said_so: bool) -> Res<i32> {
    let session = session_id();
    let mut s = Store::open(cfg)?;
    let shut = s.locked(|t| {
        setup(t)?;
        let Some(c) = claims(t)?.into_iter().find(|c| c.is(udid)) else {
            say("nobody has that simulator through Heavy now (it may have been closed already), so there is nothing to release");
            return Ok(Err(EX_USAGE));
        };
        let mine = c.session == session;
        if !mine && !user_said_so {
            say(&format!("{} isn't yours, so it stays as it is. It is {}", c.name, c.describe(&session_names(cfg, &sys::processes()?))));
            return Ok(Err(EX_USAGE));
        }
        if let (Some(back), true) = (back, mine) {
            let back = back.min(MAX_BACK);
            let until = now() + back;
            if c.back_until.is_some_and(|u| u > now()) {
                release(t, &c, now())?;
                say(&format!("{} goes back to the session that lent it, so it can't be kept for you", c.name));
                return Ok(Ok(None));
            }
            t.db.execute(&format!("UPDATE {} SET state='away', until=?, shared=?, since=? WHERE udid=?", c.table()),
                         params![until, !reserve, now(), c.udid])?;
            let how = if reserve { "nobody else may use it" } else { "others may use it" };
            record(t, &session, &c.name, &format!("kept open: back within {:.0}m, {how}", back / 60.0))?;
            say(&format!("{} stays open for {:.0}m and {how}.{} Run `heavy sim get --device {}` when you return.", c.name, back / 60.0,
                         if reserve { "" } else { " Heavy closes it sooner if a waiting job needs the memory; your app stays installed." }, c.udid));
            return Ok(Ok(None));
        }
        record(t, &session, &c.name, if mine { "finished with" } else { "released because the user said so" })?;
        release(t, &c, now())?;
        let lent = c.back_until.is_some_and(|u| u > now());
        if close && c.opened && !lent {
            mark_closing(t, &c)?;
            say(&format!("{} is closing", c.name));
            return Ok(Ok(Some(c)));
        }
        say(&format!("{} released. Heavy closes it if nobody needs it", c.name));
        Ok(Ok(None))
    })?;
    match shut {
        Err(code) => Ok(code),
        Ok(c) => {
            shut_down(cfg, c.as_slice());
            Ok(0)
        }
    }
}

/// Every open simulator, with notes brought up to date. Used by `heavy sim list` and the app.
pub fn overview(cfg: &Config, s: &mut Store, procs: &Procs) -> Res<Vec<Value>> {
    let mut running = sys::simulators()?;
    // Don't start Xcode's tools for nothing.
    let droids = android::devices(cfg)?;
    let apple = cfg.simctl.is_some() || !running.is_empty() || s.locked(|t| apple_needed(t, &droids))?;
    running.extend(android::running(cfg)?.into_iter().map(|o| (o.pid, o.avd)));
    let (listed, all) = (now(), all_devices(cfg, apple, apple && droids.is_empty())?);
    let (rows, close) = s.locked(|t| {
        let close = sweep(cfg, t, procs, &all, listed)?;
        Ok((claims(t)?, close))
    })?;
    shut_down(cfg, &close);
    let names = session_names(cfg, procs);
    Ok(all.iter().filter_map(|d| {
        let c = rows.iter().find(|c| c.udid == d.udid);
        if !d.booted && c.is_none() {
            return None;
        }
        let mb = running.iter().find(|(_, u)| *u == d.udid)
            .map_or(0.0, |(pid, _)| footprint(&crate::jobs::tree(*pid, procs)));
        Some(json!({"udid": d.udid, "serial": c.and_then(|c| c.serial.as_ref()).or(d.serial.as_ref()), "name": d.name, "os": d.os, "mb": mb,
                    "state": c.map_or("user", |c| c.state.as_str()), "opened_by_heavy": c.is_some_and(|c| c.opened),
                    "session": c.map(|c| c.session.clone()),
                    "text": c.map_or("opened by you or outside Heavy; Heavy leaves it alone".to_string(), |c| c.describe(&names))}))
    }).collect())
}

fn list(cfg: &Config, as_json: bool) -> Res<i32> {
    let procs = sys::processes()?;
    let mut s = Store::open(cfg)?;
    let sims = overview(cfg, &mut s, &procs)?;
    let mut out = String::new();
    if as_json {
        out = Value::from(sims).to_string() + "\n";
    } else if sims.is_empty() {
        out += "No simulators are open.\n";
    } else {
        for v in &sims {
            let t = |k: &str| v[k].as_str().unwrap_or("").to_string();
            let id = if v["serial"].is_string() { t("serial") } else { t("udid") };
            out += &format!("{} ({})  {}  {id}  {}\n", t("name"), t("os"), gb(v["mb"].as_f64().unwrap_or(0.0)), t("text"));
        }
    }
    let _ = std::io::stdout().write_all(out.as_bytes());
    Ok(0)
}

fn keep(cfg: &Config, udid: &str) -> Res<i32> {
    Store::open(cfg)?.locked(|t| {
        setup(t)?;
        let found = claims(t)?.into_iter().find(|c| c.is(udid) && c.state != "closing");
        let n = match &found {
            Some(c) => t.db.execute(&format!("DELETE FROM {} WHERE udid=?", c.table()), [&c.udid])?,
            None => 0,
        };
        record(t, &session_id(), udid, "kept for the user")?;
        say(if n > 0 { "it's the user's now: Heavy won't close or lend it" } else { "Heavy wasn't managing that one" });
        Ok(0)
    })
}

fn log(cfg: &Config) -> Res<i32> {
    let names = session_names(cfg, &sys::processes()?);
    let mut out = String::new();
    Store::open(cfg)?.locked(|t| {
        setup(t)?;
        let mut q = t.db.prepare("SELECT strftime('%H:%M:%S',time,'unixepoch','localtime'),session,name,text FROM \
                                  (SELECT rowid r,* FROM sim_events ORDER BY rowid DESC LIMIT 60) ORDER BY r")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let (time, id, name, text): (String, String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
            let who = names.get(&id).cloned().unwrap_or_else(|| id.chars().take(8).collect());
            out += &format!("{time}  {who}  |  {name}: {text}\n");
        }
        Ok(())
    })?;
    let _ = std::io::stdout().write_all(out.as_bytes());
    Ok(0)
}

pub fn open_by_heavy(t: &Tx) -> Res<Vec<Claim>> {
    setup(t)?;
    Ok(claims(t)?.into_iter().filter(|c| c.opened).collect())
}

/// For the hook: another session's claim on a simulator, if any.
pub fn claimed_by_other(cfg: &Config, session: &str) -> Res<Vec<Claim>> {
    if !cfg.home.join("queue.db").exists() {
        return Ok(vec![]);
    }
    Store::open(cfg)?.locked(|t| {
        setup(t)?;
        Ok(claims(t)?.into_iter().filter(|c| c.session != session && (c.held() || c.state == "away")).collect())
    })
}

pub fn has_claim(cfg: &Config, session: &str, device: Option<&str>) -> Res<bool> {
    Store::open(cfg)?.locked(|t| {
        setup(t)?;
        Ok(claims(t)?.iter().any(|c| c.session == session && c.state == "in_use"
            && device.is_none_or(|d| d.eq_ignore_ascii_case(&c.udid) || d == c.name)))
    })
}

/// Closes simulators once their notes run out, then ends when Heavy has none open. One runs at a time.
fn tidy(cfg: &Config) -> Res<i32> {
    let lock = std::fs::File::create(cfg.home.join("tidy-all.lock"))?;
    if lock.try_lock().is_err() {
        return Ok(0);
    }
    while cfg.home.join("queue.db").exists() {
        let droids = android::devices(cfg)?;
        let apple = Store::open(cfg)?.locked(|t| apple_needed(t, &droids))?;
        let (listed, procs, all) = (now(), sys::processes()?, all_devices(cfg, apple, false)?);
        let (close, left) = Store::open(cfg)?.locked(|t| {
            setup(t)?;
            Ok((sweep(cfg, t, &procs, &all, listed)?, claims(t)?.len()))
        })?;
        shut_down(cfg, &close);
        if left == 0 {
            break;
        }
        sleep(15.0 * cfg.sim_speed.max(0.05));
    }
    Ok(0)
}

/// Its own process group, so it outlives the command and session that started it.
fn start_tidy() -> Res<()> {
    Command::new(std::env::current_exe()?).args(["sim", "tidy"]).process_group(0)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    Ok(())
}

pub fn run(cfg: &Config, cmd: SimCmd) -> Res<i32> {
    match cmd {
        SimCmd::Get { device, os, wait, another } => get(cfg, device.as_deref().unwrap_or(if has_apple(cfg) { "iPhone" } else { "android" }), os.as_deref(), wait, another),
        SimCmd::Done { udid, back, reserve, close, user_said_so } => done(cfg, &udid, back, reserve, close, user_said_so),
        SimCmd::List { json } => list(cfg, json),
        SimCmd::Keep { udid } => keep(cfg, &udid),
        SimCmd::Log => log(cfg),
        SimCmd::Tidy => tidy(cfg),
    }
}
