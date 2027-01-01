use super::{Helper, Memory, Proc, Procs};
use std::collections::HashMap;
use std::ffi::{c_void, OsString};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation};
use windows_sys::Win32::Foundation::{CloseHandle, SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, UNICODE_STRING};
use windows_sys::Win32::System::Console::{
    GenerateConsoleCtrlEvent, GetStdHandle, SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
    STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicProcessIdList, OpenJobObjectW, QueryInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Memory::{CreateMemoryResourceNotification, LowMemoryResourceNotification, QueryMemoryResourceNotification};
use windows_sys::Win32::System::ProcessStatus::{K32EnumPageFilesW, K32GetPerformanceInfo, ENUM_PAGE_FILE_INFORMATION, PERFORMANCE_INFORMATION};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW,
    CREATE_SUSPENDED, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};
use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;

pub const NAME: &str = "Windows";

const MB: f64 = 1048576.0;
/// Windows counts time in steps of 100 nanoseconds, from the year 1601.
const TICKS: f64 = 1e7;
const YEAR_1970: f64 = 11_644_473_600.0;
const JOB_QUERY: u32 = 4;
const JOB_TERMINATE: u32 = 8;

pub const HELPERS: &[Helper] = &[
    ("Ollama", &["ollama"], &["ollama", "ollama app", "llama-server", "ollama_llama_server"]),
    // Docker Desktop works inside WSL, so the two can't be told apart.
    ("Docker or WSL", &["docker", "docker-compose", "docker-buildx", "wsl"], &["vmmem", "vmmemWSL", "com.docker.backend"]),
];

#[link(name = "ntdll")]
extern "system" {
    fn NtResumeProcess(process: HANDLE) -> i32;
}

/// Closes itself.
struct Handle(HANDLE);

impl Handle {
    fn new(h: HANDLE) -> Option<Handle> {
        (!h.is_null()).then_some(Handle(h))
    }

    fn process(pid: i32, rights: u32) -> Option<Handle> {
        Handle::new(unsafe { OpenProcess(rights, 0, pid as u32) })
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn registry(key: &str, value: &str) -> String {
    let mut buf = [0u16; 256];
    let mut size = std::mem::size_of_val(&buf) as u32;
    let failed = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, wide(key).as_ptr(), wide(value).as_ptr(), RRF_RT_REG_SZ, null_mut(), buf.as_mut_ptr().cast(), &mut size)
    };
    if failed != 0 {
        return "unknown".into();
    }
    String::from_utf16_lossy(&buf[..(size as usize / 2).min(buf.len())]).trim_end_matches('\0').trim().to_string()
}

/// The kind of computer, with nothing that identifies this one.
pub fn describe() -> String {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let version = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build = registry(version, "CurrentBuildNumber");
    let mut name = registry(version, "ProductName");
    if build.parse::<u32>().is_ok_and(|b| b >= 22000) {
        name = name.replace("Windows 10", "Windows 11"); // 11 still calls itself 10 there
    }
    format!("{name} (build {build}), {} {}, {cores} cores", registry(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString"),
            std::env::consts::ARCH)
}

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default())
}

/// Windows promises programs memory before they use it, and refuses once RAM and page file are all promised, even with RAM
/// still free. So what is available is the smaller of the two.
pub fn memory() -> io::Result<Memory> {
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    check(unsafe { GlobalMemoryStatusEx(&mut m) })?;
    let mut low = 0;
    if let Some(notice) = Handle::new(unsafe { CreateMemoryResourceNotification(LowMemoryResourceNotification) }) {
        unsafe { QueryMemoryResourceNotification(notice.0, &mut low) };
    }
    let promised = 1.0 - m.ullAvailPageFile as f64 / (m.ullTotalPageFile as f64).max(1.0);
    let pressure = if low != 0 { 4 } else if m.dwMemoryLoad >= 95 || promised >= 0.97 { 2 } else { 1 };
    Ok(Memory { total_mb: m.ullTotalPhys as f64 / MB, available_mb: m.ullAvailPhys.min(m.ullAvailPageFile) as f64 / MB, pressure })
}

