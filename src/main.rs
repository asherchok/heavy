//! heavy - one shared queue for memory-hungry jobs.
//!
//! One heavy job runs at a time, and only when the memory it needs is available. State lives in
//! ~/.heavy/queue.db. There is no background service: each waiting `heavy run` checks the queue itself.
mod agents;
mod android;
mod config;
mod hook;
mod install;
mod jobs;
mod report;
mod rules;
mod sims;
mod snapshot;
mod store;
mod sys;

pub use agents::session_id;
use clap::{Parser, Subcommand};
use config::{Config, DEFAULT_MB};
use jobs::{drive, stop_family, EX_CANCELLED, EX_DEADLOCK, EX_DECISION};
use rusqlite::params;
use std::io::Write;
use std::process::Command;
use store::{now, Job, Store, ACTIVE};

pub type Res<T> = Result<T, Box<dyn std::error::Error>>;

pub const EX_USAGE: i32 = 2;
const EX_DUP: i32 = 3;
const EX_CRASHLOOP: i32 = 4;
const EX_MANAGER: i32 = 70;

pub fn say(msg: &str) {
    let _ = writeln!(std::io::stderr(), "[Heavy] {msg}");
}

pub fn gb(mb: f64) -> String {
    format!("{:.1} GB", mb / 1024.0)
}

#[derive(Parser)]
#[command(name = "heavy", version, about = "Heavy: the resource manager that decides when memory-hungry jobs run.")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum AgentsCmd {
    /// Use Heavy in these agents (user's call only)
    On {
        #[arg(required = true)]
        agents: Vec<agents::Agent>,
        #[arg(long)]
        user_said_so: bool,
    },
    /// Take Heavy out of these agents; their big jobs no longer wait (user's call only)
    Off {
        #[arg(required = true)]
        agents: Vec<agents::Agent>,
        #[arg(long)]
        user_said_so: bool,
    },
}

