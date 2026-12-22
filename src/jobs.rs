//! Waiting for a turn, running a job, and keeping track of every process it starts.
use crate::config::{Config, MARGIN_MB, NOISY_CPU, OVER, TOGETHER_MB, UNPROVEN};
use crate::sims::promised;
use crate::store::{now, Job, Store, Tx};
use crate::sys::{self, Procs};
use crate::{gb, say, Res};
use rusqlite::params;
use std::collections::{BTreeMap, HashMap};
use std::io::IsTerminal;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const EX_DECISION: i32 = 75;
/// Waiting for something that is itself waiting for you.
pub const EX_DEADLOCK: i32 = 7;
pub const EX_CANCELLED: i32 = 130;

/// pid -> start time
pub type Family = BTreeMap<i32, String>;

/// Every live process of a job: descendants, its process group, and ones seen before.
pub fn family(root: Option<i32>, known: &Family, procs: &Procs) -> Family {
    let mut live: Family = known
        .iter()
        .filter(|(pid, start)| procs.get(pid).is_some_and(|p| p.start == **start))
        .map(|(pid, start)| (*pid, start.clone()))
        .collect();
    let mut kids: HashMap<i32, Vec<i32>> = HashMap::new();
    for (pid, p) in procs {
        if Some(p.pgid) == root {
            live.insert(*pid, p.start.clone());
        }
        kids.entry(p.ppid).or_default().push(*pid);
    }
    let mut todo: Vec<i32> = live.keys().copied().collect();
    while let Some(pid) = todo.pop() {
        for kid in kids.get(&pid).into_iter().flatten() {
            if !live.contains_key(kid) {
                live.insert(*kid, procs[kid].start.clone());
                todo.push(*kid);
            }
        }
    }
    live.remove(&(std::process::id() as i32));
    live
}

/// A process and everything beneath it.
pub fn tree(pid: i32, procs: &Procs) -> Family {
    let known = procs.get(&pid).map(|p| (pid, p.start.clone())).into_iter().collect();
    family(None, &known, procs)
}

pub fn footprint(f: &Family) -> f64 {
    f.keys().map(|pid| sys::footprint_mb(*pid)).sum()
}

fn top_apps() -> Res<String> {
    let mut groups: HashMap<String, f64> = HashMap::new();
    for (pid, p) in sys::processes()? {
        *groups.entry(sys::app_name(&p.command)).or_default() += sys::footprint_mb(pid);
    }
    let mut list: Vec<_> = groups.into_iter().collect();
    list.sort_by(|a, b| b.1.total_cmp(&a.1));
    Ok(list.iter().take(3).map(|(n, mb)| format!("{n} {}", gb(*mb))).collect::<Vec<_>>().join(", "))
}

/// What a job may really use: its estimate, or more if this command has never finished before.
pub fn likely(t: &Tx, j: &Job) -> Res<f64> {
    Ok(if proven(t, j)? { j.mem } else { j.mem * UNPROVEN })
}

/// This command has finished here before, so its reservation covers what it really used.
fn proven(t: &Tx, j: &Job) -> Res<bool> {
    Ok(!t.jobs("WHERE argv=? AND cwd=? AND state='done' LIMIT 1", [&j.argv, &j.cwd])?.is_empty())
}

/// This job has waited long enough that nothing new may take the memory it needs. In turns: if whatever is
/// in its way hasn't ended after a while, others go ahead again, so nothing is held up for good.
pub fn overdue(cfg: &Config, j: &Job) -> bool {
    (now() - j.submitted) as i64 / (cfg.hold.max(1.0) as i64) % 2 == 1
}

/// Whether the job would clearly fit beside the running ones: as asked with room to spare, and still just fit
/// if every job turns out bigger than it said.
fn roomy(cfg: &Config, t: &Tx, j: &Job) -> Res<bool> {
    let m = cfg.memory()?;
    let most = likely(t, j)? + promised(t, true)?;
    Ok(m.pressure < 2 && (j.mem + promised(t, false)? + MARGIN_MB + TOGETHER_MB).max(most) <= m.available_mb)
}

