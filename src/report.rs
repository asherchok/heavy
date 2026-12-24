//! The decision log, and problem reports people can share.
//!
//! A log line holds only a kind, a program name, ids and Heavy's own words, never a command, folder or
//! title. Reports replace the names that are left, so there is no free text to clean up.
use crate::config::Config;
use crate::snapshot::session_names;
use crate::store::{now, Job, Store, Tx};
use crate::{gb, say, sys, Res, EX_USAGE};
use rusqlite::{params, Connection};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::time::Duration;

const KEEP: f64 = 7.0 * 86400.0;
pub const NEEDS_HEAVY: &str = "heavy work has to go through Heavy";
const TABLE: &str = "CREATE TABLE IF NOT EXISTS events(time REAL, session TEXT, job INT, kind TEXT, program TEXT,
                     detail TEXT, available_mb REAL, pressure INT)";

/// Programs whose names say nothing about the user. Any other is shown as "Program 1".
const KNOWN: &[&str] = &[
    "bash", "sh", "zsh", "node", "npm", "npx", "pnpm", "yarn", "bun", "deno", "python", "python3", "pytest", "uv", "ruby", "java", "gradle",
    "gradlew", "mvn", "xcodebuild", "swift", "swiftc", "cargo", "rustc", "go", "make", "cmake", "ninja", "clang", "docker", "docker-compose",
    "ollama", "ffmpeg", "blender", "godot", "unity", "unrealeditor", "unrealeditor-cmd", "unrealbuildtool", "runuat.sh", "emulator", "adb", "simctl",
    "xcrun", "open", "heavy", "sleep", "simulator tool", "flutter", "dart", "tsc", "vite", "next", "playwright", "llama-server", "mlx_lm.generate",
];

fn insert(db: &Connection, cfg: &Config, session: &str, job: Option<i64>, kind: &str, program: &str, detail: &str) -> Res<()> {
    let m = cfg.memory()?;
    db.execute_batch(TABLE)?;
    db.execute("INSERT INTO events VALUES(?,?,?,?,?,?,?,?)",
               params![now(), session, job, kind, program, detail, m.available_mb, m.pressure])?;
    db.execute("DELETE FROM events WHERE time<?", [now() - KEEP])?;
    Ok(())
}

impl Tx<'_> {
    /// Note a decision. `detail` must be Heavy's own words: no names, commands or folders.
    pub fn log(&self, cfg: &Config, session: &str, job: Option<i64>, kind: &str, program: &str, detail: &str) -> Res<()> {
        insert(self.db, cfg, session, job, kind, program, detail)
    }

    pub fn log_job(&self, cfg: &Config, j: &Job, kind: &str, detail: &str) -> Res<()> {
        self.log(cfg, &j.session, Some(j.id), kind, &program(cfg, &j.args()), detail)
    }
}

/// Note something outside a job, such as a stopped command. Gives up rather than slow anyone down.
pub fn note(cfg: &Config, session: &str, kind: &str, program: &str, detail: &str) {
    let write = || -> Res<()> {
        sys::private_dir(&cfg.home)?;
        let path = cfg.home.join("queue.db");
        let db = Connection::open(&path)?;
        sys::private_file(&path)?;
        db.busy_timeout(Duration::from_millis(300))?;
        insert(&db, cfg, session, None, kind, program, detail)
    };
    let _ = write();
}

/// The program that does the work: looks past `env A=1` and `bash -c`.
pub fn program(cfg: &Config, argv: &[String]) -> String {
    crate::hook::main_program(cfg, argv).unwrap_or_else(|| "unknown".into())
}

struct Event {
    time: f64,
    session: String,
    job: Option<i64>,
    kind: String,
    program: String,
    detail: String,
    available: Option<f64>,
    pressure: i64,
}

/// Turns names into labels, or leaves them alone for the user's own eyes.
struct Labels {
    private: bool,
    names: HashMap<String, String>,
    jobs: HashMap<i64, String>,
    sessions: Vec<String>,
    programs: Vec<String>,
}