unsafe extern "system" fn add_page_file(sum: *mut c_void, file: *mut ENUM_PAGE_FILE_INFORMATION, _: *const u16) -> i32 {
    *sum.cast::<usize>() += (*file).TotalInUse;
    1
}

pub fn swap_used_mb() -> io::Result<f64> {
    let (mut pages, mut info) = (0usize, PERFORMANCE_INFORMATION::default());
    unsafe {
        check(K32GetPerformanceInfo(&mut info, std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32))?;
        K32EnumPageFilesW(Some(add_page_file), (&raw mut pages).cast()); // fails when there is no page file
    }
    Ok(pages as f64 * info.PageSize as f64 / MB)
}

struct Raw {
    pid: i32,
    ppid: i32,
    created: i64,
    /// Processor time used.
    busy: i64,
    rss: usize,
    private: usize,
    name: String,
}

/// Every process, in one call that needs no rights to any of them.
fn raw_processes() -> io::Result<Vec<Raw>> {
    let mut buf: Vec<u64> = vec![0; 1 << 17];
    loop {
        let mut needed = 0;
        let size = (buf.len() * 8) as u32;
        let status = unsafe { NtQuerySystemInformation(SystemProcessInformation, buf.as_mut_ptr().cast(), size, &mut needed) };
        if status >= 0 {
            break;
        }
        if needed <= size || buf.len() > 1 << 25 {
            return Err(io::Error::other(format!("Windows didn't list its processes ({status:#x})")));
        }
        buf = vec![0; needed as usize / 8 + (1 << 13)]; // some more, as new ones may start meanwhile
    }
    let (mut all, mut at) = (vec![], 0usize);
    loop {
        let p = unsafe { &*buf.as_ptr().cast::<u8>().add(at).cast::<SYSTEM_PROCESS_INFORMATION>() };
        // Reserved1 holds, among others, when it started and its processor time in programs and in Windows itself.
        let time = |i: usize| i64::from_ne_bytes(p.Reserved1[i..i + 8].try_into().unwrap_or_default());
        let pid = p.UniqueProcessId as usize as i32;
        if pid != 0 { // 0 stands for the processor being idle
            all.push(Raw {
                pid, ppid: p.Reserved2 as usize as i32, created: time(24), busy: time(32) + time(40),
                rss: p.WorkingSetSize, private: p.PrivatePageCount, name: text(&p.ImageName),
            });
        }
        if p.NextEntryOffset == 0 {
            return Ok(all);
        }
        at += p.NextEntryOffset as usize;
    }
}

fn text(s: &UNICODE_STRING) -> String {
    if s.Buffer.is_null() {
        return String::new();
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(s.Buffer, s.Length as usize / 2) })
}

/// A program's path as the rest of Heavy expects it: with `/`, and without `.exe`.
fn tidy(path: &str) -> String {
    let path = path.replace('\\', "/");
    let end = path.len().saturating_sub(4);
    let path = if path.get(end..).is_some_and(|e| e.eq_ignore_ascii_case(".exe")) { path[..end].to_string() } else { path };
    // Claude's app and Claude Code can both be called claude.exe.
    if path.ends_with("/claude") && (path.contains("/AnthropicClaude/") || path.contains("/WindowsApps/Claude_")) {
        return path[..path.len() - 6].to_string() + "Claude";
    }
    path
}