/// Why the job can't run beside the ones already running, or None if it clearly can.
fn crowded(cfg: &Config, t: &Tx, j: &Job, busy: &[Job], procs: &Procs, passing: bool) -> Res<Option<String>> {
    let no = |why: String| Ok(Some(why));
    if busy.len() >= cfg.together {
        return no(if cfg.together == 1 { "one job at a time".into() } else { format!("{} jobs at most", cfg.together) });
    }
    if j.exclusive {
        return no("a performance test runs alone".into());
    }
    if let Some(b) = busy.iter().find(|b| b.exclusive) {
        return no(format!("#{} is a performance test and runs alone", b.id));
    }
    if passing {
        // Or a stream of small jobs could keep a big one from ever fitting.
        return no("a bigger job ahead gets the next chance".into());
    }
    if let Some(b) = busy.iter().find(|b| b.cwd == j.cwd && !j.apart && !b.apart) {
        return no(format!("#{} is working in the same folder", b.id));
    }
    if let Some(b) = busy.iter().find(|b| b.state == "running" && now() - b.swelled < cfg.calm) {
        return no(format!("#{} is using more than it asked for and still growing", b.id));
    }
    for b in busy.iter().filter(|b| b.started.is_some_and(|at| now() - at < cfg.stagger)) {
        if !proven(t, b)? {
            return no("letting the last job show what it needs".into());
        }
    }
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    let used: f64 = procs.values().map(|p| p.cpu).sum(); // everything, not only Heavy's jobs
    if busy.len() >= 2 && used / cores > cfg.together_cpu {
        return no("the processor is busy".into());
    }
    if !roomy(cfg, t, j)? {
        let (m, need, promised) = (cfg.memory()?, likely(t, j)?, promised(t, false)?);
        let allowing = if need > j.mem { format!(" (allowing {} because it hasn't run here before)", gb(need)) } else { String::new() };
        return no(format!("not clearly enough memory for both: {} available, up to {} promised to running jobs, this one needs {}{allowing}",
                          gb(m.available_mb), gb(promised), gb(j.mem)));
    }
    Ok(None)
}

/// How much more memory would have to come free before the job fits.
pub fn missing(cfg: &Config, t: &Tx, j: &Job) -> Res<f64> {
    Ok(j.mem + MARGIN_MB + promised(t, false)? - cfg.memory()?.available_mb)
}

/// Why the job can't start now, or None if it can.
fn shortage(cfg: &Config, t: &Tx, j: &Job) -> Res<Option<String>> {
    if j.approved {
        return Ok(None);
    }
    let (m, promised) = (cfg.memory()?, promised(t, false)?);
    let short = j.mem + MARGIN_MB + promised - m.available_mb;
    if short > 0.0 {
        return Ok(Some(format!(
            "{} short (needs {} plus a {} safety margin, {} available{})",
            gb(short), gb(j.mem), gb(MARGIN_MB), gb(m.available_mb),
            if promised > 0.0 { format!(", {} of it promised to a job or simulator still starting", gb(promised)) } else { String::new() }
        )));
    }
    Ok((m.pressure >= 2).then(|| {
        format!("{} reports memory pressure ({})", sys::NAME, if m.pressure >= 4 { "critical" } else { "warning" })
    }))
}

pub const ROOM_NOW: &str = "there is enough memory now";

/// A paused job's reason dates from when it was paused. Say how things are now instead.
pub fn refresh(cfg: &Config, t: &Tx, j: &mut Job) -> Res<()> {
    if j.state == "parked" && j.asked.is_some() {
        j.note = shortage(cfg, t, j)?.unwrap_or_else(|| {
            format!("{ROOM_NOW}, but nothing is standing by to start it: run {}", resume_command(j.id))
        });
    }
    Ok(())
}

/// How this agent should put a job back in line. Only some can keep a command running in the background.
pub fn resume_command(id: i64) -> String {
    if ["CLAUDE_CODE_SESSION_ID", "OPENCODE_SESSION_ID"].iter().any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty())) {
        format!("`heavy resume {id}` in the background")
    } else {
        format!("`heavy resume {id} --background`")
    }
}

/// What to do about a job that needs the user.
pub fn choices(id: i64) -> String {
    format!(
        "FIRST run {}: it keeps the job in line and starts it by \
         itself once memory frees up. THEN ask the user to choose: (a) close something, and it starts \
         on its own; (b) run anyway and accept slowdowns: `heavy approve {id}`; (c) drop it: \
         `heavy cancel {id}`. If they are away, leave the resumed job waiting, get on with work that \
         doesn't depend on it, and mention it in your report.", resume_command(id)
    )
}