impl Labels {
    fn session(&mut self, id: &str) -> String {
        if !self.private {
            return self.names.get(id).map_or_else(|| format!("ended session {}", id.chars().take(8).collect::<String>()), |n| format!("\"{n}\""));
        }
        let i = self.sessions.iter().position(|s| s == id).unwrap_or_else(|| {
            self.sessions.push(id.to_string());
            self.sessions.len() - 1
        });
        if i < 26 { format!("Session {}", (b'A' + i as u8) as char) } else { format!("Session {}", i + 1) }
    }

    fn program(&mut self, name: &str) -> String {
        let versioned = name.strip_prefix("python").is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.'));
        if !self.private || versioned || KNOWN.contains(&name.to_lowercase().as_str()) {
            return format!("`{name}`");
        }
        let i = self.programs.iter().position(|p| p == name).unwrap_or_else(|| {
            self.programs.push(name.to_string());
            self.programs.len() - 1
        });
        format!("Program {}", i + 1)
    }

    /// Apple's model names are fine; a renamed simulator could say anything.
    fn simulator(&self, name: &str) -> String {
        let mut words = name.split_whitespace();
        let model = matches!(words.next(), Some("iPhone" | "iPad" | "Apple"))
            && words.all(|w| {
                let w = w.trim_matches(|c| c == '(' || c == ')');
                ["Pro", "Max", "Plus", "Air", "mini", "SE", "Vision", "Watch", "Series", "Ultra", "Duo", "generation"].contains(&w)
                    || ["", "e", "th", "st", "nd", "rd", "mm", "-inch", ".9-inch"].contains(&w.trim_start_matches(|c: char| c.is_ascii_digit()))
                    || (w.len() <= 3 && w.starts_with(['M', 'A']) && w[1..].chars().all(|c| c.is_ascii_digit()))
            });
        if !self.private || model { name.to_string() } else { "a renamed simulator".into() }
    }
}

fn local(db: &Connection, time: f64, format: &str) -> Res<String> {
    Ok(db.query_row("SELECT strftime(?,?,'unixepoch','localtime')", params![format, time], |r| r.get(0))?)
}

fn read(db: &Connection, from: f64, to: f64) -> Res<Vec<Event>> {
    db.execute_batch(TABLE)?;
    let mut q = db.prepare("SELECT time,session,job,kind,program,detail,available_mb,pressure FROM events WHERE time BETWEEN ? AND ? ORDER BY time,rowid")?;
    let rows = q.query_map([from, to], |r| {
        Ok(Event { time: r.get(0)?, session: r.get(1)?, job: r.get(2)?, kind: r.get(3)?, program: r.get(4)?, detail: r.get(5)?,
                   available: r.get(6)?, pressure: r.get(7)? })
    })?;
    let mut all: Vec<Event> = rows.collect::<Result<_, _>>()?;
    crate::sims::setup_db(db)?;
    let mut q = db.prepare("SELECT time,session,name,text FROM sim_events WHERE time BETWEEN ? AND ?")?;
    let rows = q.query_map([from, to], |r| {
        Ok(Event { time: r.get(0)?, session: r.get(1)?, job: None, kind: "simulator".into(), program: r.get(2)?, detail: r.get(3)?,
                   available: None, pressure: 0 })
    })?;
    all.extend(rows.collect::<Result<Vec<_>, _>>()?);
    all.sort_by(|a, b| a.time.total_cmp(&b.time));
    Ok(all)
}

fn line(e: &Event, labels: &mut Labels) -> String {
    let who = labels.session(&e.session);
    let what = if e.kind == "simulator" { labels.simulator(&e.program) } else { labels.program(&e.program) };
    let job = e.job.map_or(String::new(), |id| match labels.jobs.get(&id).filter(|n| **n != e.program) {
        Some(name) => format!("job #{id} {name} ({what})"),
        None => format!("job #{id} ({what})"),
    });
    let d = &e.detail;
    let text = match e.kind.as_str() {
        "asked" => format!("{who} asked to run {job}: {d}"),
        "refused" => format!("{who} was refused {what}: {d}"),
        "blocked" => format!("{who} was stopped from running {what} directly: {d}"),
        "waiting" => format!("{job} is waiting: {d}"),
        "started" => format!("{job} started{}", if d.is_empty() { String::new() } else { format!(": {d}") }),
        "needs user" => format!("{job} needs the user to decide: {d}"),
        "ran while off" => format!("{who} ran {what} with Heavy off"),
        "setting" => d.clone(),
        "simulator" => format!("{who}, {what}: {d}"),
        kind => format!("{job} {kind}{}", if d.is_empty() { String::new() } else { format!(": {d}") }),
    };
    let memory = match e.available {
        Some(mb) if ["asked", "started", "needs user", "blocked", "over its estimate", "finished"].contains(&e.kind.as_str()) => {
            format!(" [{} available{}]", gb(mb), if e.pressure >= 2 { ", under pressure" } else { "" })
        }
        _ => String::new(),
    };
    text + &memory
}

