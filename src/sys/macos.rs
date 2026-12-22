use super::{Memory, Proc, Procs};
use std::ffi::CString;
use std::io;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

fn sysctl(name: &str) -> io::Result<u64> {
    let cname = CString::new(name).unwrap();
    let mut value = 0u64; // little-endian, so 4-byte values land correctly too
    let mut size = std::mem::size_of::<u64>();
    let rc = unsafe {
        libc::sysctlbyname(cname.as_ptr(), &mut value as *mut u64 as *mut _, &mut size, std::ptr::null_mut(), 0)
    };
    if rc == 0 { Ok(value) } else { Err(io::Error::last_os_error()) }
}

fn sysctl_text(name: &str) -> String {
    let cname = CString::new(name).unwrap();
    let mut buf = [0u8; 256];
    let mut size = buf.len();
    let rc = unsafe { libc::sysctlbyname(cname.as_ptr(), buf.as_mut_ptr() as *mut _, &mut size, std::ptr::null_mut(), 0) };
    if rc != 0 {
        return "unknown".into();
    }
    String::from_utf8_lossy(&buf[..size.min(buf.len())]).trim_end_matches('\0').to_string()
}

/// The kind of computer, with nothing that identifies this one.
pub fn describe() -> String {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    format!("macOS {}, {}, {}, {cores} cores", sysctl_text("kern.osproductversion"), sysctl_text("hw.model"),
            sysctl_text("machdep.cpu.brand_string"))
}

/// Room for a new job. macOS's own "free percentage" (kern.memorystatus_level) counts what apps are
/// using as free, because it could be compressed or swapped: on a 36 GB Mac it said 30 GB when pressure
/// warnings began after 16. This counts free memory and file cache, which cost nothing to take, plus a
/// little for compressing idle apps, less what is compressed already.
fn available(total_mb: f64) -> io::Result<f64> {
    extern "C" {
        fn mach_host_self() -> libc::mach_port_t;
    }
    static HOST: std::sync::OnceLock<libc::mach_port_t> = std::sync::OnceLock::new();
    let host = *HOST.get_or_init(|| unsafe { mach_host_self() });
    let mut v: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    let mut count = (std::mem::size_of_val(&v) / std::mem::size_of::<libc::integer_t>()) as libc::mach_msg_type_number_t;
    let rc = unsafe { libc::host_statistics64(host, libc::HOST_VM_INFO64, &mut v as *mut _ as *mut _, &mut count) };
    if rc != 0 {
        return Err(io::Error::other(format!("macOS wouldn't report memory use ({rc})")));
    }
    let mb = |pages: u32| pages as f64 * sysctl("hw.pagesize").unwrap_or(16384) as f64 / 1048576.0;
    // `free_count` includes speculative pages, which are file cache too.
    let easy = mb(v.free_count) - mb(v.speculative_count) + mb(v.external_page_count);
    Ok((easy + total_mb / 8.0 - mb(v.compressor_page_count)).clamp(0.0, total_mb))
}

/// Commands that hand their work to a program outside the job, and that program's name.
const HELPERS: [(&[&str], &[&str]); 3] = [
    (&["ollama"], &["llama-server"]),
    (&["docker", "docker-compose", "docker-buildx"], &["com.apple.Virtualization.VirtualMachine"]),
    (&["utmctl"], &["QEMULauncher", "qemu-system-aarch64", "qemu-system-x86_64"]),
];

fn base(command: &str) -> &str {
    command.rsplit('/').next().unwrap_or(command)
}

/// What each kind of helper uses in all. A job is charged for the growth in those it called on.
/// Resident size, since a model is mostly a file mapped into memory, which the footprint leaves out.
pub fn helpers_mb(procs: &Procs) -> Vec<f64> {
    HELPERS.iter().map(|(_, helpers)| procs.values().filter(|p| helpers.contains(&base(&p.command))).map(|p| p.rss_mb).sum()).collect()
}

/// Which helpers a command calls on, by position in `helpers_mb`.
pub fn helper_of(command: &str) -> Option<usize> {
    HELPERS.iter().position(|(clients, _)| clients.contains(&base(command)))
}

/// The helpers a job called on, in words, given which positions of `helpers_mb` it used.
pub fn helper_names(called: &[bool]) -> String {
    let names = HELPERS.iter().zip(called).filter(|(_, c)| **c).map(|((clients, _), _)| match clients[0] {
        "ollama" => "Ollama",
        "docker" => "Docker",
        _ => "a UTM virtual machine",
    });
    names.collect::<Vec<_>>().join(" and ")
}

