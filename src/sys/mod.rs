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

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
compile_error!("heavy supports macOS and Linux so far; add a module like src/sys/linux.rs");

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
