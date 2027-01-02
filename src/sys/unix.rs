//! What macOS and Linux do the same way.
use std::io;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};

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

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// A command ready to start, from its name and arguments.
pub fn program(argv: &[String], _folder: &str) -> Command {
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    cmd
}

/// Start a job that leads its own process group, so all of it can be found and stopped.
pub fn start_job(cmd: &mut Command) -> io::Result<Child> {
    unsafe {
        cmd.pre_exec(|| if libc::setsid() == -1 { Err(io::Error::last_os_error()) } else { Ok(()) });
    }
    cmd.spawn()
}

/// The same for something that must outlive this command and the agent's.
pub fn start_apart(cmd: &mut Command) -> io::Result<Child> {
    start_job(cmd)
}

/// Called first of all. Nothing to do here.
pub fn prepare() {}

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