pub fn memory() -> io::Result<Memory> {
    let total_mb = sysctl("hw.memsize")? as f64 / 1048576.0;
    Ok(Memory {
        total_mb,
        available_mb: available(total_mb)?,
        pressure: sysctl("kern.memorystatus_vm_pressure_level")? as i32,
    })
}

pub fn swap_used_mb() -> io::Result<f64> {
    let mut usage: libc::xsw_usage = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of::<libc::xsw_usage>();
    let rc = unsafe {
        libc::sysctlbyname(c"vm.swapusage".as_ptr(), &mut usage as *mut _ as *mut _, &mut size, std::ptr::null_mut(), 0)
    };
    if rc == 0 { Ok(usage.xsu_used as f64 / 1048576.0) } else { Err(io::Error::last_os_error()) }
}

/// When a process of this user started, in seconds since 1970.
pub fn start_epoch(pid: i32) -> Option<f64> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, &mut info as *mut _ as *mut _, size) };
    (got == size).then_some(info.pbi_start_tvsec as f64)
}

extern "C" {
    fn proc_pid_rusage(pid: libc::c_int, flavor: libc::c_int, buffer: *mut u64) -> libc::c_int;
}

/// Same figure as Activity Monitor's Memory column; 0 if unreadable.
pub fn footprint_mb(pid: i32) -> f64 {
    let mut buf = [0u64; 64];
    if unsafe { proc_pid_rusage(pid, 2, buf.as_mut_ptr()) } != 0 {
        return 0.0;
    }
    buf[2 + 7] as f64 / 1048576.0 // 16-byte uuid, then ri_phys_footprint is field 7
}

/// Uses `ps` because, unlike the library calls, it may read other users' processes.
pub fn processes() -> io::Result<Procs> {
    let out = Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid=,pgid=,lstart=,%cpu=,stat=,rss=,comm="])
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(io::Error::new(io::ErrorKind::Other, "ps failed"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).lines().filter_map(parse).collect())
}

fn parse(line: &str) -> Option<(i32, Proc)> {
    let mut rest = line;
    let mut f = Vec::with_capacity(11);
    for _ in 0..11 {
        rest = rest.trim_start();
        let end = rest.find(char::is_whitespace)?;
        f.push(&rest[..end]);
        rest = &rest[end..];
    }
    if f[9].starts_with('Z') {
        return None;
    }
    Some((f[0].parse().ok()?, Proc {
        ppid: f[1].parse().ok()?,
        pgid: f[2].parse().ok()?,
        start: f[3..8].join(" "),
        cpu: f[8].parse().ok()?,
        rss_mb: f[10].parse::<f64>().ok()? / 1024.0,
        command: rest.trim().to_string(),
    }))
}

/// Running simulators: the pid at the top of each one's process tree, and its UDID.
pub fn simulators() -> io::Result<Vec<(i32, String)>> {
    let out = Command::new("/bin/ps").args(["-axo", "pid=,args="]).stdin(Stdio::null()).output()?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let (pid, args) = line.trim().split_once(' ')?;
            let path = args.trim().strip_prefix("launchd_sim ")?;
            let udid = path.split("/Devices/").nth(1)?.split('/').next()?;
            Some((pid.parse().ok()?, udid.to_string()))
        })
        .collect())
}

pub fn app_name(command: &str) -> String {
    let path = command.split(".app/").next().unwrap_or(command);
    path.rsplit('/').next().unwrap_or(path).to_string()
}

pub fn stop(pid: i32, force: bool) {
    unsafe { libc::kill(pid, if force { libc::SIGKILL } else { libc::SIGTERM }) };
}

pub fn parent_pid() -> i32 {
    std::os::unix::process::parent_id() as i32
}

/// Make the child lead its own process group, so the whole job can be found and stopped.
pub fn isolate(cmd: &mut Command) {
    unsafe {
        cmd.pre_exec(|| if libc::setsid() == -1 { Err(io::Error::last_os_error()) } else { Ok(()) });
    }
}

/// Become the given command. Only returns if that fails.
pub fn replace_self(cmd: &mut Command) -> io::Error {
    cmd.exec()
}

pub fn exit_code(status: ExitStatus) -> i32 {
    status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

/// From now on, requests to quit set a flag instead of ending the program.
pub fn catch_stop_requests() {
    let handler = on_signal as extern "C" fn(libc::c_int);
    for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        unsafe { libc::signal(sig, handler as libc::sighandler_t) };
    }
}

pub fn stop_requested() -> bool {
    STOP.load(Ordering::SeqCst)
}

pub fn private_dir(path: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path)
}

pub fn private_file(path: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}