pub struct Ask {
    pub hours: f64,
    pub around: Option<String>,
    pub note: Option<String>,
    pub print: bool,
}

/// `heavy log`: the timeline with real names, for the user and their agents.
pub fn show_log(cfg: &Config, hours: f64) -> Res<i32> {
    let names = session_names(cfg, &sys::processes()?);
    let mut labels = Labels { private: false, names, jobs: HashMap::new(), sessions: vec![], programs: vec![] };
    let mut out = String::new();
    Store::open(cfg)?.locked(|t| {
        labels.jobs = t.jobs("", [])?.into_iter().map(|j| (j.id, j.name)).collect();
        for e in read(t.db, now() - hours * 3600.0, now())? {
            out += &format!("{}  {}\n", local(t.db, e.time, "%m-%d %H:%M:%S")?, line(&e, &mut labels));
        }
        Ok(())
    })?;
    if out.is_empty() {
        out = "Nothing recorded in that time.\n".into();
    }
    let _ = std::io::stdout().write_all(out.as_bytes());
    Ok(0)
}

pub fn report(cfg: &Config, ask: Ask) -> Res<i32> {
    let mut s = Store::open(cfg)?;
    let mut to = now();
    let mut from = to - ask.hours * 3600.0;
    if let Some(clock) = &ask.around {
        // The latest time today or yesterday that the clock said this.
        let at: Option<f64> = s.locked(|t| Ok(t.db.query_row(
            "SELECT CAST(strftime('%s', date('now','localtime')||' '||time(?), 'utc') AS REAL)", [clock], |r| r.get(0))?))?;
        let Some(mut at) = at else {
            say("use a time such as 15:30");
            return Ok(EX_USAGE);
        };
        if at > to {
            at -= 86400.0;
        }
        (from, to) = (at - ask.hours * 1800.0, (at + ask.hours * 1800.0).min(to));
    }
    let samples = crate::snapshot::memory_between(cfg, from, to)?;
    let text = s.locked(|t| compose(cfg, t, from, to, ask.note.as_deref(), &samples))?;
    if ask.print {
        let _ = std::io::stdout().write_all(text.as_bytes());
        return Ok(0);
    }
    let folder = cfg.home.join("reports");
    sys::private_dir(&folder)?;
    let stamp = s.locked(|t| local(t.db, now(), "%Y-%m-%d-%H%M%S"))?;
    let path = folder.join(format!("heavy-report-{stamp}.md"));
    std::fs::write(&path, text)?;
    sys::private_file(&path)?;
    say("report written. Nothing has been sent: read it through, then attach it to a GitHub issue if you're happy with it");
    let _ = writeln!(std::io::stdout(), "{}", path.display());
    Ok(0)
}