pub fn sleep(seconds: f64) {
    let end = Instant::now() + Duration::from_secs_f64(seconds);
    while Instant::now() < end && !sys::stop_requested() {
        std::thread::sleep(Duration::from_millis(50));
    }
}

enum Turn {
    Start(Job),
    Exit(i32),
    Wait { msg: String, why: Option<String>, line: i32 },
    Ask(String),
    /// Behind this session's own job, which looks like a server rather than work.
    Stuck(Job),
}

/// Wait for the slot, then run the job. Returns the exit code to pass on.
pub fn drive(cfg: &Config, s: &mut Store, id: i64) -> Res<i32> {
    let mut last = String::new();
    let mut blocked: Option<Instant> = None;
    let mut own_idle: Option<Instant> = None;
    let exe = std::env::current_exe()?;
    let written = || std::fs::metadata(&exe).and_then(|m| m.modified()).ok();
    let version = written();
    let mut told = false;
    let mut logged: HashMap<String, Instant> = HashMap::new(); // so a reason that comes and goes isn't repeated
    loop {
        if sys::stop_requested() {
            s.locked(|t| {
                t.finish(id, "cancelled", "stopped while waiting")?;
                t.job(id)?.map_or(Ok(()), |j| t.log_job(cfg, &j, "was cancelled", "its command was stopped while waiting"))
            })?;
            return Ok(EX_CANCELLED);
        }
        let procs = sys::processes()?;
        let turn = s.locked(|t| {
            t.reap(cfg, &procs)?;
            let j = t.job(id)?.ok_or("job disappeared from the queue")?;
            if j.cancel || j.state != "queued" {
                if j.state == "queued" {
                    t.finish(id, "cancelled", "")?;
                }
                say(&format!("#{id} was cancelled"));
                return Ok(Turn::Exit(EX_CANCELLED));
            }
            if cfg.is_off() {
                let state = if j.service { "serving" } else { "running" };
                t.update("state=?, started=?, family='{}', root=NULL, note='started because Heavy was turned off'",
                         params![state, now(), id])?;
                t.log_job(cfg, &j, "started", "Heavy was turned off, so nothing was checked")?;
                return Ok(Turn::Start(j));
            }
            let busy = t.jobs("WHERE state IN ('running','lingering')", [])?;
            // A job that doesn't fit lets others pass once it has asked the user, or while nothing is running:
            // then only programs outside Heavy can make room for it, and waiting idle would help nobody.
            // If it nearly fits, the last job's memory may still be coming free, so give that a moment.
            let (ended, freed) = t.last_ended()?;
            let settled = now() - ended >= cfg.settle;
            let held: f64 = busy.iter().map(|b| footprint(&b.known()).max(b.mem)).sum();
            let (mut ahead, mut settling, mut next_chance) = (0, false, false);
            let (mut first, mut line) = (true, 0);
            let mut holding: Option<i64> = None;
            for q in t.queue()?.iter().take_while(|q| q.id != id) {
                line += 1;
                let lacks = if ahead > 0 || q.approved { 0.0 } else { missing(cfg, t, q)? };
                let soon = busy.is_empty() && !settled && lacks <= freed.max(4096.0);
                if ahead > 0 {
                    ahead += 1;
                } else if !busy.is_empty() && overdue(cfg, q) && lacks <= held && !roomy(cfg, t, q)? {
                    // Small jobs that each fit could otherwise keep the place busy forever.
                    holding = Some(q.id);
                    ahead += 1;
                } else if (q.asked.is_some() || (busy.is_empty() && !soon)) && shortage(cfg, t, q)?.is_some() {
                    settling |= soon;
                    // Those passing may only pair up if the big job couldn't fit even once they had all finished.
                    next_chance |= lacks <= held;
                } else if !busy.is_empty() && !j.exclusive && !q.exclusive && (!first || lacks - held + likely(t, &j)? <= 0.0)
                    && crowded(cfg, t, q, &busy, &procs, false)?.is_some()
                {
                    // It has to wait for a running job anyway. The first in line will still fit then, with this one
                    // beside it; those behind it get that promise when they are first.
                    first = false;
                } else {
                    ahead += 1;
                }
            }
            let crowd = if busy.is_empty() { None } else { crowded(cfg, t, &j, &busy, &procs, next_chance)? };
            // A job that ends by itself keeps working; one that sits idle is probably waiting to be used.
            let idle = busy.iter().find(|b| crowd.is_some() && b.state == "running" && b.session == j.session && {
                let live = family(None, &b.known(), &procs);
                !live.is_empty() && live.keys().map(|p| procs[p].cpu).sum::<f64>() < 3.0
            });
            match idle {
                None => own_idle = None,
                Some(b) if own_idle.get_or_insert_with(Instant::now).elapsed().as_secs_f64() >= cfg.park_after => {
                    t.update("state='parked', note=?", params![format!("stuck behind #{}, which holds the slot but is idle", b.id), id])?;
                    t.log_job(cfg, &j, "stopped waiting", &format!("stuck behind the same session's #{}, which is idle", b.id))?;
                    return Ok(Turn::Stuck(b.clone()));
                }
                Some(_) => {}
            }
            if crowd.is_some() || ahead > 0 || settling {
                if ahead > 0 {
                    blocked = None; // but keep counting while a smaller job passes
                }
                let mut msg = format!("#{id} queued, {line} waiting ahead");
                if settling && ahead == 0 {
                    msg = format!("#{id} queued, letting memory settle first");
                }
                if let Some(q) = holding {
                    msg += &format!("; #{q} has waited long for memory, so it goes next");
                }
                if let Some(b) = busy.first() {
                    let doing = if b.state == "running" { "running" } else { "still closing down" };
                    msg += &format!("; {doing}: #{} {}", b.id, b.name);
                }
                return Ok(Turn::Wait { msg, why: crowd.filter(|_| ahead == 0), line });
            }
            let short = if busy.is_empty() { shortage(cfg, t, &j)? } else { None }; // or already checked
            let Some(why) = short else {
                let state = if j.service { "serving" } else { "running" };
                t.update("state=?, started=?, family='{}', root=NULL, note=''", params![state, now(), id])?;
                let mut how = if busy.is_empty() { "nothing else running".to_string() }
                              else { format!("beside {}", busy.iter().map(|b| format!("#{}", b.id)).collect::<Vec<_>>().join(", ")) };
                if j.approved {
                    how += ", memory check skipped because the user approved it";
                }
                t.log_job(cfg, &j, "started", &how)?;
                return Ok(Turn::Start(j));
            };
            let own = t.jobs("WHERE state='serving' AND session=? ORDER BY peak DESC LIMIT 1", [&j.session])?;
            let why = match own.first().map(|o| (o, footprint(&o.known()))) {
                Some((o, mb)) if mb >= cfg.linger_mb => format!("{why}; your own #{} ({}), which stays open, is using {}", o.id, o.name, gb(mb)),
                _ => why,
            };
            let waited = blocked.get_or_insert_with(Instant::now).elapsed().as_secs_f64();
            if j.asked.is_none() && waited >= cfg.park_after && settled {
                // Fixing the shortage for a job at least this big fixes it for this one too.
                let covered = t.jobs(
                    "WHERE state IN ('parked','queued') AND approved=0 AND asked>? AND mem>=? AND id<>?",
                    params![now() - cfg.ask_quiet, j.mem, id],
                )?;
                if covered.is_empty() {
                    t.update("state='parked', asked=?, note=?", params![now(), why, id])?;
                    t.log_job(cfg, &j, "needs user", &why)?;
                    return Ok(Turn::Ask(why));
                }
            }
            Ok(Turn::Wait { msg: format!("#{id} waiting for memory"), why: Some(why), line })
        })?;
        match turn {
            Turn::Start(j) => return execute(cfg, s, &j),
            Turn::Exit(code) => return Ok(code),
            Turn::Wait { msg, why, line } => {
                if !told && s.locked(|t| t.job(id))?.is_some_and(|j| j.service) {
                    say(&format!("this stays open, so you won't be woken when it starts, only when it closes. To be woken \
                                  when it starts, also run `heavy wait --started {id}` in the background"));
                }
                told = true;
                // Amounts in the reason change constantly, so on their own they aren't news.
                let gist = why.iter().flat_map(|w| w.chars()).filter(|c| !c.is_ascii_digit()).collect::<String>() + &msg;
                if gist != last {
                    let text = why.as_ref().map_or(msg.clone(), |w| format!("{msg}: {w}"));
                    say(&text);
                    // `msg` can name another job, so the log gets the reason alone.
                    let reason = why.unwrap_or_else(|| if msg.contains("settle") { "letting memory settle first" } else { "others are ahead" }.into());
                    // Only the first in line has reasons worth keeping; the rest would repeat them.
                    let key: String = if line > 0 { "behind".into() } else { reason.chars().filter(|c| !c.is_ascii_digit()).collect() };
                    let news = logged.get(&key).is_none_or(|at| at.elapsed().as_secs() >= 300);
                    s.locked(|t| {
                        t.update("note=?", params![text, id])?;
                        if news {
                            t.job(id)?.map_or(Ok(()), |j| t.log_job(cfg, &j, "waiting", &reason))?;
                        }
                        Ok(())
                    })?;
                    if news {
                        logged.insert(key, Instant::now());
                    }
                    last = gist;
                }
                sleep(cfg.poll);
                if written().is_some_and(|w| Some(w) != version) {
                    // Heavy was updated: go on as the new version, or its rules wouldn't reach those already waiting.
                    // The process stays the same, so the job keeps its place. If this fails, just keep waiting.
                    let _ = sys::replace_self(Command::new(&exe).args(["carry-on", &id.to_string()]));
                }
            }
            Turn::Stuck(b) => {
                say(&format!(
                    "#{id} can't start: your own #{} ({}) is ahead of it, idle, and keeping it from starting. If #{} is \
                     something you keep open, like an emulator or server, run `heavy stays-open {}` and then \
                     {}. If it has hung, `heavy cancel {}`. If it is just slow, \
                     only resume #{id}.", b.id, b.name, b.id, b.id, resume_command(id), b.id));
                return Ok(EX_DEADLOCK);
            }
            Turn::Ask(why) => {
                say(&format!("#{id} NEEDS A DECISION FROM THE USER: {why}. Tell them this comes from Heavy, the resource manager."));
                say(&format!("Biggest users of memory now: {}.", top_apps()?));
                say(&choices(id));
                return Ok(EX_DECISION);
            }
        }
    }
}