#[derive(Subcommand)]
enum Cmd {
    /// Queue a job, wait for its turn, run it
    Run {
        /// Peak memory estimate, such as 14G
        #[arg(long, value_parser = parse_mem)]
        mem: Option<f64>,
        /// Performance test: report background noise
        #[arg(long)]
        exclusive: bool,
        /// It stays open until closed (an emulator, a server): let other jobs run beside it
        #[arg(long)]
        stays_open: bool,
        /// It shares no files with other jobs from this folder, so it may run beside them
        #[arg(long)]
        independent: bool,
        #[arg(long)]
        name: Option<String>,
        /// Return at once and keep the job going, even if the tool that ran this ends its background commands
        #[arg(long)]
        background: bool,
        /// Queue even if the same job is active
        #[arg(long)]
        again: bool,
        /// Run a job that crashed twice in the last hour
        #[arg(long)]
        retry_crash: bool,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Show memory, running and waiting jobs
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Follow an existing job
    Wait {
        id: i64,
        /// Return as soon as it starts, for something that stays open
        #[arg(long)]
        started: bool,
    },
    /// Keep waiting for a turn after Heavy was updated
    #[command(hide = true)]
    CarryOn { id: i64 },
    /// Put a parked or lost job back in line
    Resume {
        id: i64,
        /// Ignore the memory check
        #[arg(long)]
        approved_by_user: bool,
        /// Return at once and keep waiting, even if the tool that ran this ends its background commands
        #[arg(long)]
        background: bool,
    },
    /// Let a waiting job ignore the memory check (user's call only)
    Approve { id: i64 },
    /// Drop or stop a job
    Cancel {
        id: i64,
        /// Required for another session's job
        #[arg(long)]
        user_said_so: bool,
    },
    /// Move a job to the front (user's call only)
    Bump { id: i64 },
    /// Say a running job is something you keep open, so it stops holding up other jobs
    StaysOpen {
        id: i64,
        /// Required for another session's job
        #[arg(long)]
        user_said_so: bool,
    },
    /// Show or set how much memory jobs must leave free, such as 3G (user's call only)
    Reserve { size: Option<String> },
    /// Show or set the most jobs at once (0 = as many as fit in memory, the default; user's call only)
    Together { most: Option<usize> },
    /// Show which commands Heavy looks out for, and where to add your own
    Commands,
    /// Share iOS simulators and Android emulators: get one, say when you are done, see who has what
    Sim {
        #[command(subcommand)]
        cmd: sims::SimCmd,
    },
    /// What Heavy decided and why, newest last (kept for 7 days)
    Log {
        #[arg(long, default_value_t = 2.0)]
        hours: f64,
    },
    /// Write a problem report to share, with names replaced. Sends nothing
    Report {
        /// How much time to cover
        #[arg(long, default_value_t = 2.0)]
        hours: f64,
        /// When it happened, such as 15:30 (default: just now)
        #[arg(long)]
        around: Option<String>,
        /// What went wrong, in your own words
        #[arg(long)]
        note: Option<String>,
        /// Show it instead of writing a file
        #[arg(long)]
        print: bool,
    },
    /// Turn Heavy on
    On {
        /// Only if it went off because the app was closed
        #[arg(long, hide = true)]
        app_opened: bool,
    },
    /// Turn Heavy off: jobs start at once and nothing is stopped (user's call only)
    Off {
        /// Turn it on again when the app next opens
        #[arg(long, hide = true)]
        until_app_opens: bool,
        #[arg(long)]
        user_said_so: bool,
    },
    /// Set Heavy up for the coding agents on this computer, or bring an earlier setup up to date
    Install {
        /// Only for these, such as claude,codex (user's call only). Without it, a first install covers every agent found
        #[arg(long, value_delimiter = ',')]
        agents: Option<Vec<agents::Agent>>,
        #[arg(long)]
        user_said_so: bool,
    },
    /// Show which coding agents use Heavy, and turn it on or off for each
    Agents {
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        cmd: Option<AgentsCmd>,
    },
    /// Remove Heavy from every coding agent and delete the command (user's call only)
    Uninstall {
        /// Also delete its history, saved reports and your command list
        #[arg(long)]
        delete_data: bool,
        #[arg(long)]
        user_said_so: bool,
    },
    /// Everything the app shows, as JSON
    #[command(hide = true)]
    Snapshot {
        /// Also add a sample to the memory history
        #[arg(long)]
        record: bool,
    },
    /// Memory over time, as JSON
    #[command(hide = true)]
    History {
        #[arg(long, default_value_t = 24.0)]
        hours: f64,
    },
    /// Print the rules agents get, for one that `heavy install` doesn't set up
    Rules,
    /// Check a command for an agent (reads the hook's JSON on stdin)
    #[command(hide = true)]
    Hook {
        #[arg(long, value_enum, default_value = "claude")]
        agent: agents::Agent,
    },
}

fn parse_mem(text: &str) -> Result<f64, String> {
    let t = text.trim().to_uppercase();
    let t = t.strip_suffix('B').unwrap_or(&t);
    let (number, unit) = match (t.strip_suffix('G'), t.strip_suffix('M')) {
        (Some(n), _) => (n, 1024.0),
        (_, Some(n)) => (n, 1.0),
        _ => (t, 1024.0),
    };
    match number.trim().parse::<f64>() {
        Ok(v) if v > 0.0 && v.is_finite() => Ok(v * unit),
        _ => Err("use a size such as 14G or 800M".into()),
    }
}

/// This process, as recorded in the queue: pid and start time.
fn me(procs: &sys::Procs) -> Res<(i32, String)> {
    let pid = std::process::id() as i32;
    Ok((pid, procs.get(&pid).ok_or("can't find this process")?.start.clone()))
}

struct Request {
    mem: Option<f64>,
    exclusive: bool,
    service: bool,
    apart: bool,
    name: Option<String>,
    again: bool,
    retry_crash: bool,
    argv: Vec<String>,
}

fn run(cfg: &Config, r: Request) -> Res<i32> {
    if r.argv.is_empty() {
        say("nothing to run; use: heavy run --mem 8G -- command args");
        return Ok(EX_USAGE);
    }
    let mut s = Store::open(cfg)?;
    if let Some(ticket) = std::env::var("HEAVY_TICKET").ok().and_then(|t| t.parse().ok()) {
        if s.locked(|t| t.job(ticket))?.is_some_and(|p| p.state == "running") {
            drop(s); // already inside a slot: use the parent's
            let e = sys::replace_self(&mut sys::program(&r.argv, "."));
            say(&format!("could not start {}: {e}", r.argv[0]));
            return Ok(127);
        }
    }
    if cfg.is_off() {
        drop(s);
        report::note(cfg, &session_id(), "ran while off", &report::program(cfg, &r.argv), "");
        tell_off(cfg);
        let e = sys::replace_self(&mut sys::program(&r.argv, "."));
        say(&format!("could not start {}: {e}", r.argv[0]));
        return Ok(127);
    }
    sys::catch_stop_requests();
    let label = report::program(cfg, &r.argv);
    let name = r.name.unwrap_or_else(|| label.clone());
    let r = Request { service: r.service || rules::stays_open(&r.argv), name: None, ..r };
    let text = serde_json::to_string(&r.argv)?;
    let cwd = std::env::current_dir()?.to_str().ok_or("folder name isn't valid text")?.to_string();
    let session = session_id();
    let procs = sys::processes()?;
    let (owner, start) = me(&procs)?;
    let total = cfg.memory()?.total_mb;
    let id = s.locked(|t| {
        t.reap(cfg, &procs)?;
        let runs = t.jobs("WHERE argv=? AND cwd=? AND state='done' ORDER BY id DESC LIMIT 5", [&text, &cwd])?;
        let past = runs
            .iter()
            .map(|j| j.peak)
            .fold(0.0, f64::max);
        let mem = match r.mem {
            Some(m) if past > m => {
                say(&format!("earlier runs peaked at {}, so reserving that, not {}", gb(past), gb(m)));
                past
            }
            // Asking for too much only makes it wait longer. The same command can do more work another time,
            // so this needs two runs, leaves half as much again, and trusts the estimate at least halfway.
            Some(m) if runs.len() >= 2 && (past * 1.5).max(m / 2.0) < m * 0.9 => {
                let less = (past * 1.5).max(m / 2.0);
                say(&format!("earlier runs peaked at {}, so reserving {}, not {}", gb(past), gb(less), gb(m)));
                less
            }
            Some(m) => m,
            None if past > 0.0 => (past * 1.1).max(512.0),
            None => DEFAULT_MB,
        };
        if mem + cfg.reserve_mb() > total {
            say(&format!("refused: {} plus a {} margin can never fit in this computer's {}", gb(mem), gb(cfg.reserve_mb()), gb(total)));
            t.log(cfg, &session, None, "refused", &label, &format!("{} can never fit in this computer", gb(mem)))?;
            return Ok(Err(EX_USAGE));
        }
        let same = t.jobs(
            "WHERE argv=? AND cwd=? AND session=? AND (state IN ('queued','parked','running','serving') \
             OR (state='lost' AND started IS NULL AND ended>?)) ORDER BY id DESC",
            params![text, cwd, session, now() - 3600.0],
        )?;
        if let (Some(d), false) = (same.first(), r.again) {
            let verb = if d.state == "parked" || d.state == "lost" { "resume" } else { "wait" };
            say(&format!(
                "not submitted: this session already has the same job, #{} ({}). Follow it with `heavy {verb} {}`, \
                 or add --again if the code changed and you need a fresh run.",
                d.id, if d.state == "lost" { "it was stopped while waiting" } else { &d.state }, d.id
            ));
            t.log(cfg, &session, None, "refused", &label, &format!("it already has the same job, #{} ({})", d.id, d.state))?;
            return Ok(Err(EX_DUP));
        }
        let recent = t.jobs(
            "WHERE argv=? AND cwd=? AND state IN ('done','failed','lingering') AND ended>? ORDER BY id DESC LIMIT 2",
            params![text, cwd, now() - 3600.0],
        )?;
        if recent.len() == 2 && recent.iter().all(|j| j.code.is_some_and(crashed)) && !r.retry_crash {
            say("refused: this job crashed twice in the last hour. Find out why or tell the user; \
                 use --retry-crash once something has changed.");
            t.log(cfg, &session, None, "refused", &label, "it crashed twice in the last hour")?;
            return Ok(Err(EX_CRASHLOOP));
        }
        t.db.execute(
            "INSERT INTO jobs(name,argv,cwd,session,mem,exclusive,service,apart,state,owner,owner_start,submitted) \
             VALUES(?,?,?,?,?,?,?,?,'queued',?,?,?)",
            params![name, text, cwd, session, mem, r.exclusive, r.service, r.apart, owner, start, now()],
        )?;
        let id = t.db.last_insert_rowid();
        let mut wants = match r.mem {
            Some(m) if m < mem => format!("{} asked for, {} reserved because earlier runs used that much", gb(m), gb(mem)),
            Some(m) if m > mem => format!("{} asked for, {} reserved because earlier runs used less", gb(m), gb(mem)),
            Some(m) => format!("{} asked for", gb(m)),
            None => format!("no estimate given, {} reserved", gb(mem)),
        };
        for (yes, text) in [(r.exclusive, ", performance test"), (r.service, ", stays open")] {
            wants += if yes { text } else { "" };
        }
        t.log(cfg, &session, Some(id), "asked", &label, &wants)?;
        Ok(Ok(id))
    })?;
    match id {
        Ok(id) => drive(cfg, &mut s, id),
        Err(code) => Ok(code),
    }
}

/// Only the process that was already waiting may do this: it became this version in place. Windows can't do that, so there
/// the new version runs below the waiting process and takes its job over.
fn carry_on(cfg: &Config, id: i64) -> Res<i32> {
    let mut s = Store::open(cfg)?;
    sys::catch_stop_requests();
    let (owner, start) = me(&sys::processes()?)?;
    let mine = s.locked(|t| {
        let mine = t.job(id)?.is_some_and(|j| j.state == "queued" && (j.owner == owner && j.owner_start == start
            || cfg!(windows) && j.owner == sys::parent_pid()));
        if mine {
            t.update("owner=?, owner_start=?", params![owner, start, id])?;
        }
        Ok(mine)
    })?;
    if !mine {
        say(&format!("#{id} isn't waiting here; use `heavy resume {id}` for a parked job"));
        return Ok(EX_USAGE);
    }
    drive(cfg, &mut s, id)
}

fn resume(cfg: &Config, id: i64, approved: bool) -> Res<i32> {
    let mut s = Store::open(cfg)?;
    sys::catch_stop_requests();
    let procs = sys::processes()?;
    let (owner, start) = me(&procs)?;
    let ok = s.locked(|t| {
        t.reap(cfg, &procs)?;
        match t.job(id)? {
            Some(j) if j.state == "parked" || j.state == "lost" => {
                t.update(
                    "state='queued', owner=?, owner_start=?, cancel=0, note='', ended=NULL, \
                     approved=MAX(approved,?), session=?",
                    params![owner, start, approved, session_id(), id],
                )?;
                t.log_job(cfg, &j, "back in line", if approved { "approved by the user" } else { "" })?;
                Ok(true)
            }
            other => {
                let state = other.map_or("no such job".to_string(), |j| j.state);
                say(&match state.as_str() {
                    "queued" => format!("#{id} is already waiting in line, so there is nothing to do"),
                    "running" | "serving" => format!("#{id} is already running, so there is nothing to do"),
                    _ => format!("#{id} can't be resumed ({state})"),
                });
                Ok(false)
            }
        }
    })?;
    if ok { drive(cfg, &mut s, id) } else { Ok(EX_USAGE) }
}

/// Run this same command apart from the tool that started it, and return once its job is in line. Codex ends
/// everything a command leaves running, even with nohup, so the copy gets a session of its own.
fn in_background(cfg: &Config, id: Option<i64>) -> Res<i32> {
    let logs = cfg.home.join("logs");
    sys::private_dir(&cfg.home)?;
    sys::private_dir(&logs)?;
    for old in std::fs::read_dir(&logs)?.flatten() {
        let age = old.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if age.is_some_and(|a| a.as_secs() > 7 * 86400) {
            let _ = std::fs::remove_file(old.path());
        }
    }
    let since = now();
    let path = logs.join(format!("{}-{}.log", since as i64, std::process::id()));
    let file = std::fs::File::create(&path)?;
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(at) = args.iter().position(|a| a == "--background") {
        args.remove(at);
    }
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.args(args).stdin(std::process::Stdio::null()).stdout(file.try_clone()?).stderr(file);
    let mut child = sys::start_apart(&mut cmd)?;
    let owner = child.id() as i32;
    let off = cfg.is_off();
    let mut s = Store::open(cfg)?;
    loop {
        // Look before asking whether it ended: a quick job can be over already.
        let ended = child.try_wait()?;
        let job = s.locked(|t| t.jobs("WHERE owner=? AND (id=? OR submitted>=?) ORDER BY id DESC LIMIT 1", params![owner, id, since]))?;
        if let Some(j) = job.first() {
            say(&format!("#{0} carries on by itself, even after this command ends. Its output goes to {1}. Now run `heavy wait {0}`: \
                          it ends when the job does, with the job's exit code. If that gets cut off, run it again.", j.id, path.display()));
            return Ok(0);
        }
        if let Some(status) = ended {
            let _ = std::io::stderr().write_all(&std::fs::read(&path)?);
            return Ok(sys::exit_code(status));
        }
        if off && id.is_none() {
            say(&format!("Heavy is off, so this started at once. Its output goes to {}", path.display()));
            return Ok(0);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn wait(cfg: &Config, id: i64, started: bool) -> Res<i32> {
    let mut s = Store::open(cfg)?;
    loop {
        let procs = sys::processes()?;
        let job = s.locked(|t| {
            t.reap(cfg, &procs)?;
            let mut job = t.job(id)?;
            if let Some(j) = &mut job {
                jobs::refresh(cfg, t, j)?;
            }
            Ok(job)
        })?;
        let Some(j) = job else {
            say("no such job");
            return Ok(EX_USAGE);
        };
        match j.state.as_str() {
            "running" | "serving" if started => {
                say(&format!("#{id} has started: {}", j.name));
                return Ok(0);
            }
            "queued" | "running" | "serving" => std::thread::sleep(std::time::Duration::from_secs_f64(cfg.poll)),
            "parked" if j.asked.is_none() => {
                say(&format!("#{id} stopped waiting: {}", j.note));
                return Ok(EX_DEADLOCK);
            }
            "parked" => {
                if j.note.starts_with(jobs::ROOM_NOW) {
                    say(&format!("#{id}: {}. Do that now; the user doesn't have to decide anything", j.note));
                } else {
                    say(&format!("#{id} needs a decision from the user: {}", j.note));
                    say(&jobs::choices(id));
                }
                return Ok(EX_DECISION);
            }
            state => {
                say(&format!("#{id} {state}, exit code {} {}", code_text(&j), j.note));
                return Ok(j.code.unwrap_or(1));
            }
        }
    }
}

fn cancel(cfg: &Config, id: i64, user_said_so: bool) -> Res<i32> {
    let mut s = Store::open(cfg)?;
    let procs = sys::processes()?;
    let found = s.locked(|t| {
        t.reap(cfg, &procs)?;
        let Some(j) = t.job(id)?.filter(|j| ["queued", "parked", "running", "serving", "lingering"].contains(&j.state.as_str())) else {
            say(&format!("#{id} is not active"));
            return Ok(None);
        };
        if j.session != session_id() && !user_said_so {
            say(&format!("#{id} belongs to another session. Only cancel it if the user asked: add --user-said-so"));
            return Ok(None);
        }
        t.update("cancel=1", [id])?;
        if j.state == "queued" || j.state == "parked" {
            t.finish(id, "cancelled", "")?;
        }
        t.log_job(cfg, &j, "cancel requested", if j.session == session_id() { "by its own session" } else { "by the user, or another session on their word" })?;
        Ok(Some(j))
    })?;
    let Some(j) = found else { return Ok(EX_USAGE) };
    // With no wrapper left to stop the job, stop it from here.
    if j.state == "lingering" || (["running", "serving"].contains(&j.state.as_str()) && !j.owner_alive(&procs)) {
        stop_family(None, &j.known(), || {})?;
        s.locked(|t| t.finish(id, "cancelled", ""))?;
    }
    say(&format!("#{id} cancelled"));
    Ok(0)
}

fn approve(cfg: &Config, id: i64) -> Res<i32> {
    Store::open(cfg)?.locked(|t| {
        let Some(j) = t.job(id)?.filter(|j| j.state == "queued" || j.state == "parked") else {
            say(&format!("#{id} is not waiting"));
            return Ok(EX_USAGE);
        };
        t.update("approved=1", [id])?;
        t.log_job(cfg, &j, "approved", "memory check waived")?;
        say(&format!("#{id} approved; it starts when nothing else is running"));
        if j.state == "parked" {
            say(&format!("nothing is standing by for it, so now run {}", jobs::resume_command(id)));
        }
        Ok(0)
    })
}

fn stays_open(cfg: &Config, id: i64, user_said_so: bool) -> Res<i32> {
    Store::open(cfg)?.locked(|t| {
        let Some(j) = t.job(id)?.filter(|j| j.state == "running") else {
            say(&format!("#{id} is not running"));
            return Ok(EX_USAGE);
        };
        if j.session != session_id() && !user_said_so {
            say(&format!("#{id} belongs to another session. Only change it if the user asked: add --user-said-so"));
            return Ok(EX_USAGE);
        }
        t.update("service=1, state='serving'", [id])?;
        t.log_job(cfg, &j, "marked as staying open", "")?;
        say(&format!("#{id} stays open, and other jobs can now run beside it"));
        Ok(0)
    })
}

fn together(cfg: &Config, most: Option<usize>) -> Res<i32> {
    if let Some(n) = most {
        sys::private_dir(&cfg.home)?;
        std::fs::write(cfg.home.join("together"), n.to_string())?;
        report::note(cfg, &session_id(), "setting", "", &if n == 0 { "No limit on the number of jobs from here on".into() } else { format!("At most {n} jobs at once from here on") });
    }
    say(&match most.or(cfg.together) {
        None | Some(0) => "as many jobs at once as fit in memory".into(),
        Some(1) => "one job at a time".into(),
        Some(n) => format!("up to {n} jobs at once, when they fit in memory"),
    });
    Ok(0)
}

fn reserve(cfg: &Config, size: Option<&str>) -> Res<i32> {
    let total = cfg.memory()?.total_mb;
    if let Some(size) = size {
        let mb = match parse_mem(size) {
            Ok(mb) if mb >= 1024.0 && mb <= total / 2.0 => mb,
            Ok(_) => {
                say(&format!("choose from 1 GB to {}, half of this computer's memory", gb(total / 2.0)));
                return Ok(EX_USAGE);
            }
            Err(e) => {
                say(&e);
                return Ok(EX_USAGE);
            }
        };
        sys::private_dir(&cfg.home)?;
        std::fs::write(cfg.home.join("reserve"), mb.to_string())?;
        report::note(cfg, &session_id(), "setting", "", &format!("{} stays free from here on", gb(mb)));
    }
    let keep = cfg.reserve_mb();
    say(&format!("{} stays free, so memory use can reach {} of {} before a job has to wait", gb(keep), gb(total - keep), gb(total)));
    Ok(0)
}

fn bump(cfg: &Config, id: i64) -> Res<i32> {
    Store::open(cfg)?.locked(|t| {
        let Some(j) = t.job(id)?.filter(|j| j.state == "queued" || j.state == "parked") else {
            say(&format!("#{id} is not waiting"));
            return Ok(EX_USAGE);
        };
        t.log_job(cfg, &j, "moved to the front", "")?;
        t.update("prio=(SELECT MAX(prio)+1 FROM jobs WHERE state IN ('queued','parked'))", [id])?;
        say(&format!("#{id} moved to the front"));
        Ok(0)
    })
}

/// Ended by the system: above 128 on Unix and in Git's bash, and 0xC....... on Windows, which is negative here.
fn crashed(code: i32) -> bool {
    code > 128 || (0xC000_0000..0xD000_0000).contains(&(code as u32))
}

fn code_text(j: &Job) -> String {
    j.code.map_or("none".into(), |c| c.to_string())
}

pub fn ago(t: f64) -> String {
    let m = ((now() - t).max(0.0) / 60.0) as i64;
    if m < 60 { format!("{m}m") } else { format!("{}h{:02}m", m / 60, m % 60) }
}

fn status(cfg: &Config, json: bool) -> Res<i32> {
    let procs = sys::processes()?;
    let (active, recent) = Store::open(cfg)?.locked(|t| {
        t.reap(cfg, &procs)?;
        let mut active = t.jobs(&format!("WHERE state IN {ACTIVE} ORDER BY state='queued', state='parked', prio DESC, id"), [])?;
        for j in &mut active {
            jobs::refresh(cfg, t, j)?;
        }
        Ok((
            active,
            t.jobs(&format!("WHERE state NOT IN {ACTIVE} ORDER BY ended DESC LIMIT 5"), [])?,
        ))
    })?;
    let m = cfg.memory()?;
    let enabled = !cfg.is_off();
    let mut out = String::new();
    if json {
        out = serde_json::json!({"available_mb": m.available_mb, "total_mb": m.total_mb, "pressure": m.pressure,
                                 "reserve_mb": cfg.reserve_mb(), "enabled": enabled, "active": active, "recent": recent}).to_string() + "\n";
    } else {
        let level = match m.pressure { 1 => "normal", 2 => "warning", 4 => "critical", _ => "unknown" };
        out += &format!("Memory: {} of {} available, {} stays free, pressure {level}{}\n", gb(m.available_mb), gb(m.total_mb), gb(cfg.reserve_mb()),
                        if enabled { "" } else { "   (Heavy is OFF)" });
        out += if active.is_empty() { "Active: nothing running or waiting\n" } else { "Active:\n" };
        for j in &active {
            let since = if ["running", "serving", "lingering"].contains(&j.state.as_str()) { j.started } else { None };
            let folder = j.cwd.rsplit(['/', '\\']).next().unwrap_or("");
            out += &format!("  #{:<4} {:<9} {:<6} {:<24.24} reserved {}, peak {}  {folder}  {}\n",
                            j.id, j.state, ago(since.unwrap_or(j.submitted)), j.name, gb(j.mem), gb(j.peak), j.note);
        }
        if !recent.is_empty() {
            out += "Recent:\n";
        }
        for j in &recent {
            out += &format!("  #{:<4} {:<9} {:<6} {:<24.24} exit {}, peak {}  {}\n", j.id, j.state,
                            ago(j.ended.unwrap_or(j.submitted)), j.name, code_text(j), gb(j.peak), j.note);
        }
    }
    let _ = std::io::stdout().write_all(out.as_bytes());
    Ok(0)
}

/// Agents need the user's word for these; a person typing in a terminal doesn't.
fn users_call(what: &str, user_said_so: bool) -> bool {
    let agent = agents::is_agent();
    if agent && !user_said_so {
        say(&format!("this is the user's call. If they asked for it: `{what} --user-said-so`"));
    }
    !agent || user_said_so
}

/// The file's first line says who turned Heavy off; the rest are sessions that have been told.
fn turn_off(cfg: &Config, until_app_opens: bool) -> Res<i32> {
    sys::private_dir(&cfg.home)?;
    std::fs::write(cfg.off_flag(), if until_app_opens { "app\n" } else { "user\n" })?;
    report::note(cfg, &session_id(), "setting", "", if until_app_opens { "Heavy was turned off by quitting the app" } else { "Heavy was turned off" });
    say("Heavy is off: jobs start at once, including any that were waiting, and no command is stopped. `heavy on` turns it back on");
    Ok(0)
}

fn turn_on(cfg: &Config, app_opened: bool) -> Res<i32> {
    if app_opened && !std::fs::read_to_string(cfg.off_flag()).is_ok_and(|t| t.starts_with("app")) {
        return Ok(0); // it is on, or the user switched it off themselves
    }
    match std::fs::remove_file(cfg.off_flag()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        Err(_) => {}
        Ok(()) => report::note(cfg, &session_id(), "setting", "", "Heavy was turned on"),
    }
    say("Heavy is on");
    Ok(0)
}

/// Tell each session once that Heavy is off.
fn tell_off(cfg: &Config) {
    let session = session_id();
    if std::fs::read_to_string(cfg.off_flag()).is_ok_and(|t| t.lines().skip(1).any(|l| l == session)) {
        return;
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(cfg.off_flag()) {
        let _ = writeln!(f, "{session}");
    }
    say("Heavy is turned off, so this starts right away with no memory check. Tell the user \
         that once, in one short line, and don't ask them to turn it on.");
}

fn print(text: Res<String>) -> Res<i32> {
    let _ = writeln!(std::io::stdout(), "{}", text?);
    Ok(0)
}

fn main() {
    sys::prepare();
    let cfg = Config::load();
    let result = match Cli::parse().cmd {
        // Inside a job, the job itself already runs apart from the agent's command.
        Cmd::Run { background: true, .. } if std::env::var_os("HEAVY_TICKET").is_none() => in_background(&cfg, None),
        Cmd::Resume { id, background: true, .. } => in_background(&cfg, Some(id)),
        Cmd::Run { mem, exclusive, stays_open, independent, name, again, retry_crash, command, .. } => {
            run(&cfg, Request { mem, exclusive, service: stays_open, apart: independent, name, again, retry_crash, argv: command })
        }
        Cmd::Status { json } => status(&cfg, json),
        Cmd::Wait { id, started } => wait(&cfg, id, started),
        Cmd::CarryOn { id } => carry_on(&cfg, id),
        Cmd::Resume { id, approved_by_user, .. } => resume(&cfg, id, approved_by_user),
        Cmd::Cancel { id, user_said_so } => cancel(&cfg, id, user_said_so),
        Cmd::Approve { id } => approve(&cfg, id),
        Cmd::Bump { id } => bump(&cfg, id),
        Cmd::StaysOpen { id, user_said_so } => stays_open(&cfg, id, user_said_so),
        Cmd::Reserve { size } => reserve(&cfg, size.as_deref()),
        Cmd::Together { most } => together(&cfg, most),
        Cmd::Commands => rules::show(&cfg),
        Cmd::Sim { .. } if !sims::has_apple(&cfg) && cfg.android.is_none() => {
            say("there are no simulators here: Android's emulator isn't installed, and Apple's simulators need a Mac with Xcode");
            Ok(EX_USAGE)
        }
        Cmd::Sim { cmd } => sims::run(&cfg, cmd),
        Cmd::Log { hours } => report::show_log(&cfg, hours),
        Cmd::Report { hours, around, note, print } => report::report(&cfg, report::Ask { hours, around, note, print }),
        Cmd::On { app_opened } => turn_on(&cfg, app_opened),
        Cmd::Off { until_app_opens, user_said_so } => {
            if users_call("heavy off", user_said_so) { turn_off(&cfg, until_app_opens) } else { Ok(EX_USAGE) }
        }
        Cmd::Install { agents, user_said_so } => {
            if agents.is_none() || users_call("heavy install --agents ...", user_said_so) { install::install(&cfg, agents) } else { Ok(EX_USAGE) }
        }
        Cmd::Agents { json, cmd: None } => install::list_agents(&cfg, json),
        Cmd::Agents { cmd: Some(cmd), .. } => {
            let (on, agents, user_said_so) = match cmd {
                AgentsCmd::On { agents, user_said_so } => (true, agents, user_said_so),
                AgentsCmd::Off { agents, user_said_so } => (false, agents, user_said_so),
            };
            let what = format!("heavy agents {} ...", if on { "on" } else { "off" });
            if users_call(&what, user_said_so) { install::set_agents(&cfg, &agents, on) } else { Ok(EX_USAGE) }
        }
        Cmd::Uninstall { delete_data, user_said_so } => {
            if users_call("heavy uninstall", user_said_so) { install::uninstall(&cfg, delete_data) } else { Ok(EX_USAGE) }
        }
        Cmd::Snapshot { record } => print(snapshot::snapshot(&cfg, record)),
        Cmd::History { hours } => print(snapshot::history(&cfg, hours)),
        Cmd::Rules => print(install::general_rules(&cfg)),
        Cmd::Hook { agent } => {
            hook::main(&cfg, agent);
            Ok(0)
        }
    };
    let code = result.unwrap_or_else(|e| {
        if sys::stop_requested() {
            return EX_CANCELLED;
        }
        let text = e.to_string().to_lowercase();
        if ["readonly", "read-only", "unable to open", "not permitted", "permission denied"].iter().any(|w| text.contains(w)) {
            say("If your commands run in a sandbox, ask to run `heavy` outside it: it has to see the whole computer and \
                 write to its own folder.");
        }
        say(&format!("Heavy is unavailable ({e}). Light work can continue; hold heavy work and tell the user."));
        EX_MANAGER
    });
    std::process::exit(code);
}
