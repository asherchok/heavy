//! The shared queue on disk, and the rules for who may hold the slot.
use crate::config::Config;
use crate::jobs::{family, footprint, Family};
use crate::sys::{self, Procs};
use crate::Res;
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::Serialize;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const ACTIVE: &str = "('queued','parked','running','serving','lingering')";

#[derive(Serialize, Clone)]
pub struct Job {
    pub id: i64,
    pub name: String,
    pub argv: String,
    pub cwd: String,
    pub session: String,
    pub mem: f64,
    pub exclusive: bool,
    /// Stays open until closed, so once started it is 'serving' and no longer holds the slot.
    pub service: bool,
    /// Its session says it shares no files with other jobs from the same folder.
    pub apart: bool,
    pub state: String,
    pub prio: i64,
    pub approved: bool,
    pub cancel: bool,
    pub owner: i32,
    pub owner_start: String,
    pub root: Option<i32>,
    pub family: String,
    pub submitted: f64,
    pub started: Option<f64>,
    pub ended: Option<f64>,
    pub asked: Option<f64>,
    pub code: Option<i32>,
    pub peak: f64,
    /// When it last used clearly more than before, if it is over its estimate.
    pub swelled: f64,
    pub note: String,
}

impl Job {
    fn read(r: &Row) -> rusqlite::Result<Job> {
        Ok(Job {
            id: r.get("id")?, name: r.get("name")?, argv: r.get("argv")?, cwd: r.get("cwd")?,
            session: r.get("session")?, mem: r.get("mem")?, exclusive: r.get("exclusive")?, service: r.get("service")?,
            apart: r.get("apart")?,
            state: r.get("state")?, prio: r.get("prio")?, approved: r.get("approved")?,
            cancel: r.get("cancel")?, owner: r.get("owner")?, owner_start: r.get("owner_start")?,
            root: r.get("root")?, family: r.get("family")?, submitted: r.get("submitted")?,
            started: r.get("started")?, ended: r.get("ended")?, asked: r.get("asked")?,
            code: r.get("code")?, peak: r.get("peak")?, swelled: r.get("swelled")?, note: r.get("note")?,
        })
    }

    pub fn owner_alive(&self, procs: &Procs) -> bool {
        procs.get(&self.owner).is_some_and(|p| p.start == self.owner_start)
    }

    pub fn known(&self) -> Family {
        serde_json::from_str(&self.family).unwrap_or_default()
    }
}

impl Job {
    pub fn args(&self) -> Vec<String> {
        serde_json::from_str(&self.argv).unwrap_or_default()
    }
}

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub struct Store {
    db: Connection,
}

impl Store {
    pub fn open(cfg: &Config) -> Res<Store> {
        sys::private_dir(&cfg.home)?;
        let path = cfg.home.join("queue.db");
        let db = Connection::open(&path)?;
        sys::private_file(&path)?;
        db.busy_timeout(Duration::from_secs(30))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS jobs(
            id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT, argv TEXT, cwd TEXT, session TEXT,
            mem REAL, exclusive INT, state TEXT, prio INT DEFAULT 0, approved INT DEFAULT 0,
            cancel INT DEFAULT 0, owner INT, owner_start TEXT, root INT, family TEXT DEFAULT '{}',
            submitted REAL, started REAL, ended REAL, asked REAL, code INT, peak REAL DEFAULT 0,
            note TEXT DEFAULT '')",
        )?;
        for column in ["service", "apart", "swelled"] {
            let has = || db.prepare(&format!("SELECT {column} FROM jobs LIMIT 0")).is_ok();
            if !has() {
                // Two sessions may upgrade at once; the second finds it done.
                let added = db.execute(&format!("ALTER TABLE jobs ADD COLUMN {column} INT DEFAULT 0"), []);
                if !has() {
                    added?;
                }
            }
        }
        Ok(Store { db })
    }

    /// Run `f` as one step that no other session can interleave with.
    pub fn locked<T>(&mut self, f: impl FnOnce(&Tx) -> Res<T>) -> Res<T> {
        let tx = self.db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&Tx { db: &tx })?;
        tx.commit()?;
        Ok(out)
    }
}

pub struct Tx<'a> {
    pub db: &'a Connection,
}

impl Tx<'_> {
    /// `rest` is a WHERE/ORDER clause.
    pub fn jobs(&self, rest: &str, args: impl rusqlite::Params) -> Res<Vec<Job>> {
        let mut q = self.db.prepare(&format!("SELECT * FROM jobs {rest}"))?;
        let rows = q.query_map(args, Job::read)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn job(&self, id: i64) -> Res<Option<Job>> {
        Ok(self.db.query_row("SELECT * FROM jobs WHERE id=?", [id], Job::read).optional()?)
    }

    /// `set` is a SET clause whose last parameter, after `args`, is the job id.
    pub fn update(&self, set: &str, args: impl rusqlite::Params) -> Res<()> {
        self.db.execute(&format!("UPDATE jobs SET {set} WHERE id=?"), args)?;
        Ok(())
    }

    pub fn finish(&self, id: i64, state: &str, note: &str) -> Res<()> {
        self.update("state=?, ended=?, note=?", params![state, now(), note, id])
    }

    pub fn queue(&self) -> Res<Vec<Job>> {
        self.jobs("WHERE state='queued' ORDER BY prio DESC, id", [])
    }

    /// When the last job ended, and how much memory it had used.
    pub fn last_ended(&self) -> Res<(f64, f64)> {
        Ok(self.db.query_row("SELECT IFNULL(MAX(ended),0), IFNULL(peak,0) FROM jobs WHERE started IS NOT NULL", [],
                             |r| Ok((r.get(0)?, r.get(1)?)))?)
    }

    /// Free slots whose owners are gone.
    pub fn reap(&self, cfg: &Config, procs: &Procs) -> Res<()> {
        let jobs = self.jobs("WHERE state IN ('queued','running','serving','lingering')", [])?;
        if jobs.iter().all(|j| j.state != "lingering" && j.owner_alive(procs)) {
            return Ok(());
        }
        // `procs` was listed before we got the lock, so a job that joined since then looks dead.
        // Nobody can join now: look again before giving up on anyone.
        let procs = &sys::processes()?;
        for j in jobs {
            if j.state != "lingering" && j.owner_alive(procs) {
                continue;
            }
            if j.state == "queued" {
                let why = format!("its waiting command was stopped, or its session closed; `heavy resume {}` puts it back in line", j.id);
                self.finish(j.id, "lost", &why)?;
                self.log_job(cfg, &j, "was dropped", &why)?;
                continue;
            }
            let live = family(None, &j.known(), procs);
            if j.state != "lingering" {
                if live.is_empty() {
                    self.finish(j.id, "lost", "stopped without reporting a result")?;
                    self.log_job(cfg, &j, "was lost", "stopped without reporting a result")?;
                } else {
                    if !j.note.starts_with("wrapper died") {
                        self.log_job(cfg, &j, "lost its wrapper", "the work itself is still going")?;
                    }
                    // The wrapper died but the real work is still going: keep the slot.
                    self.update("family=?, note='wrapper died; job still running'",
                                params![serde_json::to_string(&live)?, j.id])?;
                }
            } else if footprint(&live) < cfg.linger_mb || now() - j.ended.unwrap_or(0.0) > cfg.linger_max {
                self.update("state=?", params![if j.code == Some(0) { "done" } else { "failed" }, j.id])?;
            }
        }
        Ok(())
    }
}