fn full_path(pid: i32) -> Option<String> {
    let p = Handle::process(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let mut buf = vec![0u16; 4096];
    let mut len = buf.len() as u32;
    check(unsafe { QueryFullProcessImageNameW(p.0, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) }).ok()?;
    Some(OsString::from_wide(&buf[..len as usize]).to_string_lossy().into_owned())
}

struct Seen {
    created: i64,
    busy: i64,
    cpu: f64,
    private: usize,
    command: String,
}

/// What was true at the last look. Names don't change, recent processor use is worked out from the time before, and the
/// footprint comes with the list.
struct Last {
    at: Instant,
    seen: HashMap<i32, Seen>,
}

static LAST: Mutex<Option<Last>> = Mutex::new(None);

pub fn processes() -> io::Result<Procs> {
    let list = raw_processes()?;
    let born: HashMap<i32, i64> = list.iter().map(|p| (p.pid, p.created)).collect();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let gap = last.as_ref().map_or(0.0, |l| l.at.elapsed().as_secs_f64());
    let soon = last.is_some() && gap < 0.5; // too soon to tell how busy something is
    let mut leaders = HashMap::new();
    // The first process of a job may have ended while others of it still run, so look up our own jobs as well.
    let ours = JOBS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for root in list.iter().map(|p| p.pid).chain(ours) {
        for member in job_members(root) {
            leaders.insert(member, root);
        }
    }
    let (mut all, mut seen) = (Procs::new(), HashMap::new());
    for p in list {
        let before = last.as_mut().and_then(|l| l.seen.remove(&p.pid)).filter(|s| s.created == p.created);
        let cpu = match &before {
            Some(s) if soon => s.cpu,
            Some(s) => (p.busy - s.busy).max(0) as f64 / TICKS / gap * 100.0,
            None => p.busy as f64 / TICKS / (now - (p.created as f64 / TICKS - YEAR_1970)).max(0.1) * 100.0,
        };
        let busy = before.as_ref().filter(|_| soon).map_or(p.busy, |s| s.busy);
        let command = before.map(|s| s.command).unwrap_or_else(|| tidy(&full_path(p.pid).unwrap_or(p.name)));
        // Windows never forgets a parent's number, even when that ended and another program now has it.
        let ppid = if born.get(&p.ppid).is_some_and(|b| *b <= p.created) { p.ppid } else { 1 };
        all.insert(p.pid, Proc {
            ppid, pgid: leaders.get(&p.pid).copied().unwrap_or(0), start: p.created.to_string(), cpu, rss_mb: p.rss as f64 / MB,
            command: command.clone(),
        });
        seen.insert(p.pid, Seen { created: p.created, busy, cpu, private: p.private, command });
    }
    let at = last.as_ref().filter(|_| soon).map_or_else(Instant::now, |l| l.at);
    *last = Some(Last { at, seen });
    Ok(all)
}

/// Memory promised to this process alone, as `processes` last saw it; 0 if it wasn't there.
pub fn footprint_mb(pid: i32) -> f64 {
    let last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    last.as_ref().and_then(|l| l.seen.get(&pid)).map_or(0.0, |s| s.private as f64 / MB)
}

/// When a process started, in seconds since 1970.
pub fn start_epoch(pid: i32) -> Option<f64> {
    let last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    Some(last.as_ref()?.seen.get(&pid)?.created as f64 / TICKS - YEAR_1970)
}

/// Every program running now, with its arguments.
pub fn command_lines() -> io::Result<Vec<(i32, String)>> {
    Ok(raw_processes()?.into_iter().filter_map(|p| {
        let h = Handle::process(p.pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let mut buf = vec![0u64; 1 << 13]; // a command line has at most 32767 letters
        let mut len = 0;
        let size = (buf.len() * 8) as u32;
        let status = unsafe { NtQueryInformationProcess(h.0, ProcessCommandLineInformation, buf.as_mut_ptr().cast(), size, &mut len) };
        if status < 0 {
            return None;
        }
        let line = text(unsafe { &*buf.as_ptr().cast::<UNICODE_STRING>() });
        // The program's own name may be in quotes, short or missing its folder, so use its real path.
        let rest = match line.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').map_or("", |(_, rest)| rest),
            None => line.split_once(' ').map_or("", |(_, rest)| rest),
        };
        Some((p.pid, format!("{} {}", tidy(&full_path(p.pid)?), rest.trim()).trim().to_string()))
    }).collect())
}

/// Apple's simulators only run on a Mac.
pub fn simulators() -> io::Result<Vec<(i32, String)>> {
    Ok(vec![])
}

pub fn app_name(command: &str) -> String {
    command.rsplit('/').next().unwrap_or(command).to_string()
}

pub fn parent_pid() -> i32 {
    let me = std::process::id() as i32;
    raw_processes().ok().and_then(|l| l.iter().find(|p| p.pid == me).map(|p| p.ppid)).unwrap_or(1)
}

/// Windows has no process groups to look up, so each job gets a job object named after its first process. Everything the job
/// starts belongs to it, even when what started it has ended.
fn job_name(root: i32) -> Vec<u16> {
    wide(&format!(r"Local\heavy-job-{root}"))
}

fn open_job(root: i32, rights: u32) -> Option<Handle> {
    Handle::new(unsafe { OpenJobObjectW(rights, 0, job_name(root).as_ptr()) })
}

/// The jobs this Heavy started.
static JOBS: Mutex<Vec<i32>> = Mutex::new(vec![]);

fn job_members(root: i32) -> Vec<i32> {
    let Some(job) = open_job(root, JOB_QUERY) else { return vec![] };
    let mut buf = vec![0usize; 4096];
    let size = std::mem::size_of_val(buf.as_slice()) as u32;
    if unsafe { QueryInformationJobObject(job.0, JobObjectBasicProcessIdList, buf.as_mut_ptr().cast(), size, null_mut()) } == 0 {
        return vec![root];
    }
    // Two 32-bit numbers, all and listed, and then the list.
    let listed = unsafe { *buf.as_ptr().cast::<u32>().add(1) } as usize;
    let skip = 8 / std::mem::size_of::<usize>();
    buf[skip..].iter().take(listed).map(|p| *p as i32).collect()
}

/// Start it frozen, put it in its job object, then let it go, so nothing it starts can slip out.
fn start(cmd: &mut Command, flags: u32) -> io::Result<Child> {
    let child = cmd.creation_flags(flags | CREATE_SUSPENDED | CREATE_NEW_PROCESS_GROUP).spawn()?;
    let process = child.as_raw_handle() as HANDLE;
    unsafe {
        let job = CreateJobObjectW(null(), job_name(child.id() as i32).as_ptr());
        if !job.is_null() {
            AssignProcessToJobObject(job, process);
            JOBS.lock().unwrap_or_else(|e| e.into_inner()).push(child.id() as i32);
        } // stays open as long as Heavy runs: the name goes when the last one holding it does
        NtResumeProcess(process);
    }
    Ok(child)
}

/// Start a job in a way that all of it can be found and stopped.
pub fn start_job(cmd: &mut Command) -> io::Result<Child> {
    start(cmd, 0)
}

/// The same for something that must outlive this command and the agent's. It gets a console nobody sees, or anything it
/// starts would open a window.
pub fn start_apart(cmd: &mut Command) -> io::Result<Child> {
    // Leaving the agent's own job object isn't always allowed.
    start(cmd, CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB).or_else(|_| start(cmd, CREATE_NO_WINDOW))
}

/// Called first of all: what Heavy starts gets its output only when given it, or whoever waits for the end of Heavy's
/// output would also wait for programs that stay behind.
pub fn prepare() {
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        unsafe { SetHandleInformation(GetStdHandle(which), HANDLE_FLAG_INHERIT, 0) };
    }
}

