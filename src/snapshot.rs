//! What the app shows: who owns every process, and how memory changed over time.
//! Read-only apart from its own history file, ~/.heavy/history.db.
use crate::config::Config;
use crate::jobs::tree;
use crate::sims;
use crate::store::{now, Job, Store, ACTIVE};
use crate::sys::{self, Procs};
use crate::Res;
use rusqlite::{params, Connection};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

const SAMPLE_EVERY: f64 = 10.0;
const KEEP_DAYS: f64 = 7.0;
/// AI work outside Heavy is worth pointing out from this size.
const LOOSE_MB: f64 = 1024.0;
const AI_APPS: &[&str] = &["Claude", "ChatGPT", "Codex", "Ollama", "ComfyUI", "LM Studio", "Cursor", "Superset",
                          "Antigravity"];
const AI_COMMANDS: &[(&str, &str)] = &[("claude", "Claude Code"), ("codex", "Codex"), ("opencode", "OpenCode"),
                                       ("gemini", "Gemini CLI"), ("aider", "Aider"), ("copilot", "Copilot CLI"),
                                       ("cursor-agent", "Cursor"), ("agy", "Antigravity CLI"), ("Antigravity", "Antigravity"),
                                       // On Linux: the app, and the agent that JetBrains editors run.
                                       ("antigravity-app", "Antigravity"), ("antigravity", "Antigravity")];

#[derive(Clone, Serialize)]
struct Session {
    id: String,
    name: String,
    agent: String,
    cwd: String,
    status: String,
    pid: i32,
}

/// Sessions Claude Code has registered on this computer and that are still running.
/// Only the .json records are read; the .key files beside them are secrets.
fn claude_sessions(cfg: &Config, procs: &Procs) -> Vec<Session> {
    let Ok(dir) = std::fs::read_dir(&cfg.sessions) else { return vec![] };
    dir.flatten()
        .filter(|f| f.path().extension().is_some_and(|e| e == "json"))
        .filter_map(|f| serde_json::from_str::<Value>(&std::fs::read_to_string(f.path()).ok()?).ok())
        .filter_map(|v| {
            let pid = v["pid"].as_i64()? as i32;
            // The process must have started when the record says, or the pid was reused.
            let started = v["startedAt"].as_f64()? / 1000.0;
            if !procs.contains_key(&pid) || (sys::start_epoch(pid)? - started).abs() > 300.0 {
                return None;
            }
            let text = |k: &str| v[k].as_str().unwrap_or("").to_string();
            let cwd = text("cwd");
            let name = Some(text("name")).filter(|n| !n.is_empty());
            Some(Session {
                id: text("sessionId"),
                name: name.unwrap_or_else(|| cwd.rsplit(['/', '\\']).next().unwrap_or("Session").to_string()),
                agent: "Claude Code".into(),
                status: text("status"),
                cwd,
                pid,
            })
        })
        .collect()
}

/// Names of the running sessions, by id.
pub fn session_names(cfg: &Config, procs: &Procs) -> HashMap<String, String> {
    claude_sessions(cfg, procs).into_iter().map(|s| (s.id, s.name)).collect()
}

/// The agents above this process, nearest first.
fn agents_above(procs: &Procs) -> Vec<i32> {
    let (mut found, mut at) = (vec![], sys::parent_pid());
    for _ in 0..64 {
        let Some(p) = procs.get(&at).filter(|_| at > 1) else { break };
        if agent_command(&p.command).is_some() {
            found.push(at);
        }
        at = p.ppid;
    }
    found
}

fn nearest_agent(procs: &Procs) -> Option<i32> {
    agents_above(procs).first().copied()
}

/// The process that stands for the agent's whole session, as the app shows it.
pub fn outer_agent(procs: &Procs) -> Option<i32> {
    agents_above(procs).last().copied()
}

/// The agent process behind this command, so Heavy notices when it ends. (0, "") if there is none.
pub fn agent_of(cfg: &Config, procs: &Procs, session: &str) -> (i32, String) {
    let pid = claude_sessions(cfg, procs).into_iter().find(|s| s.id == session).map(|s| s.pid)
        .or_else(|| nearest_agent(procs));
    pid.and_then(|p| Some((p, procs.get(&p)?.start.clone()))).unwrap_or((0, String::new()))
}

fn base(command: &str) -> &str {
    command.rsplit('/').next().unwrap_or(command)
}

fn agent_command(command: &str) -> Option<&'static str> {
    AI_COMMANDS.iter().find(|(c, _)| *c == base(command)).map(|(_, name)| *name)
}

