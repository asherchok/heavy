//! Limits and timings. Tests change them through the environment, which only works
//! together with HEAVY_HOME so it can't loosen the rules for the real queue.
use crate::sys::{self, Memory};
use crate::Res;
use std::path::PathBuf;

/// Memory kept free for the system and the user's own apps, unless `heavy reserve` says otherwise.
const RESERVE_MB: f64 = 3.0 * 1024.0;
pub const DEFAULT_MB: f64 = 4.0 * 1024.0;
/// Above this many times its estimate, a job is no longer taken at its word.
pub const OVER: f64 = 1.25;
/// Percent of all cores used by other programs before a measurement is called noisy.
pub const NOISY_CPU: f64 = 25.0;

pub struct Config {
    pub home: PathBuf,
    /// Seconds between checks.
    pub poll: f64,
    /// Blocked this long at the front: ask the user.
    pub park_after: f64,
    /// A question about a bigger job covers smaller ones for this long.
    pub ask_quiet: f64,
    /// Before a job overtakes a blocked one, the slot stays free this long, so the blocked job
    /// gets first pick of memory that is still being released.
    pub settle: f64,
    /// Leftover processes may hold the slot this long, if they use at least this much.
    pub linger_max: f64,
    pub linger_mb: f64,
    /// Where Claude Code records its running sessions.
    pub sessions: PathBuf,
    /// Tests use a pretend simctl, and shorten how long unused simulators stay open.
    pub simctl: Option<PathBuf>,
    /// Android's SDK, if its emulator is installed. Tests use a pretend one.
    pub android: Option<PathBuf>,
    pub user_home: PathBuf,
    pub test: bool,
    pub sim_speed: f64,
    /// After a simulator closed for a waiting job, no new one opens for this long, so the job gets the memory.
    pub made_way: f64,
    /// Most jobs at once, if the user set a limit. Otherwise only memory decides. 1 means strictly one at a time.
    pub together: Option<usize>,
    /// A job over its estimate gets the place to itself until it has stopped growing for this long.
    pub calm: f64,
    /// After waiting this long for memory, a job that could fit is no longer overtaken, for this long at a time.
    pub hold: f64,
    fake_memory: Option<PathBuf>,
}

impl Config {
    pub fn load() -> Config {
        let test_home = std::env::var_os("HEAVY_HOME").filter(|h| !h.is_empty());
        let test = test_home.is_some();
        let knob = |name: &str, default: f64| match std::env::var(name) {
            Ok(v) if test => v.parse().unwrap_or(default),
            _ => default,
        };
        let home = test_home.map(PathBuf::from).unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".heavy")
        });
        let sessions = std::env::var_os("HEAVY_SESSIONS").filter(|_| test).map(PathBuf::from).unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".claude/sessions")
        });
        let user_home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let android = if test { std::env::var_os("HEAVY_ANDROID").map(PathBuf::from) } else { crate::android::sdk(&user_home) };
        let chosen = std::fs::read_to_string(home.join("together")).ok().and_then(|t| t.trim().parse().ok());
        Config {
            together: Some(chosen.unwrap_or(knob("HEAVY_TOGETHER", 0.0) as usize)).filter(|n| *n > 0),
            calm: knob("HEAVY_CALM", 15.0),
            home,
            sessions,
            simctl: std::env::var_os("HEAVY_SIMCTL").filter(|_| test).map(PathBuf::from),
            android,
            user_home,
            test,
            sim_speed: knob("HEAVY_SIM_SPEED", 1.0),
            made_way: knob("HEAVY_MADE_WAY", 60.0),
            poll: knob("HEAVY_POLL", 2.0),
            park_after: knob("HEAVY_PARK", 120.0),
            ask_quiet: knob("HEAVY_ASK_QUIET", 1800.0),
            hold: knob("HEAVY_HOLD", 600.0),
            settle: knob("HEAVY_SETTLE", 10.0),
            linger_max: knob("HEAVY_LINGER", 600.0),
            linger_mb: knob("HEAVY_LINGER_MB", 500.0),
            fake_memory: std::env::var_os("HEAVY_FAKE_AVAIL").filter(|_| test).map(PathBuf::from),
        }
    }

    /// Off means fully off: jobs start at once and no command is stopped.
    pub fn is_off(&self) -> bool {
        self.off_flag().exists()
    }

    pub fn off_flag(&self) -> PathBuf {
        self.home.join("off")
    }

    /// Memory jobs must leave free. Read each time, so a change also reaches jobs that are already waiting.
    pub fn reserve_mb(&self) -> f64 {
        std::fs::read_to_string(self.home.join("reserve")).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(RESERVE_MB)
    }

    pub fn memory(&self) -> Res<Memory> {
        let mut m = sys::memory()?;
        if let Some(path) = &self.fake_memory {
            let text = std::fs::read_to_string(path)?;
            let (avail, level) = text.trim().split_once(' ').ok_or("bad HEAVY_FAKE_AVAIL file")?;
            m.total_mb = 36.0 * 1024.0; // so tests don't depend on the computer they run on
            m.available_mb = avail.parse::<f64>()? * 1024.0;
            m.pressure = level.parse()?;
        }
        Ok(m)
    }
}
