//! What the `heavy` command reports, and how to run it.
use serde::{de::DeserializeOwned, Deserialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Snapshot {
    pub available_mb: f64,
    pub total_mb: f64,
    pub swap_mb: f64,
    /// 1 normal, 2 tight, 4 critical.
    pub pressure: i32,
    pub enabled: bool,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub reserve_mb: Option<f64>,
    pub groups: Vec<Group>,
    pub active: Vec<Job>,
    pub recent: Vec<Job>,
    /// Open Android emulators. Missing while an older command is installed.
    #[serde(default)]
    pub simulators: Vec<Simulator>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Simulator {
    pub udid: String,
    pub name: String,
    pub os: String,
    pub mb: f64,
    pub state: String,
    pub opened_by_heavy: bool,
    /// Who has it, as a ready-made sentence.
    pub text: String,
}

impl Simulator {
    /// Heavy could still close it or lend it out, so the user can claim it.
    pub fn can_keep(&self) -> bool { self.opened_by_heavy && self.state != "closing" }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind { Session, AiApp, Other }

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Group {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    pub session: Option<Session>,
    pub mb: f64,
    pub job_mb: f64,
    pub loose_mb: f64,
    pub skipped_heavy: bool,
    pub count: usize,
    pub processes: Vec<Process>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Session { pub id: String, pub name: String, pub agent: String, pub cwd: String, pub status: String }

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Process { pub pid: i32, pub name: String, pub mb: f64, pub job: Option<i64> }

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Job {
    pub id: i64,
    pub name: String,
    pub cwd: String,
    pub session: String,
    pub state: String,
    pub note: String,
    pub mem_mb: f64,
    pub peak_mb: f64,
    pub submitted: f64,
    pub started: Option<f64>,
    pub ended: Option<f64>,
    pub code: Option<i32>,
    pub asked: bool,
    pub approved: bool,
    pub exclusive: bool,
}

impl Job {
    pub fn is_waiting(&self) -> bool { matches!(self.state.as_str(), "queued" | "parked") }
    pub fn folder(&self) -> &str { last_part(&self.cwd) }
}

/// A coding agent on this computer, as `heavy agents --json` reports it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Agent {
    pub key: String,
    pub name: String,
    pub note: String,
    pub problem: String,
    pub on: bool,
    pub declined: bool,
    pub tried: bool,
}

impl Agent {
    /// Heavy could be used here, and the user hasn't said yes or no.
    pub fn is_undecided(&self) -> bool { !self.on && !self.declined && self.problem.is_empty() }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct History { pub bucket_seconds: f64, pub samples: Vec<Sample>, pub peaks: Vec<Peak> }

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Sample {
    pub time: f64,
    pub available_mb: f64,
    pub swap_mb: f64,
    pub jobs_mb: f64,
    pub ai_mb: f64,
    pub other_mb: f64,
    pub pressure: i32,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Peak { pub name: String, pub kind: Kind, pub mb: f64, pub time: f64 }

pub fn last_part(path: &str) -> &str { path.trim_end_matches('/').rsplit('/').next().unwrap_or(path) }

#[derive(Clone, Debug, PartialEq)]
pub enum Problem { NotInstalled, Failed(String) }

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Problem::NotInstalled => write!(f, "The heavy command isn't installed. Get it from github.com/asherchok/heavy."),
            Problem::Failed(why) => write!(f, "{why}"),
        }
    }
}

pub type Res<T> = Result<T, Problem>;

pub fn installed() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/bin/heavy")
}

/// The copy that came with the app, which can install itself: beside the app, or in ../lib/heavy-app of a package.
pub fn bundled() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let folder = exe.parent()?;
    [folder.join("heavy"), folder.join("../lib/heavy-app/heavy")].into_iter()
        .find(|p| p.is_file() && p.canonicalize().ok() != installed().canonicalize().ok())
}

/// Runs the command and waits. Call it off the main thread, as `Monitor` does.
pub fn run(program: &Path, arguments: &[String]) -> Res<String> {
    if !program.is_file() { return Err(Problem::NotInstalled) }
    let out = Command::new(program).args(arguments).stdin(Stdio::null()).output()
        .map_err(|e| Problem::Failed(e.to_string()))?;
    if out.status.success() { return Ok(String::from_utf8_lossy(&out.stdout).into_owned()) }
    Err(Problem::Failed(String::from_utf8_lossy(&out.stderr).replace("[Heavy] ", "").trim().to_string()))
}

pub fn parse<T: DeserializeOwned>(text: &str) -> Res<T> {
    serde_json::from_str(text).map_err(|e| Problem::Failed(format!("Heavy sent something this app can't read: {e}")))
}
