use super::unix::Helper;
use super::{Memory, Proc, Procs};
use std::collections::HashMap;
use std::fs::read_to_string;
use std::io;
use std::sync::Mutex;
use std::time::Instant;

pub const NAME: &str = "Linux";

pub const HELPERS: &[Helper] = &[
    ("Ollama", &["ollama"], &["ollama", "llama-server", "ollama_llama_server"]),
    ("Docker", &["docker", "docker-compose", "docker-buildx"], &["dockerd", "containerd-shim-runc-v2"]),
    ("a virtual machine", &["virsh"], &["qemu-system-aarch64", "qemu-system-x86_64"]),
];

fn setting(name: libc::c_int) -> f64 {
    unsafe { libc::sysconf(name) as f64 }
}

/// The kind of computer, with nothing that identifies this one.
pub fn describe() -> String {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let find = |file: &str, key: &str| {
        let text = read_to_string(file).unwrap_or_default();
        text.lines().find_map(|l| Some(l.strip_prefix(key)?.trim_start_matches([' ', '\t', ':', '=']).trim_matches('"').to_string()))
            .unwrap_or_else(|| "unknown".into())
    };
    format!("{}, {} {}, {cores} cores", find("/etc/os-release", "PRETTY_NAME"), find("/proc/cpuinfo", "model name"),
            std::env::consts::ARCH)
}

/// Amounts in /proc files such as meminfo, which are in kB.
fn amounts(text: &str) -> HashMap<&str, f64> {
    text.lines().filter_map(|l| {
        let (key, rest) = l.split_once(':')?;
        Some((key, rest.split_whitespace().next()?.parse::<f64>().ok()? / 1024.0))
    }).collect()
}

/// How much of the last 10 seconds was lost to waiting for memory: 2 when some programs did for a tenth of it,
/// 4 when all did. Kernels without this measure report nothing, and count as normal.
fn pressure() -> i32 {
    let text = read_to_string("/proc/pressure/memory").unwrap_or_default();
    let share = |kind: &str| text.lines().find(|l| l.starts_with(kind))
        .and_then(|l| l.split("avg10=").nth(1)?.split(' ').next()?.parse::<f64>().ok()).unwrap_or(0.0);
    if share("full") >= 10.0 { 4 } else if share("some") >= 10.0 { 2 } else { 1 }
}

pub fn memory() -> io::Result<Memory> {
    let text = read_to_string("/proc/meminfo")?;
    let m = amounts(&text);
    let get = |key: &str| m.get(key).copied().ok_or_else(|| io::Error::other(format!("Linux didn't report {key}")));
    Ok(Memory { total_mb: get("MemTotal")?, available_mb: get("MemAvailable")?, pressure: pressure() })
}

pub fn swap_used_mb() -> io::Result<f64> {
    let text = read_to_string("/proc/meminfo")?;
    let m = amounts(&text);
    Ok(m.get("SwapTotal").unwrap_or(&0.0) - m.get("SwapFree").unwrap_or(&0.0))
}

struct Stat {
    state: char,
    ppid: i32,
    pgid: i32,
    /// Processor time used, and when it started after the computer did, both in clock ticks.
    ticks: u64,
    start: u64,
    pages: f64,
    name: String,
}

fn stat(pid: i32) -> Option<Stat> {
    let text = read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name may itself contain spaces and brackets.
    let (open, close) = (text.find('(')?, text.rfind(')')?);
    let f: Vec<&str> = text[close + 1..].split_whitespace().collect();
    let n = |i: usize| f.get(i)?.parse::<u64>().ok();
    Some(Stat {
        state: f.first()?.chars().next()?,
        ppid: f.get(1)?.parse().ok()?,
        pgid: f.get(2)?.parse().ok()?,
        ticks: n(11)? + n(12)?,
        start: n(19)?,
        pages: n(21)? as f64,
        name: text[open + 1..close].to_string(),
    })
}

/// When a process started, in seconds since 1970.
pub fn start_epoch(pid: i32) -> Option<f64> {
    let text = read_to_string("/proc/stat").ok()?;
    let boot: f64 = text.lines().find_map(|l| l.strip_prefix("btime "))?.trim().parse().ok()?;
    Some(boot + stat(pid)?.start as f64 / setting(libc::_SC_CLK_TCK))
}

/// Memory only this process can give back, in RAM or swapped out; 0 if unreadable.
pub fn footprint_mb(pid: i32) -> f64 {
    let text = read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    let m = amounts(&text);
    m.get("RssAnon").unwrap_or(&0.0) + m.get("VmSwap").unwrap_or(&0.0)
}

/// How it was started, which is what a job calls it by; the kernel's name for it is cut to 15 letters.
fn command(pid: i32, name: String) -> String {
    let line = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let first = String::from_utf8_lossy(line.split(|b| *b == 0).next().unwrap_or_default()).trim_start_matches('-').to_string();
    if first.is_empty() { name } else { first }
}

/// Linux counts processor time but not recent use, so that is worked out from the time before.
struct Sample {
    at: Instant,
    ticks: HashMap<i32, (u64, u64)>,
    cpu: HashMap<i32, f64>,
}

pub fn processes() -> io::Result<Procs> {
    static LAST: Mutex<Option<Sample>> = Mutex::new(None);
    let (hz, page_mb) = (setting(libc::_SC_CLK_TCK), setting(libc::_SC_PAGESIZE) / 1048576.0);
    let up: f64 = read_to_string("/proc/uptime")?.split(' ').next().and_then(|t| t.parse().ok()).unwrap_or(0.0);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let gap = last.as_ref().map_or(0.0, |l| l.at.elapsed().as_secs_f64());
    let (mut all, mut ticks, mut cpu) = (Procs::new(), HashMap::new(), HashMap::new());
    for entry in std::fs::read_dir("/proc")?.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
        let Some(s) = stat(pid).filter(|s| !matches!(s.state, 'Z' | 'X')) else { continue }; // it may have just ended
        let before = last.as_ref().and_then(|l| Some((l.ticks.get(&pid).filter(|t| t.0 == s.start)?.1, l.cpu.get(&pid).copied()?)));
        let used = match before {
            Some((_, recent)) if gap < 0.5 => recent, // too soon to tell
            Some((earlier, _)) => s.ticks.saturating_sub(earlier) as f64 / hz / gap * 100.0,
            None => s.ticks as f64 / hz / (up - s.start as f64 / hz).max(0.1) * 100.0,
        };
        ticks.insert(pid, (s.start, s.ticks));
        cpu.insert(pid, used);
        all.insert(pid, Proc {
            ppid: s.ppid, pgid: s.pgid, start: s.start.to_string(), cpu: used, rss_mb: s.pages * page_mb,
            command: command(pid, s.name),
        });
    }
    if last.is_none() || gap >= 0.5 {
        *last = Some(Sample { at: Instant::now(), ticks, cpu });
    }
    Ok(all)
}

/// Every program running now, with its arguments.
pub fn command_lines() -> io::Result<Vec<(i32, String)>> {
    Ok(std::fs::read_dir("/proc")?.flatten().filter_map(|entry| {
        let pid = entry.file_name().to_str()?.parse().ok()?;
        let line = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let line = String::from_utf8_lossy(&line).replace('\0', " ").trim().to_string();
        (!line.is_empty()).then_some((pid, line))
    }).collect())
}

/// Apple's simulators only run on a Mac.
pub fn simulators() -> io::Result<Vec<(i32, String)>> {
    Ok(vec![])
}