#[derive(Serialize)]
struct ProcessRow {
    pid: i32,
    name: String,
    mb: f64,
    job: Option<i64>,
}

#[derive(Serialize)]
struct Group {
    id: String,
    /// session, ai_app or other
    kind: &'static str,
    name: String,
    session: Option<Session>,
    mb: f64,
    /// Part of `mb` that runs under Heavy.
    job_mb: f64,
    /// Work a session started without Heavy, not counting the agent itself.
    loose_mb: f64,
    skipped_heavy: bool,
    count: usize,
    processes: Vec<ProcessRow>,
}

struct View {
    groups: Vec<Group>,
    /// (pid, start, session id, session name) of every process tied to a session.
    owned: Vec<(i32, String, String, String)>,
}

type Remembered = HashMap<(i32, String), (String, String)>;

fn view(cfg: &Config, procs: &Procs, jobs: &[Job], remembered: &Remembered, sims: &[Value]) -> Res<View> {
    let mut sessions: HashMap<i32, Session> =
        claude_sessions(cfg, procs).into_iter().map(|s| (s.pid, s)).collect();
    let mut in_job: HashMap<i32, &Job> = HashMap::new();
    for j in jobs {
        for (pid, start) in j.known() {
            if procs.get(&pid).is_some_and(|p| p.start == start) {
                in_job.insert(pid, j);
            }
        }
    }
    let chain = |pid: i32| {
        let mut path = vec![];
        let mut at = pid;
        while let Some(p) = procs.get(&at).filter(|_| at > 1 && path.len() < 64) {
            path.push(at);
            at = p.ppid;
        }
        path
    };
    // Agents with no session record: the outermost matching process stands for the session.
    for (pid, p) in procs {
        let Some(agent) = agent_command(&p.command) else { continue };
        let path = chain(*pid);
        if path.iter().any(|x| sessions.get(x).is_some_and(|s| s.pid == *x && !s.id.starts_with("pid-")))
            || path[1..].iter().any(|x| agent_command(&procs[x].command).is_some())
            || p.command.contains(".app/Contents/MacOS/Claude")
        {
            continue;
        }
        sessions.insert(*pid, Session {
            id: format!("pid-{pid}"), name: format!("{agent} session"), agent: agent.into(),
            cwd: String::new(), status: String::new(), pid: *pid,
        });
    }
    let by_id: HashMap<&str, &Session> = sessions.values().map(|s| (s.id.as_str(), s)).collect();
    // Simulators detach from whoever opened them, so go by Heavy's notes: pid -> (label, session id).
    let mut in_sim: HashMap<i32, (String, Option<String>)> = HashMap::new();
    let droids = crate::android::running(cfg)?.into_iter().map(|o| (o.pid, o.avd, "Android emulator"));
    for (root, udid, what) in sys::simulators()?.into_iter().map(|(pid, udid)| (pid, udid, "Simulator")).chain(droids) {
        let sim = sims.iter().find(|s| s["udid"] == udid.as_str());
        let label = format!("{what}: {}", sim.and_then(|s| s["name"].as_str()).unwrap_or("unknown"));
        let user = sim.filter(|s| matches!(s["state"].as_str(), Some("booting" | "in_use" | "away")));
        for pid in tree(root, procs).into_keys() {
            in_sim.insert(pid, (label.clone(), user.and_then(|s| s["session"].as_str().map(String::from))));
        }
    }
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    let mut owned = vec![];
    for (pid, p) in procs {
        // A job's own record first, then the launch chain, then what was seen before it detached.
        let submitted_by = in_job.get(pid).and_then(|j| by_id.get(j.session.as_str()).copied());
        let holder = in_sim.get(pid).and_then(|(_, s)| by_id.get(s.as_deref()?).copied());
        let session = holder.or(submitted_by).or_else(|| chain(*pid).iter().find_map(|x| sessions.get(x))).cloned().or_else(|| {
            let past = in_job.get(pid).map(|j| (j.session.clone(), "Ended session".to_string()))
                .or_else(|| remembered.get(&(*pid, p.start.clone())).cloned())?;
            Some(by_id.get(past.0.as_str()).map(|s| (*s).clone()).unwrap_or(Session {
                id: past.0, name: past.1, agent: String::new(), cwd: String::new(),
                status: "ended".into(), pid: 0,
            }))
        });
        let app = match sys::app_name(&p.command) {
            _ if in_sim.contains_key(pid) => in_sim[pid].0.clone(),
            n if n == "com.apple.Virtualization.VirtualMachine" => "Virtual machine (often Docker)".to_string(),
            n => n,
        };
        let mb = match sys::footprint_mb(*pid) {
            v if v > 0.0 => v,
            _ => p.rss_mb, // another user's process: the exact figure isn't readable
        };
        let job = in_job.get(pid).map(|j| j.id);
        let (id, kind, name) = match &session {
            Some(s) => {
                owned.push((*pid, p.start.clone(), s.id.clone(), s.name.clone()));
                (format!("session:{}", s.id), "session", s.name.clone())
            }
            None if AI_APPS.contains(&app.as_str()) => (format!("app:{app}"), "ai_app", app.clone()),
            None => (format!("app:{app}"), "other", app.clone()),
        };
        let is_agent = session.as_ref().is_some_and(|s| s.pid == *pid);
        let g = groups.entry(id.clone()).or_insert_with(|| Group {
            id, kind, name, session, mb: 0.0, job_mb: 0.0, loose_mb: 0.0, skipped_heavy: false, count: 0,
            processes: vec![],
        });
        g.mb += mb;
        g.count += 1;
        if job.is_some() {
            g.job_mb += mb;
        } else if g.kind == "session" && !is_agent && !in_sim.contains_key(pid) {
            g.loose_mb += mb;
        }
        g.processes.push(ProcessRow { pid: *pid, name: base(&p.command).to_string(), mb, job });
    }
    let mut groups: Vec<Group> = groups.into_values().collect();
    for g in &mut groups {
        g.skipped_heavy = g.loose_mb >= LOOSE_MB;
        g.processes.sort_by(|a, b| b.mb.total_cmp(&a.mb));
        g.processes.truncate(30);
    }
    groups.sort_by(|a, b| b.mb.total_cmp(&a.mb));
    Ok(View { groups, owned })
}

