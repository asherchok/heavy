//! What macOS and Linux do the same way.
use super::{Procs, HELPERS};
use std::io;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};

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