/// Politely, only a whole job can be asked, with Ctrl+Break. Programs without a console can't hear it.
pub fn stop(pid: i32, force: bool) {
    let job = open_job(pid, JOB_TERMINATE);
    unsafe {
        match (force, job) {
            (false, Some(_)) => {
                GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, pid as u32);
            }
            (false, None) => {}
            (true, Some(job)) => {
                TerminateJobObject(job.0, 1);
            }
            (true, None) => {
                if let Some(p) = Handle::process(pid, PROCESS_TERMINATE) {
                    TerminateProcess(p.0, 1);
                }
            }
        }
    }
}

/// Windows can't turn one program into another, so this runs it, waits, and passes on how it ended. Only returns if it
/// can't be started.
pub fn replace_self(cmd: &mut Command) -> io::Error {
    catch_stop_requests(); // Ctrl+C is for the other program, which gets it too
    match cmd.spawn().and_then(|mut c| c.wait()) {
        Ok(status) => std::process::exit(exit_code(status)),
        Err(e) => e,
    }
}

pub fn exit_code(status: ExitStatus) -> i32 {
    status.code().unwrap_or(1)
}

static STOP: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn on_event(event: u32) -> i32 {
    STOP.store(true, Ordering::SeqCst);
    if event >= CTRL_CLOSE_EVENT {
        std::thread::sleep(Duration::from_secs(20)); // Windows ends the program when this returns
    }
    1
}