fn open_history(cfg: &Config) -> Res<Connection> {
    sys::private_dir(&cfg.home)?;
    let path = cfg.home.join("history.db");
    let db = Connection::open(&path)?;
    sys::private_file(&path)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS samples(time REAL PRIMARY KEY, available REAL, total REAL, pressure INT,
            swap REAL, jobs REAL, ai REAL, other REAL, top TEXT);
         CREATE TABLE IF NOT EXISTS seen(pid INT, start TEXT, session TEXT, name TEXT, PRIMARY KEY(pid,start));",
    )?;
    Ok(db)
}

fn load_jobs(cfg: &Config, procs: &Procs, recent: usize) -> Res<(Vec<Job>, Vec<Job>)> {
    Store::open(cfg)?.locked(|t| {
        t.reap(cfg, procs)?;
        let mut active = t.jobs(&format!("WHERE state IN {ACTIVE} ORDER BY state='queued', state='parked', prio DESC, id"), [])?;
        for j in &mut active {
            crate::jobs::refresh(cfg, t, j)?;
        }
        Ok((
            active,
            t.jobs(&format!("WHERE state NOT IN {ACTIVE} ORDER BY ended DESC LIMIT {recent}"), [])?,
        ))
    })
}

/// Commands can contain secrets in their arguments, so the app gets the name, not the argv.
fn job_json(j: &Job) -> Value {
    json!({"id": j.id, "name": j.name, "cwd": j.cwd, "session": j.session, "mem_mb": j.mem, "peak_mb": j.peak,
           "exclusive": j.exclusive, "state": j.state, "approved": j.approved, "asked": j.asked.is_some(),
           "submitted": j.submitted, "started": j.started, "ended": j.ended, "code": j.code, "note": j.note})
}