/// Ask the job's processes to stop, then force any that remain after 10 seconds.
pub fn stop_family(root: Option<i32>, known: &Family, mut reap_child: impl FnMut()) -> Res<()> {
    let mut live = known.clone();
    for (force, patience) in [(false, 10), (true, 3)] {
        live = family(root, &live, &sys::processes()?);
        for pid in live.keys() {
            sys::stop(*pid, force);
        }
        let end = Instant::now() + Duration::from_secs(patience);
        while Instant::now() < end {
            reap_child();
            live = family(root, &live, &sys::processes()?);
            if live.is_empty() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    Ok(())
}

fn execute(cfg: &Config, s: &mut Store, j: &Job) -> Res<i32> {
    let id = j.id;
    let argv: Vec<String> = serde_json::from_str(&j.argv)?;
    let open = if j.service { "; it stays open, so other jobs can run beside it" } else { "" };
    say(&format!("#{id} started: {} (reserved {}){open}", j.name, gb(j.mem)));
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]).current_dir(&j.cwd).env("HEAVY_TICKET", id.to_string());
    if std::io::stdin().is_terminal() {
        cmd.stdin(Stdio::null());
    }
    sys::isolate(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            s.locked(|t| {
                t.finish(id, "failed", &e.to_string())?;
                t.log_job(cfg, j, "could not start", if e.kind() == std::io::ErrorKind::NotFound { "no such program" } else { "the system refused to run it" })?;
                t.update("code=127", [id])
            })?;
            say(&format!("#{id} could not start: {e}"));
            return Ok(127);
        }
    };
    let root = Some(child.id() as i32);
    let helpers_before = sys::helpers_mb(&sys::processes()?);
    let mut called = vec![false; helpers_before.len()];
    let me = std::process::id() as i32;
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    let (mut known, mut peak, mut warned) = (Family::new(), 0.0f64, false);
    let (mut level, mut swelled) = (j.mem * OVER, 0.0);
    let (mut noise, mut pressured) = (Vec::new(), false);
    let mut interval = cfg.poll.min(0.3);
    let status = loop {
        let procs = sys::processes()?;
        known = family(root, &known, &procs);
        for i in known.keys().filter_map(|p| sys::helper_of(&procs.get(p)?.command)) {
            called[i] = true;
        }
        let helpers = sys::helpers_mb(&procs);
        let outside: f64 = (0..helpers.len()).filter(|i| called[*i]).map(|i| (helpers[i] - helpers_before[i]).max(0.0)).sum();
        let used = footprint(&known) + outside;
        peak = peak.max(used);
        if j.exclusive {
            let other: f64 = procs.iter().filter(|(p, _)| **p != me && !known.contains_key(p)).map(|(_, i)| i.cpu).sum();
            noise.push(other / cores);
            pressured |= cfg.memory()?.pressure >= 2;
        }
        if used > level {
            (level, swelled) = (used * 1.05, now());
        }
        if used > j.mem * OVER && !warned {
            warned = true;
            let text = format!("using {}, more than its {} estimate", gb(used), gb(j.mem));
            say(&format!("#{id} is {text}"));
            s.locked(|t| t.log_job(cfg, j, "over its estimate", &text))?;
        }
        let cancelled = s.locked(|t| {
            t.update("root=?, family=?, peak=?, swelled=?", params![root, serde_json::to_string(&known)?, peak, swelled, id])?;
            Ok(t.job(id)?.is_some_and(|j| j.cancel))
        })?;
        if cancelled || sys::stop_requested() {
            stop_family(root, &known, || {
                let _ = child.try_wait();
            })?;
            child.wait()?;
            s.locked(|t| {
                t.finish(id, "cancelled", "")?;
                t.log_job(cfg, j, "was stopped", if cancelled { "cancelled through Heavy" } else { "its own command was stopped" })?;
                t.update("code=?", [EX_CANCELLED as i64, id])
            })?;
            say(&format!("#{id} stopped"));
            let asked = sys::helper_names(&called);
            if !asked.is_empty() {
                say(&format!("it had handed work to {asked}, which Heavy can't stop: check that nothing is still running there"));
            }
            return Ok(EX_CANCELLED);
        }
        let end = Instant::now() + Duration::from_secs_f64(interval);
        let mut done = child.try_wait()?;
        while done.is_none() && Instant::now() < end && !sys::stop_requested() {
            std::thread::sleep(Duration::from_millis(20));
            done = child.try_wait()?;
        }
        if let Some(status) = done {
            break status;
        }
        interval = (interval * 1.15).min(cfg.poll); // often at first, so short jobs are measured well
    };
    let code = sys::exit_code(status);
    let procs = sys::processes()?;
    let left = family(root, &known, &procs);
    let held = footprint(&left);
    let mut note = String::new();
    if j.exclusive {
        let avg = noise.iter().sum::<f64>() / noise.len().max(1) as f64;
        note = format!("background CPU averaged {avg:.0}%");
        note = if avg > NOISY_CPU || pressured {
            let extra = if pressured { "; memory pressure during the run" } else { "" };
            format!("NOISY, treat measurements as unreliable: {note}{extra}")
        } else {
            format!("quiet run: {note}")
        };
        say(&format!("#{id} {note}"));
    }
    let lingering = !left.is_empty() && held >= cfg.linger_mb;
    let state = if lingering { "lingering" } else if code == 0 { "done" } else { "failed" };
    s.locked(|t| {
        t.finish(id, state, &note)?;
        let mut how = format!("exit code {code}, peak {}", gb(peak));
        if !note.is_empty() {
            how += &format!(", {note}");
        }
        if lingering {
            how += &format!(", but left processes using {}, so its place stays taken", gb(held));
        }
        t.log_job(cfg, j, "finished", &how)?;
        t.update("code=?, peak=?, family=?", params![code, peak, serde_json::to_string(&left)?, id])
    })?;
    if lingering {
        let pids: Vec<String> = left.keys()
            .map(|p| format!("{} {p}", procs.get(p).map_or("process".into(), |i| sys::app_name(&i.command)))).collect();
        say(&format!(
            "#{id} left processes using {} ({}); its place stays taken until they exit or shrink, 10 minutes at most",
            gb(held), pids.join(", ")
        ));
    }
    say(&format!("#{id} finished with exit code {code}, peak memory {}", gb(peak)));
    Ok(code)
}