fn compose(cfg: &Config, t: &Tx, from: f64, to: f64, note: Option<&str>, samples: &[(f64, f64, i64, f64, f64)]) -> Res<String> {
    let events = read(t.db, from, to)?;
    let mut labels = Labels { private: true, names: HashMap::new(), jobs: HashMap::new(), sessions: vec![], programs: vec![] };
    let m = cfg.memory()?;
    let mut out = format!(
        "# Heavy problem report\n\n## What went wrong\n\n{}\n\n## Setup\n\n- Heavy {}, {}, {}, {} kept free\n- {}\n- {} memory, {} available now\n",
        note.map(str::trim).filter(|n| !n.is_empty()).unwrap_or("(Describe what you expected and what happened instead.)"),
        env!("CARGO_PKG_VERSION"), if cfg.is_off() { "off" } else { "on" }, cfg.together.map_or("as many jobs at once as fit".into(), |n| format!("at most {n} jobs at once")), gb(cfg.reserve_mb()), sys::describe(), gb(m.total_mb), gb(m.available_mb));
    let own = std::fs::read_to_string(cfg.home.join("commands.txt")).unwrap_or_default();
    let own = own.lines().filter(|l| l.starts_with("heavy ") || l.starts_with("light ")).count();
    out += &format!("- {own} command rules of the user's own\n- Covers {} to {}\n", local(t.db, from, "%Y-%m-%d %H:%M")?, local(t.db, to, "%Y-%m-%d %H:%M")?);

    out += "\n## Timeline\n\n";
    for e in &events {
        out += &format!("- {} {}\n", local(t.db, e.time, "%H:%M:%S")?, line(e, &mut labels));
    }
    if events.is_empty() {
        out += "Nothing recorded.\n";
    }

    // What agents did after being stopped is often the whole story.
    let mut ignored = String::new();
    for (i, e) in events.iter().enumerate().filter(|(_, e)| e.kind == "blocked" && e.detail == NEEDS_HEAVY) {
        let sent = events[i..].iter().any(|n| ["asked", "ran while off"].contains(&n.kind.as_str()) && n.session == e.session && n.program == e.program);
        if !sent {
            ignored += &format!("- {} {} never sent {} to Heavy in this period\n", local(t.db, e.time, "%H:%M:%S")?,
                                labels.session(&e.session), labels.program(&e.program));
        }
    }
    if !ignored.is_empty() {
        out += &format!("\n## Stopped, and not sent to Heavy\n\n{ignored}");
    }

    let ids: HashSet<i64> = events.iter().filter_map(|e| e.job).collect();
    let jobs: Vec<Job> = t.jobs("WHERE submitted<=? AND IFNULL(ended,?)>=? ORDER BY id", [to, to, from])?;
    let jobs: Vec<&Job> = jobs.iter().filter(|j| ids.contains(&j.id) || j.ended.is_some()).collect();
    if !jobs.is_empty() {
        out += "\n## Jobs\n\n| Job | Session | Program | Asked for | Peak | Waited | Ran | Result |\n|---|---|---|---|---|---|---|---|\n";
        let span = |a: Option<f64>, b: Option<f64>| match (a, b) { (Some(a), Some(b)) => format!("{:.0}s", (b - a).max(0.0)), _ => "-".into() };
        for j in jobs {
            out += &format!("| #{} | {} | {} | {} | {} | {} | {} | {}{} |\n", j.id, labels.session(&j.session), labels.program(&program(cfg, &j.args())),
                            gb(j.mem), gb(j.peak), span(Some(j.submitted), j.started.or(j.ended)), span(j.started, j.ended), j.state,
                            j.code.map_or(String::new(), |c| format!(", exit {c}")));
        }
    }

    if samples.is_empty() {
        out += "\n## Memory\n\nNo history: it is recorded only while the Heavy app is open.\n";
    } else {
        out += "\n## Memory\n\n| Time | Available | Pressure | Swap | Used by AI |\n|---|---|---|---|---|\n";
        // The lowest moment in each slice, so short dips aren't averaged away.
        for slice in samples.chunks(samples.len().div_ceil(40)) {
            let (time, avail, _, swap, ai) = *slice.iter().min_by(|a, b| a.1.total_cmp(&b.1)).unwrap_or(&slice[0]);
            let level = match slice.iter().map(|s| s.2).max() { Some(4) => "critical", Some(2) => "warning", _ => "normal" };
            out += &format!("| {} | {} | {level} | {} | {} |\n", local(t.db, time, "%H:%M")?, gb(avail), gb(swap), gb(ai));
        }
    }
    out += "\n---\nSessions, unfamiliar programs and renamed simulators are replaced with labels. Commands, folders and chats are never \
            included. \"What went wrong\" is exactly as written.\n";
    Ok(out)
}
