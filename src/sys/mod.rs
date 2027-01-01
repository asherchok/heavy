//! Everything that differs between operating systems. A new platform supplies the same items.
use std::collections::HashMap;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
compile_error!("heavy supports macOS, Linux and Windows so far; add a module like src/sys/linux.rs");

pub struct Memory {
    pub available_mb: f64,
    pub total_mb: f64,
    /// 1 normal, 2 warning, 4 critical
    pub pressure: i32,
}

pub struct Proc {
    pub ppid: i32,
    pub pgid: i32,
    /// Paired with the pid, tells a live process from a later one that reused its number.
    pub start: String,
    pub cpu: f64,
    pub rss_mb: f64,
    pub command: String,
}

pub type Procs = HashMap<i32, Proc>;

/// Commands that hand their work to a program outside the job: what to call it, the commands, and the
/// programs that do the work.
pub type Helper = (&'static str, &'static [&'static str], &'static [&'static str]);

fn base(command: &str) -> &str {
    command.rsplit('/').next().unwrap_or(command)
}

/// What each kind of helper uses in all, with the programs it started. A job is charged for the growth in
/// those it called on. Resident size, since a model is mostly a file mapped into memory, which the footprint
/// leaves out.
pub fn helpers_mb(procs: &Procs) -> Vec<f64> {
    let mut mb = vec![0.0; HELPERS.len()];
    for p in procs.values() {
        let mut at = Some(p);
        for _ in 0..30 {
            let Some(q) = at else { break };
            if let Some(i) = HELPERS.iter().position(|(_, _, helpers)| helpers.contains(&base(&q.command))) {
                mb[i] += p.rss_mb;
                break;
            }
            at = procs.get(&q.ppid);
        }
    }
    mb
}

/// Which helpers a command calls on, by position in `helpers_mb`.
pub fn helper_of(command: &str) -> Option<usize> {
    HELPERS.iter().position(|(_, clients, _)| clients.contains(&base(command)))
}

/// The helpers a job called on, in words, given which positions of `helpers_mb` it used.
pub fn helper_names(called: &[bool]) -> String {
    HELPERS.iter().zip(called).filter(|(_, c)| **c).map(|((name, _, _), _)| *name).collect::<Vec<_>>().join(" and ")
}