pub fn snapshot(cfg: &Config, record: bool) -> Res<String> {
    let procs = sys::processes()?;
    let (active, recent) = load_jobs(cfg, &procs, 100)?;
    let mut db = open_history(cfg)?;
    let remembered: Remembered = db
        .prepare("SELECT pid,start,session,name FROM seen")?
        .query_map([], |r| Ok(((r.get(0)?, r.get(1)?), (r.get(2)?, r.get(3)?))))?
        .collect::<Result<_, _>>()?;
    // A problem with Xcode's tools shouldn't hide everything else.
    let sims = sims::overview(cfg, &mut Store::open(cfg)?, &procs).unwrap_or_default();
    let v = view(cfg, &procs, &active, &remembered, &sims)?;
    let (m, swap, time) = (cfg.memory()?, sys::swap_used_mb()?, now());
    if record {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for ((pid, start), _) in remembered.iter().filter(|((p, s), _)| !procs.get(p).is_some_and(|x| x.start == *s)) {
            tx.execute("DELETE FROM seen WHERE pid=? AND start=?", params![pid, start])?;
        }
        for (pid, start, id, name) in v.owned.iter().filter(|o| !remembered.contains_key(&(o.0, o.1.clone()))) {
            tx.execute("INSERT OR REPLACE INTO seen VALUES(?,?,?,?)", params![pid, start, id, name])?;
        }
        let last: f64 = tx.query_row("SELECT IFNULL(MAX(time),0) FROM samples", [], |r| r.get(0))?;
        if time - last >= SAMPLE_EVERY {
            let sum = |f: &dyn Fn(&Group) -> f64| v.groups.iter().map(f).sum::<f64>();
            let top: Vec<Value> = v.groups.iter().take(12)
                .map(|g| json!({"name": g.name, "kind": g.kind, "mb": g.mb.round()})).collect();
            tx.execute("INSERT INTO samples VALUES(?,?,?,?,?,?,?,?,?)", params![
                time, m.available_mb, m.total_mb, m.pressure, swap, sum(&|g| g.job_mb),
                sum(&|g| if g.kind == "other" { 0.0 } else { g.mb - g.job_mb }),
                sum(&|g| if g.kind == "other" { g.mb - g.job_mb } else { 0.0 }),
                serde_json::to_string(&top)?])?;
            tx.execute("DELETE FROM samples WHERE time<?", [time - KEEP_DAYS * 86400.0])?;
        }
        tx.commit()?;
    }
    let jobs = |list: &[Job]| list.iter().map(job_json).collect::<Vec<_>>();
    Ok(json!({"version": env!("CARGO_PKG_VERSION"), "time": time, "available_mb": m.available_mb, "total_mb": m.total_mb, "pressure": m.pressure,
              "swap_mb": swap, "reserve_mb": cfg.reserve_mb(), "enabled": !cfg.is_off(), "groups": v.groups, "simulators": sims,
              "active": jobs(&active), "recent": jobs(&recent)}).to_string())
}

/// (time, available, pressure, swap, used by AI) for each sample in a period.
pub fn memory_between(cfg: &Config, from: f64, to: f64) -> Res<Vec<(f64, f64, i64, f64, f64)>> {
    let db = open_history(cfg)?;
    let mut q = db.prepare("SELECT time,available,pressure,swap,jobs+ai FROM samples WHERE time BETWEEN ? AND ? ORDER BY time")?;
    let rows = q.query_map([from, to], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn history(cfg: &Config, hours: f64) -> Res<String> {
    let since = now() - hours * 3600.0;
    let bucket = (hours * 3600.0 / 400.0).max(SAMPLE_EVERY);
    let db = open_history(cfg)?;
    let samples: Vec<Value> = db
        .prepare("SELECT MAX(time),MIN(available),MAX(pressure),MAX(swap),AVG(jobs),AVG(ai),AVG(other) \
                  FROM samples WHERE time>?1 GROUP BY CAST(time/?2 AS INT) ORDER BY 1")?
        .query_map([since, bucket], |r| {
            Ok(json!({"time": r.get::<_, f64>(0)?, "available_mb": r.get::<_, f64>(1)?,
                      "pressure": r.get::<_, i64>(2)?, "swap_mb": r.get::<_, f64>(3)?,
                      "jobs_mb": r.get::<_, f64>(4)?, "ai_mb": r.get::<_, f64>(5)?,
                      "other_mb": r.get::<_, f64>(6)?}))
        })?
        .collect::<Result<_, _>>()?;
    let mut peaks: HashMap<(String, String), (f64, f64)> = HashMap::new();
    let mut q = db.prepare("SELECT time,top FROM samples WHERE time>?")?;
    let mut rows = q.query([since])?;
    while let Some(r) = rows.next()? {
        let (time, top): (f64, String) = (r.get(0)?, r.get(1)?);
        for g in serde_json::from_str::<Vec<Value>>(&top).unwrap_or_default() {
            let key = (g["name"].as_str().unwrap_or("").to_string(), g["kind"].as_str().unwrap_or("").to_string());
            let mb = g["mb"].as_f64().unwrap_or(0.0);
            let best = peaks.entry(key).or_insert((mb, time));
            if mb > best.0 {
                *best = (mb, time);
            }
        }
    }
    let mut peaks: Vec<_> = peaks.into_iter().collect();
    peaks.sort_by(|a, b| b.1 .0.total_cmp(&a.1 .0));
    let peaks: Vec<Value> = peaks.iter().take(20)
        .map(|((name, kind), (mb, time))| json!({"name": name, "kind": kind, "mb": mb, "time": time})).collect();
    Ok(json!({"bucket_seconds": bucket, "samples": samples, "peaks": peaks}).to_string())
}