/// From now on, requests to quit set a flag instead of ending the program.
pub fn catch_stop_requests() {
    unsafe { SetConsoleCtrlHandler(Some(on_event), 1) };
}

pub fn stop_requested() -> bool {
    STOP.load(Ordering::SeqCst)
}

/// A user's own folder is private already.
pub fn private_dir(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)
}

pub fn private_file(_: &Path) -> io::Result<()> {
    Ok(())
}

/// The bash that comes with Git. The one in Windows' own folder runs things inside WSL instead.
fn git_bash() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let named = var("CLAUDE_CODE_GIT_BASH_PATH");
    let beside_git = search("git").and_then(|g| Some(g.parent()?.parent()?.join("bin/bash.exe")));
    let usual = [var("ProgramFiles"), var("LOCALAPPDATA").map(|d| d.join("Programs"))].map(|d| d.map(|d| d.join("Git/bin/bash.exe")));
    named.into_iter().chain(beside_git).chain(usual.into_iter().flatten()).find(|p| p.is_file())
}

/// The file a name stands for. Some of Windows' own are links that only starting them can follow.
fn with_ending(path: &Path) -> Option<PathBuf> {
    let there = |p: &Path| p.symlink_metadata().is_ok_and(|m| !m.is_dir());
    let endings = [".com", ".exe", ".bat", ".cmd", ".ps1"];
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    if endings.iter().any(|e| name.ends_with(e)) && there(path) {
        return Some(path.to_path_buf());
    }
    let added = endings.iter().map(|e| { let mut p = path.as_os_str().to_owned(); p.push(e); PathBuf::from(p) }).find(|p| there(p));
    added.or_else(|| Some(path.to_path_buf()).filter(|p| there(p)))
}

fn search(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).filter(|d| !d.as_os_str().is_empty()).find_map(|d| with_ending(&d.join(name)))
}

/// A command ready to start, from its name and arguments. Windows itself only starts .exe files: scripts need the program
/// that runs them.
pub fn program(argv: &[String], folder: &str) -> Command {
    let name = argv[0].as_str();
    let own_bash = || git_bash().filter(|_| name.eq_ignore_ascii_case("bash") || name.eq_ignore_ascii_case("bash.exe"));
    let found = if name.contains(['/', '\\', ':']) { with_ending(&Path::new(folder).join(name)) } else { own_bash().or_else(|| search(name)) };
    let Some(path) = found else {
        let mut cmd = Command::new(name); // fails, and says why
        cmd.args(&argv[1..]);
        return cmd;
    };
    let ending = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let is_script = || {
        let mut start = [0u8; 2];
        std::fs::File::open(&path).and_then(|mut f| io::Read::read_exact(&mut f, &mut start)).is_ok() && &start == b"#!"
    };
    let mut cmd = if ending == "ps1" {
        let mut shell = Command::new("powershell.exe");
        shell.args(["-NoProfile", "-File"]).arg(&path);
        shell
    } else if let Some(bash) = Some(()).filter(|_| !["exe", "com", "bat", "cmd"].contains(&ending.as_str()) && is_script()).and_then(|_| git_bash()) {
        let mut shell = Command::new(bash);
        shell.arg(&path);
        shell
    } else {
        Command::new(&path)
    };
    cmd.args(&argv[1..]);
    cmd
}
