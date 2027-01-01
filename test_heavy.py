"""Uses tiny dummy jobs, a throwaway queue and simulated memory readings.

Run everything:  ./run_tests.sh      One group:  python3 test_heavy.py Races
"""
import ctypes
import hashlib
import json
import os
import platform
import re
import shutil
import sqlite3
import signal
import subprocess
import sys
import tempfile
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
WINDOWS = os.name == "nt"
EXE = ".exe" if WINDOWS else ""
# Windows needs real programs where a script does elsewhere. Setting the variable tries those on a Mac or Linux.
COMPILED = WINDOWS or "HEAVY_TEST_COMPILED" in os.environ


def slashes(path):
    """Windows takes either kind, and only this one means the same inside bash."""
    return path.replace("\\", "/") if WINDOWS else path


HEAVY = slashes(os.path.join(HERE, "target", "release", "heavy" + EXE))
HOOK = [HEAVY, "hook"]
PYTHON = slashes(sys.executable) if WINDOWS else "/usr/bin/python3"
OWN_GROUP = {"creationflags": 0x200} if WINDOWS else {"start_new_session": True}  # CREATE_NEW_PROCESS_GROUP
SHELL, TOOLS = ["/bin/sh", "-c"], ""
LAST_PID = "echo $!"
if WINDOWS:
    _git = [os.path.join(os.environ.get(v, ""), "Git") for v in ("ProgramFiles", "ProgramW6432")]
    _git += [os.path.dirname(os.path.dirname(shutil.which("git") or ""))]
    _git = slashes(next((g for g in _git if os.path.exists(g + "/bin/bash.exe")), "C:/Program Files/Git"))
    SHELL, TOOLS = [_git + "/bin/bash.exe", "-c"], os.path.normpath(_git + "/usr/bin")  # never System32's bash, which is WSL
    LAST_PID = "sleep 1; cat /proc/$!/winpid"  # Git Bash has numbers of its own, and Windows' changes as the program starts

    def open(path, mode="r", *args, _open=open, **kw):
        """Text is the same on every system: UTF-8, and lines that end the way bash needs."""
        if "b" not in mode and not args:
            kw.setdefault("encoding", "utf-8")
            if "r" not in mode:
                kw.setdefault("newline", "\n")
        return _open(path, mode, *args, **kw)

    _kernel, _nt, _ptr, _u32 = ctypes.WinDLL("kernel32"), ctypes.WinDLL("ntdll"), ctypes.c_void_p, ctypes.c_uint32
    for _f, _returns, _takes in ((_kernel.OpenProcess, _ptr, [_u32, ctypes.c_int, _u32]), (_kernel.CloseHandle, ctypes.c_int, [_ptr]),
                                 (_kernel.WaitForSingleObject, _u32, [_ptr, _u32]), (_kernel.GetProcessTimes, ctypes.c_int, [_ptr] * 5),
                                 (_kernel.CreateToolhelp32Snapshot, _ptr, [_u32, _u32]), (_kernel.Process32FirstW, ctypes.c_int, [_ptr, _ptr]),
                                 (_kernel.Process32NextW, ctypes.c_int, [_ptr, _ptr]), (_kernel.GlobalMemoryStatusEx, ctypes.c_int, [_ptr]),
                                 (_nt.NtQueryInformationProcess, ctypes.c_int32, [_ptr, ctypes.c_int, _ptr, _u32, _ptr])):
        _f.restype, _f.argtypes = _returns, _takes

    class _Entry(ctypes.Structure):
        _fields_ = [("size", _u32), ("usage", _u32), ("pid", _u32), ("heap", ctypes.c_size_t), ("module", _u32), ("threads", _u32),
                    ("parent", _u32), ("priority", ctypes.c_int32), ("flags", _u32), ("name", ctypes.c_wchar * 260)]


def programs():
    """pid -> (parent's pid, command line, when it started) of everything running. Only Windows needs the last."""
    if not WINDOWS:
        out = subprocess.run(["ps", "-axwwo", "pid=,ppid=,args="], stdout=subprocess.PIPE, universal_newlines=True).stdout
        rows = [line.split(None, 2) for line in out.splitlines()]
        return {int(r[0]): (int(r[1]), r[2], 0) for r in rows if len(r) == 3}
    found, e = {}, _Entry(size=ctypes.sizeof(_Entry))
    listing = _kernel.CreateToolhelp32Snapshot(2, 0)
    more = _kernel.Process32FirstW(listing, ctypes.byref(e))
    while more:
        line, times = e.name, (ctypes.c_uint64 * 4)()
        handle = _kernel.OpenProcess(0x1000, 0, e.pid)
        if handle:
            _kernel.GetProcessTimes(handle, *(ctypes.byref(times, 8 * i) for i in range(4)))
            text = ctypes.create_string_buffer(70000)
            if _nt.NtQueryInformationProcess(handle, 60, text, len(text), None) == 0:  # its command line
                at = _ptr.from_buffer(text, ctypes.sizeof(_ptr)).value
                line = ctypes.wstring_at(at, ctypes.c_uint16.from_buffer(text).value // 2) if at else line
            _kernel.CloseHandle(handle)
        found[e.pid] = (e.parent, line, times[0])
        more = _kernel.Process32NextW(listing, ctypes.byref(e))
    _kernel.CloseHandle(listing)
    return found


def alive(pid):
    if WINDOWS:
        handle = _kernel.OpenProcess(0x100000, 0, pid)
        running = bool(handle) and _kernel.WaitForSingleObject(handle, 0) == 0x102  # it hasn't ended
        if handle:
            _kernel.CloseHandle(handle)
        return running
    try:
        os.kill(pid, 0)
    except OSError:
        return False
    return True


def kill(pid):
    try:
        os.kill(pid, 9)
    except OSError:
        pass  # it has just ended


def end_group(*pids):
    """End programs started with OWN_GROUP, and everything they started."""
    if not WINDOWS:
        for pid in pids:
            os.killpg(pid, signal.SIGKILL)
        return
    procs, todo, found = programs(), list(pids), set()
    earliest = procs[os.getpid()][2]  # a much older program may name a parent whose number has been used again
    while todo:
        at = todo.pop()
        found.add(at)
        since = procs[at][2] if at in procs else earliest
        todo += [pid for pid, (parent, _, began) in procs.items() if parent == at and began >= since and pid not in found]
    for pid in found:
        kill(pid)


def ask_to_stop(p):
    p.send_signal(signal.CTRL_BREAK_EVENT if WINDOWS else signal.SIGTERM)


def remove_folder(path):
    """Windows can't delete what is still open, and a program that has just ended may take a moment to let go."""
    for left in range(60, -1, -1):
        try:
            return shutil.rmtree(path)
        except OSError:
            if not os.path.exists(path):
                return
            if not left:
                raise
        if WINDOWS and left == 30:
            for pid, (_, line, _) in programs().items():
                if path in slashes(line):
                    kill(pid)
        time.sleep(0.2)


STAND_IN = r"""
use std::{env, fs, io::Write, path::Path, process::{exit, Command, Stdio}, thread::sleep, time::Duration};

#[cfg(windows)]
fn alive(pid: u32) -> bool {
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
        fn WaitForSingleObject(handle: *mut std::ffi::c_void, ms: u32) -> u32;
    }
    unsafe { let h = OpenProcess(0x100000, 0, pid); !h.is_null() && WaitForSingleObject(h, 0) == 258 }
}
#[cfg(not(windows))]
fn alive(pid: u32) -> bool {
    extern "C" { fn kill(pid: i32, signal: i32) -> i32; }
    unsafe { kill(pid as i32, 0) == 0 }
}
fn nap(seconds: f64) { sleep(Duration::from_secs_f64(seconds)) }
fn add(path: &str, line: String) {
    let mut f = fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
    f.write_all((line + "\n").as_bytes()).unwrap();
}
fn hold(mb: usize) -> Vec<u8> {
    let mut v = vec![0u8; mb << 20];
    for i in (0..v.len()).step_by(4096) { v[i] = (i >> 12) as u8 | 1 }
    v
}

fn main() {
    let me = env::current_exe().unwrap();
    let args: Vec<String> = env::args().skip(1).collect();
    // What to do is given directly, or stands in a file beside it. That leaves the arguments for what it pretends to be.
    let plan: Vec<String> = if args.first().is_some_and(|a| a == "--do") { args[1..].to_vec() } else {
        fs::read_to_string(me.with_extension("does")).expect("nothing to do").split_whitespace().map(String::from).collect()
    };
    let p = |i: usize| plan[i].as_str();
    let n = |i: usize| plan[i].parse::<f64>().unwrap();
    let again = |todo: &[&str]| Command::new(&me).arg("--do").args(todo).spawn().unwrap();
    let folder = me.parent().and_then(Path::parent).unwrap().to_string_lossy().trim_start_matches(r"\\?\").replace('\\', "/");
    let sdk = |name: &str| format!("{folder}/{name}");
    let there = |path: String| Path::new(&path).exists();
    match p(0) {
        "sleep" => nap(n(1)),
        "exit" => exit(n(1) as i64 as i32),
        "hold" => { let v = hold(n(1) as usize); nap(n(2)); std::hint::black_box(&v); }
        // FILE COUNT: an agent with so many programs under it, whose numbers go into the file
        "children" => {
            let all: Vec<_> = (0..n(2) as usize).map(|_| again(&["sleep", "90"])).collect();
            for c in &all { add(p(1), c.id().to_string()) }
            nap(90.0)
        }
        // FILE DEPTH MB ROOT MIDDLE: each starts the next, and the last holds the memory. The first and those between
        // end after so many seconds.
        "chain" => {
            add(p(1), std::process::id().to_string());
            let depth = n(2) as usize;
            if depth == 0 { let v = hold(n(3) as usize); nap(90.0); std::hint::black_box(&v); return }
            again(&["chain", p(1), &(depth - 1).to_string(), p(3), p(5), p(5)]);
            nap(n(4))
        }
        // FILE PROGRAM...: start a program that then belongs to nobody
        "launch" => {
            let c = Command::new(p(2)).args(&plan[3..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
            add(p(1), c.id().to_string())
        }
        "programs" => {
            for path in &plan[1..] { Command::new(path).args(["--do", "sleep", "60"]).spawn().unwrap(); }
            nap(60.0)
        }
        "emulator" => {
            add(&sdk("log"), format!("emulator {}", args.join(" ")));
            if there(sdk("fail")) {
                println!("INFO    | starting\nERROR   | Not enough space to create userdata partition");
                exit(1)
            }
            let end = if cfg!(windows) { ".exe" } else { "" };
            exit(Command::new(sdk("emulator/qemu-system-fake") + end).args(&args).status().unwrap().code().unwrap_or(1))
        }
        "qemu" => {
            let port = args.iter().position(|a| a == "-port").map_or("5554", |i| args[i + 1].as_str());
            let me = sdk("run/emulator-") + port;
            let off = me.clone() + ".off";
            let _ = fs::remove_file(&off);
            nap(0.3);
            fs::write(&me, std::process::id().to_string()).unwrap();
            while there(folder.clone()) && !there(off.clone()) { nap(0.1) }
            let _ = (fs::remove_file(&me), fs::remove_file(&off));
        }
        "adb" => {
            add(&sdk("log"), format!("adb {}", args.join(" ")));
            let it = sdk("run/") + args.get(1).map_or("", String::as_str);
            if args.first().map_or("", String::as_str) != "-s" || !fs::read_to_string(&it).is_ok_and(|t| t.trim().parse().is_ok_and(alive)) {
                eprintln!("error: device not found");
                exit(1)
            }
            match args[2..].join(" ").as_str() {
                "shell getprop sys.boot_completed" if !there(sdk("never-ready")) => println!("1"),
                "shell reboot -p" if !there(sdk("ignore-poweroff")) => fs::write(it + ".off", "").unwrap(),
                _ => {}
            }
        }
        other => panic!("can't {other}"),
    }
}
"""


def compiled():
    """One small program that can pretend to be others. Made on first use, and kept beside Heavy."""
    path = slashes(os.path.join(HERE, "target", "stand-in-%s%s" % (hashlib.sha256(STAND_IN.encode()).hexdigest()[:12], EXE)))
    if not os.path.exists(path):
        folder = tempfile.mkdtemp(dir=os.path.join(HERE, "target"))
        try:
            rustc = os.path.expanduser("~/.cargo/bin/rustc" + EXE)
            rustc = rustc if os.path.exists(rustc) else "rustc"
            subprocess.run([rustc, "--edition=2021", "--crate-name", "stand_in", "-o", folder + "/it" + EXE, "-"], cwd=HERE,
                           input=STAND_IN.encode(), check=True)
            os.replace(folder + "/it" + EXE, path)
        except OSError:
            if not os.path.exists(path):  # or another group was quicker
                raise
        finally:
            shutil.rmtree(folder, ignore_errors=True)
    return path


def stand_in(path, does=None):
    """Put it at this path, without an ending. Returns the path with one."""
    shutil.copy(compiled(), path + EXE)
    if does:
        with open(path + ".does", "w") as f:
            f.write(does)
    return path + EXE


class Base(unittest.TestCase):
    knobs = {}

    def setUp(self):
        self.dir = slashes(os.path.realpath(tempfile.mkdtemp(prefix="heavytest")))
        self.addCleanup(remove_folder, self.dir)  # last, once nothing uses it
        self.log = os.path.join(self.dir, "log")
        self.avail = os.path.join(self.dir, "avail")
        self.memory(20)
        self.env = {k: v for k, v in os.environ.items() if k != "HEAVY_TICKET"}
        self.env.update(HEAVY_HOME=self.dir + "/h", HEAVY_FAKE_AVAIL=self.avail, HEAVY_POLL="0.2",
                        HEAVY_TOGETHER="1", CLAUDE_CODE_SESSION_ID="s1", **self.knobs)
        if WINDOWS:
            self.env["PATH"] = TOOLS + ";" + self.env["PATH"]
        self.procs = []

    def tearDown(self):
        for j in self.status()["active"]:
            self.cli("cancel", str(j["id"]), "--user-said-so")
        for p in self.procs:
            try:
                p.communicate(timeout=15)  # let it stop its job first
            except subprocess.TimeoutExpired:
                end_group(p.pid) if WINDOWS else p.kill()
                p.communicate()
        if WINDOWS:
            end_group(*(p.pid for p in self.procs))  # a helper that is still running keeps the folder in use

    def home_at(self, path):
        self.home = self.env["HOME"] = self.env["USERPROFILE"] = path

    def memory(self, gb, level=1):
        if WINDOWS and os.path.exists(self.avail):  # a file that is being read can't be replaced, so change it in one go
            with open(self.avail, "r+b") as f:
                f.write(("%s %s" % (gb, level)).ljust(24).encode())
            return
        with open(self.avail + ".new", "w") as f:
            f.write(("%s %s" % (gb, level)).ljust(24))
        os.rename(self.avail + ".new", self.avail)

    def start(self, *args, session="s1", **kw):
        if WINDOWS:
            kw.update(OWN_GROUP)  # so it can be asked to stop without asking the tests too
        p = subprocess.Popen([HEAVY] + list(args), env=dict(self.env, CLAUDE_CODE_SESSION_ID=session),
                             cwd=self.dir, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                             encoding="utf-8", **kw)
        self.procs.append(p)
        return p

    def cli(self, *args, **kw):
        p = self.start(*args, **kw)
        out, err = p.communicate(timeout=180 if sys.platform == "win32" else 60)
        return p.returncode, out, err

    def status(self):
        return json.loads(self.cli("status", "--json")[1])

    def job(self, jid):
        s = self.status()
        return next((j for j in s["active"] + s["recent"] if j["id"] == jid), None)

    def until(self, fn, what, timeout=30):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            if fn():
                return
            time.sleep(0.1)
        self.fail("timed out waiting for: " + what)

    def state(self, jid, state):
        self.until(lambda: (self.job(jid) or {}).get("state") == state, "#%d %s" % (jid, state))

    def work(self, tag, secs=0.4):
        return ["bash", "-c", "echo +%s >> '%s'; sleep %s; echo -%s >> '%s'" % (
            tag, self.log, secs, tag, self.log)]

    def lines(self):
        if not os.path.exists(self.log):
            return []
        with open(self.log) as f:
            return f.read().split()


class Races(Base):
    def test_simultaneous_jobs_never_overlap(self):
        ps = [self.start("run", "--mem", "1G", "--", *self.work("j%d" % i), session="s%d" % i)
              for i in range(8)]
        for p in ps:
            p.communicate(timeout=60)
            self.assertEqual(p.returncode, 0)
        out = self.lines()
        self.assertEqual(len(out), 16)
        for a, b in zip(out[::2], out[1::2]):
            self.assertEqual((a[0], b[0], a[1:]), ("+", "-", b[1:]))


class Joining(Base):
    def test_jobs_joining_while_others_check_are_not_dropped(self):
        self.env["HEAVY_POLL"] = "0.05"
        for i in range(14):
            self.start("run", "--mem", "1G", "--", "true", session="s%d" % i)
            time.sleep(0.01)
        self.assertEqual([p.wait(timeout=60) for p in self.procs], [0] * 14)


class Order(Base):
    def test_first_come_first_served_then_bump(self):
        self.start("run", "--", "sleep", "3")
        self.state(1, "running")
        for i, t in enumerate("abc", 2):
            self.start("run", "--", *self.work(t, 0.1))
            self.state(i, "queued")
        self.assertEqual(self.cli("bump", "4")[0], 0)
        self.until(lambda: len(self.lines()) == 6, "all jobs")
        self.assertEqual([x for x in self.lines() if x[0] == "+"], ["+c", "+a", "+b"])

    def test_big_job_that_fits_is_not_overtaken(self):
        self.start("run", "--", "sleep", "2")
        self.state(1, "running")
        self.start("run", "--mem", "13G", "--", *self.work("big", 0.1))
        self.state(2, "queued")
        self.start("run", "--mem", "1G", "--", *self.work("small", 0.1))
        self.until(lambda: len(self.lines()) == 4, "both jobs")
        self.assertEqual(self.lines()[0], "+big")


class Update(Base):
    def test_waiting_jobs_switch_to_a_new_version(self):
        mine = self.dir + "/heavy" + EXE
        shutil.copy(HEAVY, mine)
        self.start("run", "--", "sleep", "6")
        self.state(1, "running")
        with open(self.dir + "/err", "w") as err:
            p = subprocess.Popen([mine, "run", "--", *self.work("waited", 0.1)], env=dict(self.env, HEAVY_SESSION="w"),
                                 cwd=self.dir, stdin=subprocess.DEVNULL, stderr=err)
        self.procs.append(p)
        self.state(2, "queued")
        if WINDOWS:  # a program in use can be moved away but not replaced, and only a real program can take over
            shutil.copy(HEAVY, self.dir + "/new.exe")
            os.rename(mine, self.dir + "/old.exe")
            os.rename(self.dir + "/new.exe", mine)
            self.until(lambda: any(self.dir in slashes(line) and line.endswith("carry-on 2") for _, line, _ in programs().values()),
                       "the new one taking over", 10)
            self.assertEqual(p.wait(timeout=30), 0)
            self.assertEqual(self.lines(), ["+waited", "-waited"])
            self.assertEqual(self.cli("carry-on", "2")[0], 2)
            return
        # The "update" notes that it was used, then hands over to the real thing.
        with open(self.dir + "/new", "w") as f:
            f.write('#!/bin/bash\necho "$@" >> "%s/used"\nexec "%s" "$@"\n' % (self.dir, HEAVY))
        os.chmod(self.dir + "/new", 0o755)
        os.rename(self.dir + "/new", mine)
        self.assertEqual(p.wait(timeout=30), 0)
        self.assertEqual(self.lines(), ["+waited", "-waited"])
        with open(self.dir + "/used") as f:
            self.assertEqual(f.read(), "carry-on 2\n")
        self.assertEqual(self.cli("carry-on", "2")[0], 2)  # nobody else may


class Crashes(Base):
    @unittest.skipUnless(sys.platform == "darwin", "others don't give start times as a time of day")
    def test_jobs_survive_a_change_of_time_zone(self):
        w = self.start("run", "--", "sleep", "3")
        self.state(1, "running")
        utc = subprocess.check_output(["ps", "-o", "lstart=", "-p", str(w.pid)], text=True,
                                      env={"TZ": "UTC0", "LC_ALL": "C", "PATH": "/bin:/usr/bin"})
        self.assertEqual(self.job(1)["owner_start"].split(), utc.split())

    def test_exit_code_and_output_pass_through(self):
        code, out, _ = self.cli("run", "--", "bash", "-c", "echo hello; exit 7")
        self.assertEqual((code, out), (7, "hello\n"))

    def test_missing_program(self):
        self.assertEqual(self.cli("run", "--", "no-such-program-x")[0], 127)
        self.assertEqual(self.job(1)["state"], "failed")

    def test_killed_waiter_is_skipped(self):
        self.start("run", "--", "sleep", "2")
        self.state(1, "running")
        w = self.start("run", "--", *self.work("dead"))
        self.state(2, "queued")
        w.kill()
        w.wait()
        self.assertEqual(self.cli("run", "--", *self.work("next", 0.1))[0], 0)
        self.assertEqual(self.lines(), ["+next", "-next"])
        self.assertEqual(self.job(2)["state"], "lost")
        self.assertEqual(self.cli("resume", "2")[0], 0)
        self.assertEqual(self.lines()[-1], "-dead")

    def test_killed_wrapper_keeps_slot_while_job_lives(self):
        w = self.start("run", "--", *self.work("orphan", 3))
        self.until(lambda: self.lines() and self.job(1)["family"] != "{}", "job tracked")
        w.kill()
        w.wait()
        self.assertEqual(self.cli("run", "--", *self.work("after", 0.1))[0], 0)
        self.assertEqual(self.lines(), ["+orphan", "-orphan", "+after", "-after"])

    def test_terminating_wrapper_stops_the_job(self):
        w = self.start("run", "--", "bash", "-c", "sleep 300 & (%s) > '%s'; wait" % (LAST_PID, self.log))
        self.until(self.lines, "job started")
        pid = int(self.lines()[0])
        self.assertTrue(alive(pid))
        ask_to_stop(w)
        w.wait(timeout=20)
        self.assertFalse(alive(pid))
        self.assertEqual(self.job(1)["state"], "cancelled")


class Leftovers(Base):
    knobs = {"HEAVY_LINGER_MB": "0.1", "HEAVY_LINGER": "600"}

    def test_leftover_child_holds_slot(self):
        code, _, err = self.cli("run", "--", "bash", "-c",
                                "(sleep 8; echo gone >> '%s') >/dev/null 2>&1 & sleep 0.5" % self.log)
        self.assertEqual(code, 0)
        self.assertIn("left processes", err)
        self.assertRegex(err, r"\((bash|sleep) \d+")
        self.assertEqual(self.job(1)["state"], "lingering")
        self.assertEqual(self.cli("run", "--", *self.work("next", 0.1))[0], 0)
        self.assertEqual(self.lines(), ["gone", "+next", "-next"])


class Together(Base):
    knobs = {"HEAVY_PARK": "60"}

    def setUp(self):
        super().setUp()
        self.env["HEAVY_TOGETHER"] = "3"

    def begin(self, folder, mem, *args, secs="30"):
        """Submit a job from its own folder."""
        path = os.path.join(self.dir, folder)
        os.makedirs(path, exist_ok=True)
        here, self.dir = self.dir, path
        try:
            return self.start("run", "--mem", mem, "--name", folder, *args, "--", "sleep", secs, session=folder)
        finally:
            self.dir = here

    def stays_waiting(self, jid, reason):
        self.until(lambda: reason in (self.job(jid) or {}).get("note", ""), "#%d held back: %s" % (jid, reason))
        time.sleep(1)
        self.assertEqual(self.job(jid)["state"], "queued")

    def test_a_small_job_slips_ahead_only_if_it_delays_nobody(self):
        self.memory(32)
        self.begin("a", "2G")
        self.state(1, "running")
        self.begin("a", "3G", "--again", secs="1.5")  # has to wait: same folder
        self.state(2, "queued")
        self.begin("huge", "9G")
        self.begin("b", "1G")
        self.state(4, "running")
        self.assertEqual(self.job(2)["state"], "queued")
        self.state(3, "running")
        self.begin("c", "1G")
        self.stays_waiting(5, "waiting ahead")  # three at most
        self.cli("cancel", "1", session="a")
        self.state(2, "running")  # its turn came before c's

    def test_small_jobs_pair_up_unless_that_could_delay_a_big_one(self):
        self.env.update(HEAVY_PARK="1", HEAVY_SETTLE="0.5")
        self.memory(15)
        self.assertEqual(self.begin("big", "20G").wait(timeout=20), 75)
        self.start("resume", "1", session="big")
        self.state(1, "queued")
        self.begin("a", "1G")
        self.state(2, "running")
        self.memory(23.5)  # room for the big one as soon as "a" ends
        self.begin("b", "1G")
        self.stays_waiting(3, "a bigger job ahead gets the next chance")
        self.memory(15)  # no room for it either way
        self.state(3, "running")

    def test_runs_side_by_side_up_to_the_limit(self):
        self.memory(30)
        for i, f in enumerate("abc", 1):
            self.begin(f, "1G")
            self.state(i, "running")
        self.begin("d", "1G")
        self.stays_waiting(4, "3 jobs at most")
        self.cli("cancel", "1", "--user-said-so")
        self.state(4, "running")

    def test_without_a_limit_only_memory_decides(self):
        self.env["HEAVY_TOGETHER"] = "0"
        self.memory(25)
        for i in range(1, 6):
            self.begin("j%d" % i, "4G")
            self.state(i, "running")  # new to Heavy, and no turns taken: they fit
        self.begin("j6", "4G")  # 24 GB, which leaves 1 of the 3 that stay free
        self.stays_waiting(6, "not enough memory")
        self.begin("j7", "2G")
        self.state(7, "running")  # fills the gap, since #6 fits as soon as the others end

    def test_memory_can_be_filled_down_to_the_reserve(self):
        self.memory(21)
        self.begin("a", "9G")
        self.state(1, "running")
        self.begin("b", "9G")
        self.state(2, "running")  # exactly 3 GB left

    def test_the_user_can_change_the_reserve(self):
        self.memory(21)
        self.assertIn("3.0 GB stays free", "".join(self.cli("reserve")[1:]))
        self.assertEqual(self.cli("reserve", "6G")[0], 0)
        self.begin("a", "9G")
        self.state(1, "running")
        self.begin("b", "9G")
        self.stays_waiting(2, "6.0 GB stays free")
        self.assertEqual(self.cli("reserve", "3")[0], 0)
        self.state(2, "running")  # one that was already waiting notices
        for wrong in ("0", "0.5G", "30G", "lots"):
            self.assertEqual(self.cli("reserve", wrong)[0], 2)
        self.assertEqual(self.status()["reserve_mb"], 3072)

    def test_nothing_joins_a_job_that_outgrows_its_estimate(self):
        self.env["HEAVY_CALM"] = "4"
        self.memory(30)
        grow = "import time; a = bytearray(120 << 20); a[::4096] = b'x' * len(a[::4096]); time.sleep(20)"
        self.start("run", "--mem", "50M", "--", PYTHON, "-c", grow, session="liar")
        self.state(1, "running")
        self.until(lambda: self.job(1)["peak"] > 100, "it outgrowing its estimate")
        self.begin("b", "1G")
        self.stays_waiting(2, "still growing")
        self.state(2, "running")  # once it has settled
        self.assertEqual(self.job(1)["state"], "running")

    def test_same_folder_takes_turns(self):
        self.begin("a", "1G")
        self.state(1, "running")
        self.begin("a", "1G", "--again")
        self.stays_waiting(2, "same folder")
        self.begin("a", "1G", "--again", "--independent")
        self.state(3, "running")

    def test_performance_tests_run_alone(self):
        self.begin("a", "1G", secs="4")
        self.state(1, "running")
        self.begin("perf", "1G", "--exclusive")
        self.stays_waiting(2, "runs alone")
        self.begin("c", "1G")
        self.state(2, "running")
        self.stays_waiting(3, "runs alone")

    def test_user_can_go_back_to_one_at_a_time(self):
        self.assertEqual(self.cli("together", "1")[0], 0)
        self.begin("a", "1G")
        self.state(1, "running")
        self.begin("b", "1G")
        self.stays_waiting(2, "one job at a time")


class Off(Base):
    def test_jobs_start_at_once_and_each_session_is_told_once(self):
        self.memory(1)  # nothing would fit
        waiting = self.start("run", "--mem", "8G", "--", *self.work("waited", 0.1))
        self.state(1, "queued")
        self.assertEqual(self.cli("off")[0], 2)  # an agent can't decide this
        self.assertEqual(self.cli("off", "--user-said-so")[0], 0)
        waiting.communicate(timeout=20)
        self.assertEqual((waiting.returncode, self.lines()), (0, ["+waited", "-waited"]))
        told = [self.cli("run", "--mem", "8G", "--", "sh", "-c", "exit 5", session=s) for s in ("s1", "s1", "s2")]
        self.assertEqual([c for c, _, _ in told], [5, 5, 5])
        self.assertEqual(["is turned off" in e for _, _, e in told], [True, False, True])
        self.assertIn("Heavy is OFF", self.cli("status")[1])
        self.assertEqual(self.cli("on")[0], 0)
        self.start("run", "--mem", "8G", "--", "true")
        self.state(2, "queued")

    def test_opening_the_app_undoes_only_the_apps_own_switch(self):
        off = lambda: "Heavy is OFF" in self.cli("status")[1]
        self.cli("off", "--user-said-so")
        self.cli("on", "--app-opened")
        self.assertTrue(off())
        self.cli("off", "--until-app-opens", "--user-said-so")
        self.assertTrue(off())
        self.cli("on", "--app-opened")
        self.assertFalse(off())
        self.assertEqual(self.cli("on")[0], 0)  # already on


class Install(Base):
    """Everything happens in a pretend home folder."""
    RULES = "# My rules\n\nBe brief.\n"
    SETTINGS = ('{\n  "zeta": 1,\n  "hooks": {\n    "PreToolUse": [\n      {\n        "matcher": "Bash",\n        "hooks": [\n'
                '          {\n            "type": "command",\n            "command": "caf\u00e9.sh"\n          }\n        ]\n      }\n    ]\n  },\n'
                '  "alpha": 1.50\n}\n')

    def setUp(self):
        super().setUp()
        self.home_at(self.dir + "/home")
        self.claude = self.home + "/.claude"
        os.makedirs(self.claude)
        self.env.pop("CLAUDE_CONFIG_DIR", None)

    def put(self, name, text):
        with open(self.claude + "/" + name, "w") as f:
            f.write(text)

    def read(self, name):
        path = self.claude + "/" + name
        if not os.path.exists(path):
            return None
        with open(path) as f:
            return f.read()

    def installed(self):
        return os.path.exists(self.home + "/.local/bin/heavy" + EXE)

    def uninstall(self, *args):
        return self.cli("uninstall", "--user-said-so", *args)

    def test_round_trip_leaves_the_users_files_as_they_were(self):
        self.put("CLAUDE.md", self.RULES)
        self.put("settings.json", self.SETTINGS)
        self.cli("run", "--", "true")
        self.assertEqual(self.cli("install")[0], 0)
        rules, settings = self.read("CLAUDE.md"), self.read("settings.json")
        self.assertTrue(rules.startswith(self.RULES))
        self.assertIn("always call it Heavy, in bold", rules)
        self.assertNotIn("{GB}", rules)
        self.assertIn("$env:ANDROID_SERIAL='<serial>';" if WINDOWS else "ANDROID_SERIAL=<serial>", rules)
        for apples in ("iPhone", "visionOS", "UDID"):  # only a Mac has those
            self.assertEqual(apples in rules, sys.platform == "darwin", apples)
        self.assertEqual("this Mac" in rules, sys.platform == "darwin")
        self.assertEqual(list(json.loads(settings)), ["zeta", "hooks", "alpha"])
        self.assertEqual(len(json.loads(settings)["hooks"]["PreToolUse"]), 2)
        self.assertEqual(self.cli("install")[0], 0)  # again changes nothing
        self.assertEqual((self.read("CLAUDE.md"), self.read("settings.json")), (rules, settings))
        self.assertTrue(self.installed())
        self.assertEqual(self.uninstall()[0], 0)
        self.assertEqual(self.read("CLAUDE.md").strip(), self.RULES.strip())
        self.assertEqual(json.loads(self.read("settings.json")), json.loads(self.SETTINGS))
        self.assertIn("caf\u00e9.sh", self.read("settings.json"))
        self.assertFalse(self.installed())
        self.assertTrue(os.path.exists(self.dir + "/h/queue.db"))
        self.assertEqual(self.uninstall()[0], 0)  # nothing left to do

    def test_fresh_setup_and_deleting_everything(self):
        self.cli("run", "--", "true")
        self.assertEqual(self.cli("install")[0], 0)
        self.assertEqual(self.uninstall("--delete-data")[0], 0)
        self.assertEqual((self.read("CLAUDE.md"), json.loads(self.read("settings.json"))), (None, {}))
        self.assertFalse(os.path.exists(self.dir + "/h/queue.db"))

    def test_older_setup_is_replaced_in_place(self):
        self.put("CLAUDE.md", "# Heavy is the resource manager on this Mac\n\nold words\n## part\nmore\n\n" + self.RULES)
        old = {"type": "command", "command": '[ -x "$HOME/.local/bin/heavy" ] && "$HOME/.local/bin/heavy" hook || true'}
        self.put("settings.json", json.dumps({"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [old]}]}}))
        self.cli("install")
        self.assertNotIn("old words", self.read("CLAUDE.md"))
        self.assertTrue(self.read("CLAUDE.md").endswith(self.RULES))
        self.assertEqual(self.read("CLAUDE.md").count("# Heavy is the resource manager"), 1)
        groups = json.loads(self.read("settings.json"))["hooks"]["PreToolUse"]
        self.assertEqual([g["matcher"] for g in groups], ["Bash|PowerShell" if WINDOWS else "Bash|mcp__Claude_Code_iOS_Simulator__control"])
        self.uninstall()
        self.assertEqual(self.read("CLAUDE.md"), self.RULES)

    def test_unreadable_settings_change_nothing(self):
        self.put("CLAUDE.md", self.RULES)
        self.put("settings.json", "{ oops")
        code, _, err = self.cli("install")
        self.assertNotEqual(code, 0)
        self.assertIn("isn't valid JSON", err)
        self.assertEqual((self.read("CLAUDE.md"), self.read("settings.json"), self.installed()), (self.RULES, "{ oops", False))

    def test_linked_files_stay_linked(self):
        with open(self.dir + "/dotfile.md", "w") as f:
            f.write(self.RULES)
        try:
            os.symlink(self.dir + "/dotfile.md", self.claude + "/CLAUDE.md")
        except OSError as e:
            if WINDOWS and e.winerror == 1314:
                self.skipTest("this Windows account may not make links")
            raise
        self.cli("install")
        self.assertTrue(os.path.islink(self.claude + "/CLAUDE.md"))
        with open(self.dir + "/dotfile.md") as f:
            self.assertIn("Heavy", f.read())

    def test_uninstall_waits_for_jobs_and_for_the_user(self):
        self.cli("install")
        self.assertEqual(self.cli("uninstall")[0], 2)  # an agent can't decide this
        self.start("run", "--name", "render", "--", "sleep", "30")
        self.state(1, "running")
        code, _, err = self.uninstall()
        self.assertEqual(code, 2)
        self.assertIn("#1 render", err)
        self.assertTrue(self.installed())

    def test_without_claude_code(self):
        os.rmdir(self.claude)
        code, _, err = self.cli("install")
        self.assertEqual(code, 0)
        self.assertIn("no coding agent is set up here", err)
        self.assertTrue(self.installed())
        self.assertFalse(os.path.exists(self.claude))


class Report(Base):
    def report(self, *args):
        code, out, err = self.cli("report", "--print", *args)
        self.assertEqual(code, 0, err)
        return out

    def hook(self, command, session):
        data = {"tool_name": "Bash", "session_id": session, "tool_input": {"command": command}}
        subprocess.run(HOOK, input=json.dumps(data), env=self.env, stdout=subprocess.PIPE, universal_newlines=True, check=True)

    def test_tells_the_story_in_order(self):
        self.memory(5)
        p = self.start("run", "--mem", "4G", "--", "sleep", "0.1")
        self.until(lambda: "is waiting" in self.report(), "the wait to be logged")
        self.memory(20)
        p.communicate(timeout=20)
        self.hook("cd /x && ./gradlew build", "ignored")
        self.hook("xcodebuild test", "listened")
        self.cli("run", "--", "bash", "-c", "true; xcodebuild -version; sleep 0", session="listened")
        self.cli("run", "--", "/no/such/program")
        text = self.report("--note", "It got **stuck**.")
        steps = ["It got **stuck**.", "asked to run job #1 (`sleep`): 4.0 GB asked for", "job #1 (`sleep`) is waiting: 2.0 GB short",
                 "job #1 (`sleep`) started: nothing else running", "job #1 (`sleep`) finished: exit code 0",
                 "stopped from running `gradlew` directly", "stopped from running `xcodebuild` directly", "could not start: no such program", "## Jobs"]
        at = [text.find(x) for x in steps]
        self.assertNotIn(-1, at, text)
        self.assertEqual(at, sorted(at), text)
        self.assertRegex(text, "never sent `gradlew` to Heavy")

    def test_sending_it_to_heavy_afterwards_counts(self):
        with open(self.dir + "/xcodebuild", "w") as f:
            f.write("#!/bin/sh\n")
        os.chmod(self.dir + "/xcodebuild", 0o755)
        self.hook("xcodebuild test", "s1")
        self.assertIn("never sent", self.report())
        self.cli("run", "--", "bash", "-c", "cd . && ./xcodebuild test")
        self.assertNotIn("never sent", self.report())

    def test_nothing_private_gets_out(self):
        secret = "zebra"
        folder = self.dir + "/zebra-project"
        os.makedirs(folder)
        tool = folder + "/zebratool"
        with open(tool, "w") as f:
            f.write("#!/bin/sh\nsleep 0.3\n")
        os.chmod(tool, 0o755)
        run = ["run", "--name", "zebra job", "--mem", "1G", "--", "env", "TOKEN=zebra", tool, "--password", "zebra"]
        first = self.start(*run, session="zebra-session")
        self.state(1, "running")
        behind = self.start("run", "--name", "zebra two", "--", "bash", "-c", "TOKEN=zebra %s zebra" % tool, session="zebra-session")
        self.cli(*run, session="zebra-session")  # refused as a duplicate
        for p in (first, behind):
            p.communicate(timeout=20)
        self.hook("TOKEN=zebra xcodebuild -scheme zebra", "zebra-session")
        self.hook("xcrun simctl boot zebra", "zebra-session")
        self.cli("run", "--", "/zebra/zebra")
        self.cli("off", "--user-said-so")
        self.cli("run", "--", tool, "zebra", session="zebra-session")
        text = self.report()
        self.assertNotIn(secret, text.lower())
        user = os.path.expanduser("~")
        for name in (self.dir, self.dir.replace("/", os.sep), user, slashes(user), os.path.basename(user), platform.node()):
            self.assertNotIn(name, text)
        self.assertIn("Program 1", text)
        self.assertIn("Session A ran Program 1 with Heavy off", text)
        self.assertIn("zebra job", self.cli("log")[1])  # the user's own view, which stays on this computer

    def test_files_times_and_limits(self):
        self.cli("run", "--", "true")
        code, out, _ = self.cli("report", "--around", time.strftime("%H:%M"), "--hours", "1")
        path = out.strip()
        self.assertEqual(code, 0)
        if not WINDOWS:  # there, the folder is the user's own
            self.assertEqual(os.stat(path).st_mode & 0o777, 0o600)
        with open(path) as f:
            self.assertIn("finished: exit code 0", f.read())
        self.assertEqual(self.cli("report", "--around", "25:99")[0], 2)
        then = time.strftime("%H:%M", time.localtime(time.time() - 6 * 3600))
        self.assertIn("Nothing recorded", self.report("--around", then, "--hours", "1"))
        self.assertIn("finished: exit code 0", self.cli("log")[1])


class Readings(Base):
    @unittest.skipUnless(sys.platform == "darwin", "others report this themselves")
    def test_memory_in_use_by_apps_is_not_called_available(self):
        del self.env["HEAVY_FAKE_AVAIL"]
        s = self.status()
        pages = subprocess.run(["vm_stat"], stdout=subprocess.PIPE, universal_newlines=True).stdout
        size = int(re.search(r"page size of (\d+)", pages).group(1))
        mb = lambda name: int(re.search(re.escape(name) + r":\s+(\d+)", pages).group(1)) * size / 2 ** 20
        in_use = mb('"Anonymous pages') if '"Anonymous pages' in pages else mb("Anonymous pages")
        most = s["total_mb"] - in_use - mb("Pages wired down") + s["total_mb"] / 8 + 1500  # it moves between readings
        self.assertGreater(s["available_mb"], 0)
        self.assertLess(s["available_mb"], most)

    @unittest.skipUnless(sys.platform.startswith("linux"), "needs Linux")
    def test_linux_readings_match_the_system(self):
        del self.env["HEAVY_FAKE_AVAIL"]
        s = self.status()
        with open("/proc/meminfo") as f:
            m = {l.split(":")[0]: int(l.split()[1]) / 1024 for l in f}
        self.assertAlmostEqual(s["total_mb"], m["MemTotal"], delta=1)
        self.assertAlmostEqual(s["available_mb"], m["MemAvailable"], delta=1500)
        hold = "x=b'x'*300000000; import time; time.sleep(4)"
        self.cli("run", "--", "/usr/bin/python3", "-c", hold)
        self.assertGreater(self.job(1)["peak"], 280)
        self.assertLess(self.job(1)["peak"], 400)

    def test_work_handed_to_a_program_outside_the_job_is_counted(self):
        serve = [self.dir + "/llama-server", "BEGIN{for(i=0;i<3000000;i++)a[i]=i; system(\"sleep 20\")}"]
        if COMPILED:
            stand_in(self.dir + "/ollama", "sleep 40")
            serve = [stand_in(self.dir + "/llama-server", "hold 200 20")]
        else:
            for name, real in (("ollama", "/bin/sleep"), ("llama-server", "/usr/bin/awk")):
                os.symlink(real, self.dir + "/" + name)
        with open(self.dir + "/ask.sh", "w") as f:
            f.write("cd '%s'; ./ollama 40\n" % self.dir)  # hidden in a script, as agents often do
        self.start("run", "--", "bash", "ask.sh")
        self.state(1, "running")
        self.start("run", "--stays-open", "--", "sleep", "0.1")
        server = subprocess.Popen(serve, **OWN_GROUP)
        try:
            self.until(lambda: self.job(1)["peak"] > 100, "the helper's memory being counted", 35)
        finally:
            end_group(server.pid)
            server.wait()


class StaysOpen(Base):
    knobs = {"HEAVY_PARK": "1.5"}

    def emulator(self):
        path = self.dir + "/emulator"
        if COMPILED:
            return stand_in(path, "sleep 60")
        with open(path, "w") as f:
            f.write("#!/bin/bash\nsleep 60\n")
        os.chmod(path, 0o755)
        return path

    def test_emulator_lets_builds_run_beside_it(self):
        self.memory(12)
        self.start("run", "--mem", "4G", "--", self.emulator(), "-avd", "x")
        self.state(1, "serving")
        self.assertEqual(self.cli("run", "--mem", "2G", "--", "true")[0], 0)
        # It hasn't used its 4 GB yet, so a job that would need them is held back.
        self.start("run", "--mem", "6G", "--", "true")
        self.until(lambda: "promised" in (self.job(3) or {}).get("note", ""), "holding back the big job")
        self.assertEqual(self.job(1)["state"], "serving")
        self.assertEqual(self.cli("cancel", "1")[0], 0)
        self.state(1, "cancelled")

    def test_being_woken_when_it_starts(self):
        self.env["HEAVY_PARK"] = "15"  # it must still be waiting when there is room
        self.memory(5)
        w = self.start("run", "--mem", "4G", "--", self.emulator())
        self.state(1, "queued")
        self.assertIn("heavy wait --started 1", w.stderr.readline())
        started = self.start("wait", "--started", "1")
        time.sleep(1)
        self.assertIsNone(started.poll())
        self.memory(12)
        self.assertIn("has started", started.communicate(timeout=20)[1])
        self.assertEqual(started.returncode, 0)
        self.assertEqual(self.job(1)["state"], "serving")

    def test_your_own_open_one_is_named_when_memory_is_short(self):
        self.env["HEAVY_LINGER_MB"] = "0.1"
        self.start("run", "--mem", "1G", "--", self.emulator())
        self.state(1, "serving")
        self.until(lambda: self.job(1)["peak"] > 0.1, "its memory being measured")
        self.memory(4)
        self.start("run", "--mem", "3G", "--", "true")
        self.until(lambda: "your own #1 (emulator)" in (self.job(2) or {}).get("note", ""), "naming it")

    def test_undeclared_server_is_spotted(self):
        self.start("run", "--", "sleep", "60")
        self.state(1, "running")
        code, _, err = self.cli("run", "--", *self.work("build", 0.1))
        self.assertEqual(code, 7)
        self.assertIn("heavy stays-open 1", err)
        self.assertEqual(self.cli("stays-open", "1", session="s2")[0], 2)  # not theirs
        self.assertEqual(self.cli("stays-open", "1")[0], 0)
        self.assertEqual(self.cli("resume", "2")[0], 0)
        self.assertEqual(self.job(1)["state"], "serving")

    def test_busy_job_is_left_alone(self):
        self.start("run", "--", "bash", "-c", "end=$((SECONDS+5)); while [ $SECONDS -lt $end ]; do :; done")
        self.state(1, "running")
        self.assertEqual(self.cli("run", "--", "true")[0], 0)

    def test_older_queue_is_upgraded(self):
        self.assertEqual(self.cli("run", "--", "true")[0], 0)
        db = sqlite3.connect(self.dir + "/h/queue.db")
        db.execute("ALTER TABLE jobs DROP COLUMN service")
        db.commit()
        db.close()
        ps = [self.start("status") for _ in range(6)]
        for p in ps:
            self.assertIn("true", p.communicate(timeout=20)[0])
            self.assertEqual(p.returncode, 0)


class Requests(Base):
    def test_nested_job_uses_parents_slot(self):
        code, out, _ = self.cli("run", "--", HEAVY, "run", "--", "echo", "inner")
        self.assertEqual((code, out), (0, "inner\n"))
        self.assertIsNone(self.job(2))

    def test_duplicates(self):
        self.start("run", "--", "sleep", "3")
        self.state(1, "running")
        self.assertEqual(self.cli("run", "--", "sleep", "3")[0], 3)
        self.start("run", "--", "sleep", "3", session="other")
        self.state(2, "queued")
        self.assertEqual(self.cli("wait", "1")[0], 0)

    def test_crash_loop_is_stopped_but_ordinary_failures_are_not(self):
        for _ in range(3):
            self.assertEqual(self.cli("run", "--", "false")[0], 1)
        crash = ["run", "--", "bash", "-c", "kill -9 $$"]
        codes = [self.cli(*crash)[0] for _ in range(3)]
        killed = codes[0] if WINDOWS else 137  # Git Bash has its own way to put a signal into a code
        self.assertGreater(killed, 128)
        self.assertEqual(codes, [killed, killed, 4])

    def test_cancel_running_and_ownership(self):
        w = self.start("run", "--", "sleep", "300")
        self.state(1, "running")
        self.assertEqual(self.cli("cancel", "1", session="other")[0], 2)
        self.assertEqual(self.cli("cancel", "1")[0], 0)
        self.assertEqual(w.wait(timeout=20), 130)

    def test_bad_requests(self):
        self.assertEqual(self.cli("run", "--mem", "500G", "--", "true")[0], 2)
        self.assertEqual(self.cli("run", "--mem", "lots", "--", "true")[0], 2)
        self.assertEqual(self.cli("run")[0], 2)


class Budget(Base):
    knobs = {"HEAVY_PARK": "1", "HEAVY_SETTLE": "1"}

    def test_job_that_asked_starts_by_itself_when_memory_frees(self):
        self.memory(5)
        code, _, err = self.cli("run", "--mem", "13G", "--", *self.work("big", 0.1))
        self.assertEqual(code, 75)
        self.assertIn("11.0 GB short", err)
        w = self.start("resume", "1")
        time.sleep(2)
        self.assertIsNone(w.poll())  # on standby: neither exits nor asks a second time
        self.memory(20)
        self.assertEqual(w.wait(timeout=20), 0)
        self.assertEqual(self.lines(), ["+big", "-big"])

    def test_approve_reaches_a_job_on_standby(self):
        self.memory(5)
        self.assertEqual(self.cli("run", "--mem", "13G", "--", *self.work("big", 0.1))[0], 75)
        w = self.start("resume", "1")
        self.state(1, "queued")
        self.assertEqual(self.cli("approve", "1")[0], 0)
        self.assertEqual(w.wait(timeout=20), 0)

    def test_approve_before_resume_is_kept(self):
        self.memory(5)
        self.assertEqual(self.cli("run", "--mem", "13G", "--", *self.work("big", 0.1))[0], 75)
        self.assertEqual(self.cli("approve", "1")[0], 0)
        self.assertEqual(self.cli("resume", "1")[0], 0)


class Passing(Base):
    knobs = {"HEAVY_PARK": "1", "HEAVY_SETTLE": "1"}

    def test_bigger_job_asks_even_after_a_smaller_one_did(self):
        self.memory(5)
        self.assertEqual(self.cli("run", "--mem", "5G", "--", *self.work("a"))[0], 75)
        self.assertEqual(self.cli("run", "--mem", "20G", "--", *self.work("b"), session="s2")[0], 75)
        self.start("run", "--mem", "6G", "--", *self.work("c"), session="s3")
        time.sleep(2.5)
        self.assertEqual(self.job(3)["state"], "queued")  # covered by the 20 GB question
        self.assertIn("waiting for memory", self.job(3)["note"])
        self.assertEqual(self.cli("cancel", "2", session="s2")[0], 0)
        self.state(3, "parked")  # nobody is asking on its behalf any more, so it asks

    def test_blocked_job_lets_small_ones_pass_but_picks_first(self):
        self.memory(8)
        self.assertEqual(self.cli("run", "--mem", "13G", "--", *self.work("big", 0.1))[0], 75)
        self.start("resume", "1")
        self.state(1, "queued")
        for i, t in enumerate("ab", 2):
            self.start("run", "--mem", "1G", "--", *self.work(t, 1), session=t)
            self.state(i, "running" if t == "a" else "queued")
        self.memory(20)  # frees up while "a" runs: "big" goes before "b"
        self.until(lambda: len(self.lines()) == 6, "all jobs")
        self.assertEqual([x for x in self.lines() if x[0] == "+"], ["+a", "+big", "+b"])


class Overdue(Base):
    knobs = {"HEAVY_SETTLE": "1", "HEAVY_PARK": "60", "HEAVY_HOLD": "5"}

    def setUp(self):
        super().setUp()
        self.env["HEAVY_TOGETHER"] = "3"

    def line_up(self, a, b):
        """A big job that waits for a, and b, which slipped past it. Another 1 GB would then delay the big one."""
        self.memory(13.5)
        self.start("run", "--mem", "2G", "--independent", "--", *self.work("a", a), session="a")
        self.state(1, "running")
        self.start("run", "--mem", "9G", "--independent", "--", *self.work("big", 0.1), session="big")
        self.state(2, "queued")
        self.start("run", "--mem", "1G", "--independent", "--", *self.work("b", b), session="b")
        self.state(3, "running")  # it slips ahead at first

    def test_a_stream_of_small_jobs_stops_for_a_big_one(self):
        self.env["HEAVY_HOLD"] = "8"  # c is held back from 8 to 16 seconds: room for a busy computer to be late
        self.line_up(12, 14)
        time.sleep(8.5)
        self.start("run", "--mem", "1G", "--independent", "--", *self.work("c", 0.1), session="c")
        self.until(lambda: "#2 has waited long" in (self.job(4) or {}).get("note", ""), "c held back")
        self.until(lambda: "+big" in self.lines(), "the big job")
        self.assertNotIn("+c", self.lines()[:self.lines().index("+big")])

    def test_one_that_delays_nobody_passes_even_then(self):
        self.line_up(25, 25)
        time.sleep(5.5)
        self.assertEqual(self.cli("run", "--mem", "0.2G", "--independent", "--", *self.work("c", 0.1), session="c")[0], 0)
        self.assertNotIn("+big", self.lines())

    def test_one_that_cannot_fit_holds_nobody_up(self):
        self.memory(13)
        self.start("run", "--mem", "25G", "--independent", "--", *self.work("huge", 0.1), session="huge")
        self.state(1, "queued")
        time.sleep(5.5)
        self.assertEqual(self.cli("run", "--mem", "1G", "--independent", "--", *self.work("c", 0.1), session="c")[0], 0)

    def test_it_ends_after_a_while(self):
        self.line_up(25, 25)
        time.sleep(5.5)
        self.start("run", "--mem", "1G", "--independent", "--", *self.work("c", 0.1), session="c")
        self.until(lambda: "#2 has waited long" in (self.job(4) or {}).get("note", ""), "c held back")
        self.until(lambda: "+c" in self.lines(), "c getting its turn", 10)
        self.assertNotIn("+big", self.lines())


class Learning(Base):
    def test_a_high_estimate_comes_down_after_two_runs(self):
        for i, reserved in enumerate([4096, 4096, 2048], 1):
            _, _, err = self.cli("run", "--mem", "4G", "--", "true")
            self.assertEqual(self.job(i)["mem"], reserved)
        self.assertIn("so reserving 2.0 GB, not 4.0 GB", err)

    def test_a_stopped_waiter_is_resumed_not_repeated(self):
        self.start("run", "--", "sleep", "3")
        self.state(1, "running")
        w = self.start("run", "--", *self.work("w", 0.1))
        self.state(2, "queued")
        w.kill()
        w.wait()
        code, _, err = self.cli("run", "--", *self.work("w", 0.1))
        self.assertEqual(code, 3)
        self.assertIn("heavy resume 2", err)
        self.assertIn("heavy resume 2", self.job(2)["note"])
        self.assertEqual(self.cli("resume", "2")[0], 0)
        self.assertEqual(self.lines(), ["+w", "-w"])


class NotIdle(Base):
    knobs = {"HEAVY_PARK": "4", "HEAVY_SETTLE": "1"}

    def test_small_jobs_run_while_a_big_one_cannot(self):
        self.memory(8)
        big = self.start("run", "--mem", "13G", "--", *self.work("big", 0.1))
        self.state(1, "queued")
        begun = time.monotonic()
        small = [self.start("run", "--mem", "1G", "--", *self.work(t, 1), session=t) for t in "ab"]
        for p in small:
            p.communicate(timeout=20)
        self.assertEqual(self.lines()[0][0] + self.lines()[1][0], "+-")  # still one at a time
        self.assertLess(time.monotonic() - begun, 9)
        big.communicate(timeout=20)
        self.assertEqual(big.returncode, 75)  # and it still gets to ask the user

    def test_the_big_one_goes_first_when_room_appears(self):
        self.env["HEAVY_PARK"] = "60"
        self.memory(8)
        self.start("run", "--mem", "13G", "--", *self.work("big", 0.1))
        self.state(1, "queued")
        self.start("run", "--mem", "1G", "--", *self.work("a", 1.5), session="a")
        self.state(2, "running")
        self.start("run", "--mem", "1G", "--", *self.work("b", 0.1), session="b")
        self.state(3, "queued")
        self.memory(20)
        self.until(lambda: len(self.lines()) == 6, "all jobs")
        self.assertEqual([x for x in self.lines() if x[0] == "+"], ["+a", "+big", "+b"])


class Pressure(Base):
    knobs = {"HEAVY_PARK": "1"}

    def test_memory_pressure_blocks(self):
        self.memory(20, level=2)
        self.assertEqual(self.cli("run", "--mem", "1G", "--", "true")[0], 75)


class Exclusive(Base):
    def test_reports_noise(self):
        _, _, err = self.cli("run", "--exclusive", "--", "sleep", "0.5")
        self.assertIn("background CPU averaged", err)

    def test_pressure_marks_run_noisy(self):
        p = self.start("run", "--exclusive", "--", "sleep", "2")
        self.state(1, "running")
        self.memory(20, level=2)
        self.assertIn("NOISY", p.communicate(timeout=30)[1])


class Snapshot(Base):
    def setUp(self):
        super().setUp()
        os.mkdir(self.dir + "/sessions")
        self.env["HEAVY_SESSIONS"] = self.dir + "/sessions"

    def session(self, sid, name, children=1, started=None):
        """A stand-in agent process with programs under it, registered the way Claude Code does it."""
        command = ["bash", "-c", "for ((i=0; i<%d; i++)); do sleep 90 & echo $! >> %s.pids; done; wait" % (children, sid)]
        if COMPILED:
            command = [compiled(), "--do", "children", sid + ".pids", str(children)]
        p = subprocess.Popen(command, cwd=self.dir, env=self.env, **OWN_GROUP)

        def end():
            try:
                end_group(p.pid)
            except OSError:
                pass  # a test ended it
            p.wait()
        self.addCleanup(end)
        with open("%s/sessions/%d.json" % (self.dir, p.pid), "w") as f:
            json.dump({"pid": p.pid, "sessionId": sid, "name": name, "cwd": "/x", "status": "busy",
                       "startedAt": (started or time.time()) * 1000}, f)
        return p

    def snap(self, *args):
        code, out, err = self.cli("snapshot", *args)
        self.assertEqual(code, 0, err)
        return json.loads(out)

    def group(self, snap, sid):
        return next((g for g in snap["groups"] if g["id"] == "session:" + sid), None)

    def test_many_children_belong_to_one_session(self):
        self.session("abc", "Many", children=5)
        self.until(lambda: (self.group(self.snap(), "abc") or {}).get("count") == 6, "five children and the agent")
        g = self.group(self.snap(), "abc")
        self.assertEqual((g["name"], g["kind"], g["skipped_heavy"]), ("Many", "session", False))

    def test_stale_record_with_reused_pid_is_ignored(self):
        self.session("old", "Old", started=time.time() - 9999)
        self.assertIsNone(self.group(self.snap(), "old"))

    def test_detached_process_is_remembered(self):
        p = self.session("det", "Detacher", children=2)
        self.until(lambda: (self.group(self.snap("--record"), "det") or {}).get("count", 0) >= 3, "children seen")
        with open(self.dir + "/det.pids") as f:
            child = int(f.readline())
        p.kill()
        p.wait()
        g = self.group(self.snap("--record"), "det")
        self.assertEqual(g["name"], "Detacher")
        self.assertIn(child, [x["pid"] for x in g["processes"]])

    def test_antigravity_beside_codex(self):
        """A code editor runs both agents, and the Antigravity app is open too. Each keeps its own name."""
        paths = [self.dir + "/" + n for n in ("rider", "antigravity", "codex", "antigravity-app", "language_server")]
        started = []
        # Started by a process that ends at once, so they don't count as part of whoever runs the tests.
        if COMPILED:
            paths = [stand_in(path) for path in paths]
            for args in (paths[:3], paths[3:]):
                subprocess.run([compiled(), "--do", "launch", "pids", args[0], "--do", "programs"] + args[1:], cwd=self.dir, check=True, **OWN_GROUP)
            with open(self.dir + "/pids") as f:
                started = [int(pid) for pid in f]
            for pid in started:
                self.addCleanup(end_group, pid) if WINDOWS else self.addCleanup(subprocess.run, ["pkill", "-9", "-P", str(pid)])
        else:
            self.start_with_c(paths, started)

        def found():
            groups = self.snap()["groups"]
            return {p["name"]: (g["kind"], (g["session"] or {}).get("agent")) for g in groups for p in g["processes"]
                    if p["name"] in ("rider", "antigravity", "codex", "antigravity-app", "language_server")
                    and (p["pid"] in started or g["session"])}
        want = {"rider": ("other", None), "antigravity": ("session", "Antigravity"), "codex": ("session", "Codex"),
                "antigravity-app": ("session", "Antigravity"), "language_server": ("session", "Antigravity")}
        self.until(lambda: found() == want, "each agent under its own name")

    def start_with_c(self, paths, started):
        source = "#include <unistd.h>\nint main(int c, char **v) { for (int i = 1; i < c; i++) if (!fork()) " \
                 "{ execl(v[i], v[i], (char *)0); _exit(1); } sleep(60); }"
        program = self.dir + "/stand-in"
        subprocess.run(["cc", "-x", "c", "-", "-o", program], input=source, text=True, check=True)
        for path in paths:
            shutil.copy(program, path)
        for args in (paths[:3], paths[3:]):
            out = subprocess.run(["sh", "-c", '"$@" >/dev/null 2>&1 & echo $!', "sh"] + args, stdout=subprocess.PIPE,
                                 text=True, start_new_session=True).stdout
            started.append(int(out))
            self.addCleanup(subprocess.run, "pkill -9 -P %d; kill -9 %d" % (started[-1], started[-1]), shell=True,
                            stderr=subprocess.DEVNULL)

    def test_jobs_and_history(self):
        self.session("sub", "Submitter")
        self.start("run", "--name", "demo", "--", "sleep", "30", session="sub")
        self.state(1, "running")
        tagged = lambda s: [p["job"] for p in self.group(s, "sub")["processes"] if p["job"]]
        self.until(lambda: tagged(self.snap()) == [1], "job shown under its session", 10)
        s = self.snap("--record")
        self.assertNotIn("argv", s["active"][0])
        h = json.loads(self.cli("history", "--hours", "1")[1])
        self.assertEqual(len(h["samples"]), 1)
        self.assertGreater(h["samples"][0]["other_mb"], 0)
        self.assertTrue(h["peaks"])


FAKE_SIMCTL = r"""#!/usr/bin/python3
import json, os, sys, time
here, cmd = os.path.dirname(os.path.abspath(__file__)), sys.argv[1]
models = [("A", "iPhone 17 Pro", "iOS-27-2"), ("B", "iPhone 17 Pro", "iOS-26-4"), ("C", "iPhone SE", "iOS-27-2"),
          ("D", "Apple Vision Pro", "xrOS-27-2"), ("E", "My demo iPhone", "iOS-27-2"),
          ("F", "Apple Watch SE 3", "watchOS-27-2")]
flag = lambda u: os.path.join(here, "booted-" + u)
udid = lambda l: "%s0000000-0000-0000-0000-000000000000" % l
if cmd == "list":
    out = {}
    for l, name, rt in models:
        kind = "iPhone-16" if l == "E" else name.replace(" ", "-")
        out.setdefault("com.apple.CoreSimulator.SimRuntime." + rt, []).append(
            {"udid": udid(l), "name": name, "isAvailable": True, "deviceTypeIdentifier": "x.SimDeviceType." + kind,
             "state": "Booted" if os.path.exists(flag(udid(l))) else "Shutdown"})
    kind = {"name": "iPhone 16e", "identifier": "x.iPhone-16e"}
    print(json.dumps({"devices": out, "runtimes": [{"name": "iOS 26.4", "identifier": "x.iOS-26-4", "supportedDeviceTypes": [kind]},
                                                   {"name": "iOS 27.2", "identifier": "x.iOS-27-2", "supportedDeviceTypes": [kind]}]}))
elif cmd == "boot":
    with open(here + "/simlog", "a") as f: f.write("boot %s\n" % sys.argv[2][0])
    time.sleep(0.3)
    open(flag(sys.argv[2]), "w").close()
elif cmd == "shutdown":
    with open(here + "/simlog", "a") as f: f.write("shutdown %s\n" % sys.argv[2][0])
    if os.path.exists(flag(sys.argv[2])): os.remove(flag(sys.argv[2]))
"""


def udid(letter):
    return letter + "0000000-0000-0000-0000-000000000000"


class SimBase(Snapshot):
    """Simulator sharing, with a pretend simctl."""
    def setUp(self):
        super().setUp()
        path = self.dir + "/simctl"
        with open(path, "w") as f:
            f.write(FAKE_SIMCTL)
        os.chmod(path, 0o755)
        if WINDOWS:
            with open(path + ".cmd", "w") as f:
                f.write('@"%s" "%s" %%*\n' % (PYTHON.replace("/", "\\"), path))
            path += ".cmd"
        self.env["HEAVY_SIMCTL"] = path
        for s in ("one", "two", "three"):
            setattr(self, s, self.session(s, s.title()))

    def get(self, session, *args):
        code, out, err = self.cli("sim", "get", *args, session=session)
        return (out.strip()[:1] if code == 0 else code), err

    def done(self, session, letter, *args):
        code, _, err = self.cli("sim", "done", udid(letter), *args, session=session)
        self.assertEqual(code, 0, err)

    def sims(self):
        return {s["udid"][0]: s["state"] for s in json.loads(self.cli("sim", "list", "--json")[1])}

    def simlog(self):
        if not os.path.exists(self.dir + "/simlog"):
            return []
        with open(self.dir + "/simlog") as f:
            return f.read().split("\n")[:-1]


# Inheriting the helpers must not run the Snapshot tests again.
for _name in [n for n in dir(Snapshot) if n.startswith("test_")]:
    setattr(SimBase, _name, None)


class SimSharing(SimBase):
    def test_any_model_reuses_a_free_one(self):
        self.assertEqual(self.get("one")[0], "C")
        self.done("one", "C")
        self.assertEqual(self.get("two")[0], "C")
        self.assertEqual(self.simlog(), ["boot C"])

    def test_with_room_a_second_session_gets_its_own(self):
        first, second = self.get("one")[0], self.get("two")[0]
        self.assertNotEqual(first, second)
        self.assertEqual(self.get("one")[0], first)  # asking again gives the same one

    def test_simultaneous_requests_never_share(self):
        ps = [self.start("sim", "get", session=s) for s in ("one", "two", "three")]
        got = [p.communicate(timeout=60)[0].strip() for p in ps]
        self.assertEqual(len(set(filter(None, got))), len([g for g in got if g]))
        self.assertEqual(sorted(g[0] for g in got if g), ["A", "B", "C"])

    def test_model_and_version_are_respected(self):
        self.assertEqual(self.get("one", "--device", "iPhone 17 Pro", "--os", "26.4")[0], "B")
        self.assertEqual(self.get("two", "--device", "vision pro")[0], "D")
        code, err = self.get("three", "--os", "18")
        self.assertEqual(code, 2)
        self.assertIn("ask the user before downloading", err)
        self.assertEqual(self.get("three", "--device", "My demo iPhone")[0], "E")  # only by its exact name

    def test_missing_model_that_could_be_made(self):
        code, err = self.get("one", "--device", "iphone 16e")
        self.assertEqual(code, 2)
        self.assertIn('simctl create "iPhone 16e" x.iPhone-16e x.iOS-27-2', err)
        self.assertNotIn("download it", err)
        self.assertIn("before downloading", self.get("one", "--device", "iPhone 16e", "--os", "18")[1])

    def test_with_room_nobody_borrows(self):
        self.get("one")
        self.done("one", "C", "--back", "20m")
        self.assertNotEqual(self.get("two")[0], "C")
        self.assertNotIn("Another session", self.get("one")[1])


class SimTight(SimBase):
    knobs = {"HEAVY_PARK": "1.5"}

    def test_full_house_gives_facts_then_waiter_is_served(self):
        self.assertEqual(self.get("one")[0], "C")
        self.memory(5)
        code, err = self.get("two")
        self.assertEqual(code, 6)
        self.assertIn('in use by "One"', err)
        self.assertIn("5.0 GB is available", err)
        w = self.start("sim", "get", "--wait", session="two")
        time.sleep(1)
        self.assertIsNone(w.poll())
        self.done("one", "C")
        self.assertEqual(w.communicate(timeout=30)[0].strip(), udid("C"))

    def test_different_model_replaces_a_finished_one(self):
        self.get("one")
        self.done("one", "C")
        self.memory(5)
        w = self.start("sim", "get", "--device", "vision", "--wait", session="two")
        self.until(lambda: self.simlog()[-1] == "shutdown C", "the finished one closing")
        self.memory(20)
        self.assertEqual(w.communicate(timeout=30)[0].strip(), udid("D"))

    def test_a_watch_needs_less_room(self):
        self.memory(5)
        self.assertEqual(self.get("one")[0], 6)
        self.assertEqual(self.get("one", "--device", "watch")[0], "F")

    def test_your_own_open_one_is_pointed_out(self):
        self.get("one")
        self.done("one", "C", "--back", "20m")
        self.memory(5)
        code, err = self.get("one", "--device", "vision")
        self.assertEqual(code, 6)
        self.assertIn("heavy sim done " + udid("C"), err)

    def test_first_waiter_goes_first(self):
        self.get("one")
        self.memory(5)
        a = self.start("sim", "get", "--wait", session="two")
        self.until(lambda: "waiting" in a.stderr.readline(), "first waiter in line")
        self.assertEqual(self.get("three")[0], 6)
        b = self.start("sim", "get", "--wait", session="three")
        time.sleep(0.6)
        self.done("one", "C")
        self.assertEqual(a.communicate(timeout=30)[0].strip(), udid("C"))
        self.assertIsNone(b.poll())
        self.done("two", "C")
        self.assertEqual(b.communicate(timeout=30)[0].strip(), udid("C"))

    def test_reserved_while_tight_asks_the_user(self):
        self.get("one")
        self.done("one", "C", "--back", "20m", "--reserve")
        self.memory(5)
        code, err = self.get("two", "--wait")
        self.assertEqual(code, 75)
        self.assertIn("NEEDS A DECISION FROM THE USER", err)
        self.assertEqual(self.cli("sim", "done", udid("C"), session="two")[0], 2)  # not theirs
        self.done("two", "C", "--user-said-so")
        self.assertEqual(self.get("two")[0], "C")


class SimMakesWay(SimBase):
    knobs = {"HEAVY_SETTLE": "1", "HEAVY_PARK": "60", "HEAVY_MADE_WAY": "12"}

    def waiting_job(self, gb):
        self.memory(gb)
        self.start("run", "--mem", "4G", "--", *self.work("build", 0.1), session="one")
        self.state(1, "queued")
        for _ in range(8):
            self.sims()  # the app or the helper looks at them regularly
            time.sleep(0.5)

    def test_a_warm_one_closes_for_a_waiting_job(self):
        self.get("one")
        self.done("one", "C", "--back", "20m")
        self.assertEqual(self.sims(), {"C": "away"})
        self.waiting_job(6)  # 1 GB short
        self.assertEqual(self.simlog(), ["boot C", "shutdown C"])
        self.assertIn("a waiting job needs the memory", self.cli("sim", "log")[1])
        code, err = self.get("two")  # there would be room, but the job hasn't started
        self.assertEqual(code, 6)
        self.assertIn("that job goes first", err)
        self.memory(20)
        self.until(lambda: len(self.lines()) == 2, "the job")
        self.assertEqual(self.get("two")[0], "C")

    def test_an_overdue_job_goes_before_a_new_simulator(self):
        self.env["HEAVY_HOLD"] = "4"
        self.memory(9)
        self.start("run", "--mem", "3G", "--", "sleep", "12", session="three")
        self.state(1, "running")
        self.start("run", "--mem", "6G", "--", *self.work("big", 0.1), session="one")
        self.state(2, "queued")
        time.sleep(4.5)
        code, err = self.get("two")
        self.assertEqual(code, 6)
        self.assertIn("#2 has waited long", err)

    def test_a_job_about_to_start_goes_before_a_new_simulator(self):
        self.memory(9)
        self.start("run", "--mem", "1G", "--", "sleep", "2", session="three")
        self.state(1, "running")
        self.start("run", "--mem", "7G", "--", *self.work("big", 0.1), session="one")
        self.state(2, "queued")
        self.until(lambda: self.job(1)["state"] == "done", "the first job")
        code, err = self.get("two")  # 9 GB would do for a simulator, but the job is only 1 GB short
        self.assertEqual(code, 6)
        self.assertIn("#2 is about to start", err)
        time.sleep(12)
        self.assertEqual(self.get("two")[0], "C")  # it can't hold one up for long

    def test_it_stays_if_that_would_not_help_or_it_is_reserved(self):
        self.get("one")
        self.done("one", "C", "--back", "20m")
        self.waiting_job(2)  # 5 GB short
        self.assertEqual(self.simlog(), ["boot C"])
        self.assertEqual(self.get("one")[0], "C")
        self.done("one", "C", "--back", "20m", "--reserve")
        self.memory(6)
        for _ in range(6):
            self.sims()
            time.sleep(0.5)
        self.assertEqual(self.simlog(), ["boot C"])


class SimDeadlock(SimBase):
    knobs = {"HEAVY_PARK": "30", "HEAVY_SETTLE": "1"}

    def test_job_and_simulator(self):
        """One holds the simulator and wants the slot; Two holds the slot and wants the simulator."""
        self.get("one")
        self.memory(9)
        two = self.start("run", "--mem", "1G", "--", HEAVY, "sim", "get", "--device", "iPhone SE", "--wait", session="two")
        self.state(1, "running")
        one = self.start("run", "--mem", "1G", "--", *self.work("build", 0.1), session="one")
        self.assertIn("DEADLOCK", two.communicate(timeout=20)[1])
        self.assertEqual(two.returncode, 7)
        one.communicate(timeout=20)
        self.assertEqual((one.returncode, self.lines()), (0, ["+build", "-build"]))

    def test_two_simulators(self):
        """Each holds the one the other wants. Only the newest request gives up."""
        self.get("one")
        self.assertEqual(self.get("two", "--device", "vision")[0], "D")
        self.memory(5)
        a = self.start("sim", "get", "--device", "vision", "--wait", session="one")
        self.until(lambda: "waiting" in a.stderr.readline(), "first in line")
        b = self.start("sim", "get", "--device", "iPhone SE", "--wait", session="two")
        self.assertIn("DEADLOCK", b.communicate(timeout=20)[1])
        self.assertIsNone(a.poll())
        self.done("two", "D")
        self.assertEqual(a.communicate(timeout=20)[0].strip(), udid("D"))

    def test_ordinary_waiting_is_not_a_deadlock(self):
        self.get("one")
        self.memory(5)
        w = self.start("sim", "get", "--wait", session="two")
        time.sleep(3)
        self.assertIsNone(w.poll())
        self.done("one", "C")
        self.assertEqual(w.communicate(timeout=20)[0].strip(), udid("C"))


class SimInJob(SimBase):
    knobs = {"HEAVY_PARK": "1.5"}

    def test_job_does_not_hold_the_slot_for_ever(self):
        self.get("one")
        self.memory(9)
        code, _, err = self.cli("run", "--mem", "1G", "--", HEAVY, "sim", "get", "--device", "iPhone SE", "--wait", session="two")
        self.assertEqual(code, 6)
        self.assertIn("keeps everyone else waiting", err)


class SimNotes(SimBase):
    knobs = {"HEAVY_SIM_SPEED": "0.005"}  # unused ones close after 3 s, not 10 min

    def test_lent_out_then_goes_back(self):
        self.get("one")
        self.done("one", "C", "--back", "20m")
        self.memory(5)
        got, err = self.get("two")
        self.assertEqual(got, "C")
        self.assertIn('belongs to "One"', err)
        self.done("two", "C", "--back", "20m")  # a borrower can't hold on to it
        self.assertEqual(self.sims(), {"C": "away"})
        got, err = self.get("one")
        self.assertEqual(got, "C")
        self.assertIn("Another session used it", err)

    def test_expired_note_and_idle_close(self):
        self.get("one")
        self.done("one", "C", "--back", "0.1m")
        self.assertEqual(self.sims(), {"C": "away"})
        self.until(lambda: self.sims() == {}, "closing after the note ran out")
        self.assertEqual(self.simlog(), ["boot C", "shutdown C"])
        self.assertIn("didn't come back in time", self.cli("sim", "log")[1])

    def test_closes_by_itself_with_nothing_else_running(self):
        self.get("one")
        self.done("one", "C")
        self.until(lambda: self.simlog() == ["boot C", "shutdown C"], "the helper closing it", 15)

    def test_session_that_ends_frees_its_simulator(self):
        self.get("one")
        end_group(self.one.pid)
        self.one.wait()
        self.assertEqual(self.get("two")[0], "C")
        self.assertEqual(self.simlog(), ["boot C"])

    def test_the_users_own_simulator_is_left_alone(self):
        open(self.dir + "/booted-" + udid("A"), "w").close()
        self.assertEqual(self.get("one", "--device", "iPhone 17 Pro", "--os", "27.2")[0], 6)
        self.get("one")
        self.assertEqual(self.cli("sim", "keep", udid("C"))[0], 0)
        time.sleep(3.5)
        self.assertEqual(self.sims(), {"A": "user", "C": "user"})
        self.assertNotIn("shutdown", " ".join(self.simlog()))


class SimHook(SimBase):
    def ask(self, session, tool, **given):
        p = subprocess.run(HOOK, input=json.dumps({"tool_name": tool, "session_id": session, "tool_input": given}).encode(),
                           env=self.env, stdout=subprocess.PIPE)
        return json.loads(p.stdout)["hookSpecificOutput"]["permissionDecisionReason"] if p.stdout else None

    def test_commands(self):
        self.assertEqual(self.get("one")[0], "C")
        bash = lambda s, c: self.ask(s, "Bash", command=c)
        for c in ["xcrun simctl boot " + udid("A"), "open -a Simulator", "xcrun simctl shutdown all",
                  "xcrun simctl erase all", "cd x; xcrun simctl shutdown " + udid("C"), "heavy sim get --wait"]:
            self.assertIsNotNone(bash("one", c), c)
        for c in ["xcrun simctl list", "xcrun simctl install %s a.app" % udid("C"), "xcrun simctl io booted screenshot x",
                  "heavy sim get", "open -a Simulator --args -CurrentDeviceUDID " + udid("C"), "open README.md"]:
            self.assertIsNone(bash("one", c), c)
        for c in ["xcrun simctl install %s a.app" % udid("C"), "xcrun simctl io booted screenshot x"]:
            self.assertIsNotNone(bash("two", c), c)
        self.assertIsNone(bash("two", "heavy sim done " + udid("C")))  # heavy itself says whose it is

    def test_simulator_tool(self):
        tool = "mcp__Claude_Code_iOS_Simulator__control"
        self.assertIn("heavy sim get", self.ask("one", tool, action="attach"))
        self.assertEqual(self.get("one")[0], "C")
        self.assertIsNone(self.ask("one", tool, action="attach", device=udid("C")))
        self.assertIsNone(self.ask("one", tool, action="tap", x=1, y=1))
        self.assertIn("another session", self.ask("two", tool, action="screenshot", device=udid("C")))


FAKE_EMULATOR = r"""#!/bin/bash
sdk="$(cd "$(dirname "$0")/.." && pwd -P)"
echo "emulator $*" >> "$sdk/log"
if [ -e "$sdk/fail" ]; then
  echo "INFO    | starting"; echo "ERROR   | Not enough space to create userdata partition"; exit 1
fi
exec "$sdk/emulator/qemu-system-fake" "$@"
"""
FAKE_QEMU = r"""#!/bin/bash
sdk="$(cd "$(dirname "$0")/.." && pwd -P)"
port=5554
while [ $# -gt 0 ]; do [ "$1" = -port ] && port=$2; shift; done
me="$sdk/run/emulator-$port"
rm -f "$me.off"
sleep 0.3
echo $$ > "$me"
while [ -d "$sdk" ] && [ ! -e "$me.off" ]; do sleep 0.1; done
rm -f "$me" "$me.off"
"""
FAKE_ADB = r"""#!/bin/bash
sdk="$(cd "$(dirname "$0")/.." && pwd -P)"
echo "adb $*" >> "$sdk/log"
[ "$1" = -s ] && [ -e "$sdk/run/$2" ] && kill -0 "$(cat "$sdk/run/$2")" 2>/dev/null || { echo "error: device not found" >&2; exit 1; }
case "$3 $4 $5" in
  "shell getprop sys.boot_completed") [ -e "$sdk/never-ready" ] || echo 1 ;;
  "shell reboot -p") [ -e "$sdk/ignore-poweroff" ] || touch "$sdk/run/$2.off" ;;
esac
"""


class AndroidBase(SimBase):
    """Emulator sharing, with a pretend SDK and pretend devices. Real ones are never looked at."""
    avds = ("Pixel_9", "Small_Phone", "Pixel_Tablet", "Wear_Round")
    #        model, API level, kind of image, width, height, density, memory
    shapes = {"Pixel_9": ("pixel_9", 35, "google_apis_playstore", 1080, 2424, 420, "1536M"),
              "Small_Phone": ("small_phone", 34, "google_apis", 720, 1280, 320, "2G"),
              "Pixel_Tablet": ("pixel_tablet", 34, "google_apis", 2560, 1600, 320, "2048"),
              "Wear_Round": ("wearos_large_round", 33, "android-wear", 454, 454, 320, "512M"),
              "Big_Phone": ("pixel_8_pro", 33, "google_apis", 1344, 2992, 480, "6G")}

    def setUp(self):
        super().setUp()
        for name in ("ANDROID_HOME", "ANDROID_SDK_ROOT", "ANDROID_SERIAL", "ANDROID_USER_HOME"):
            self.env.pop(name, None)
        self.sdk = self.dir + "/sdk"
        self.env.update(HEAVY_ANDROID=self.sdk, ANDROID_AVD_HOME=self.dir + "/avd")
        self.addCleanup(self.kill_emulators)
        for folder in ("sdk/emulator", "sdk/platform-tools", "sdk/run", "avd"):
            os.makedirs(self.dir + "/" + folder)
        for path, text in (("emulator/emulator", FAKE_EMULATOR), ("emulator/qemu-system-fake", FAKE_QEMU), ("platform-tools/adb", FAKE_ADB)):
            if COMPILED:
                stand_in(self.sdk + "/" + path, {FAKE_EMULATOR: "emulator", FAKE_QEMU: "qemu", FAKE_ADB: "adb"}[text])
                continue
            with open(self.sdk + "/" + path, "w") as f:
                f.write(text)
            os.chmod(self.sdk + "/" + path, 0o755)
        for name in self.avds:
            self.add_avd(name, *self.shapes[name])

    def tearDown(self):
        self.kill_emulators()
        super().tearDown()

    def add_avd(self, name, model, api, tag, width, height, density, ram):
        folder = "%s/avd/%s.avd" % (self.dir, name)
        os.mkdir(folder)
        with open("%s/avd/%s.ini" % (self.dir, name), "w") as f:
            f.write("avd.ini.encoding=UTF-8\npath=%s\ntarget=android-%d\n" % (folder, api))
        with open(folder + "/config.ini", "w") as f:
            f.write("hw.device.name=%s\nhw.lcd.width=%d\nhw.lcd.height=%d\nhw.lcd.density=%d\nhw.ramSize=%s\ntag.id=%s\n"
                    "image.sysdir.1=system-images/android-%d/%s/arm64-v8a/\n" % (model, width, height, density, ram, tag, api, tag))

    def emulators(self):
        """Name -> pid of this test's pretend emulators."""
        its = re.compile(r'%s/emulator/qemu-system-fake(?:\.exe"?)? .*?-avd (\S+)' % re.escape(self.sdk))
        found = ((its.search(slashes(line)), pid) for pid, (_, line, _) in programs().items())
        return {m.group(1): pid for m, pid in found if m}

    def kill_emulators(self):
        for _ in range(3):  # one may just be starting
            for pid in self.emulators().values():
                kill(pid)
            time.sleep(0.05)

    def user_opens(self, name):
        p = subprocess.Popen([self.sdk + "/emulator/emulator" + EXE, "-avd", name, "-port", "5554"], env=self.env,
                             stdout=subprocess.DEVNULL, **OWN_GROUP)
        self.addCleanup(lambda: (p.poll() is None and p.kill(), p.wait()))
        self.until(lambda: os.path.exists(self.sdk + "/run/emulator-5554"), "the user's emulator opening")

    def droid(self, session, *args):
        """The serial, or the exit code if there is none, and what Heavy said."""
        code, out, err = self.cli("sim", "get", *(args if "--device" in args else ("--device", "android") + args), session=session)
        return (out.strip() if code == 0 else code), err

    def finish(self, session, which, *args):
        code, _, err = self.cli("sim", "done", which, *args, session=session)
        self.assertEqual(code, 0, err)
        return err

    def listed(self):
        return {s["name"]: s for s in json.loads(self.cli("sim", "list", "--json")[1])}

    def states(self):
        return {name: s["state"] for name, s in self.listed().items()}

    def sdklog(self, word=""):
        if not os.path.exists(self.sdk + "/log"):
            return []
        with open(self.sdk + "/log") as f:
            return [line for line in f.read().splitlines() if word in line]

    def opened(self):
        return [line.split()[2] for line in self.sdklog("emulator -avd")]


class AndroidSharing(AndroidBase):
    def test_a_free_one_is_reused(self):
        serial, err = self.droid("one")
        self.assertRegex(str(serial), r"^emulator-55\d\d$", err)
        self.assertIn("ANDROID_SERIAL=" + serial, err)
        self.finish("one", serial)
        again, err = self.droid("two")
        self.assertEqual(again, serial, err)
        self.assertEqual(self.opened(), ["Pixel_9"])
        for flag in ("-no-window", "-no-snapshot", "-port " + serial[-4:]):
            self.assertIn(flag, self.sdklog("emulator -avd")[0])

    def test_with_room_a_second_session_gets_its_own(self):
        first, second = self.droid("one")[0], self.droid("two")[0]
        self.assertEqual(self.opened(), ["Pixel_9", "Small_Phone"])
        self.assertEqual(len({first, second}), 2)
        self.assertEqual(self.droid("one")[0], first)  # asking again gives the same one
        self.assertEqual({n: (s["serial"], s["session"]) for n, s in self.listed().items()},
                         {"Pixel_9": (first, "one"), "Small_Phone": (second, "two")})

    def test_simultaneous_requests_never_share(self):
        ps = [self.start("sim", "get", "--device", "android", session=s) for s in ("one", "two", "three")]
        got = [p.communicate(timeout=60) for p in ps]
        self.assertEqual([p.returncode for p in ps], [0, 0, 0], got)
        self.assertEqual(len({out for out, _ in got}), 3, got)
        self.assertEqual(sorted(self.opened()), ["Pixel_9", "Pixel_Tablet", "Small_Phone"])

    def test_done_by_serial_and_by_name(self):
        serial = self.droid("one")[0]
        code, _, err = self.cli("sim", "done", serial, session="two")
        self.assertEqual(code, 2)
        self.assertIn("isn't yours", err)
        self.finish("one", serial)
        self.assertEqual(self.states(), {"Pixel_9": "done"})
        self.assertEqual(self.droid("one")[0], serial)
        self.finish("one", "pixel_9", "--back", "20m")
        self.assertEqual(self.states(), {"Pixel_9": "away"})
        self.assertEqual(self.droid("one", "--device", "Pixel_9")[0], serial)
        self.finish("one", "Pixel_9", "--close")
        self.until(lambda: not self.emulators(), "it closing")
        self.assertEqual(self.sdklog("reboot -p"), ["adb -s %s shell reboot -p" % serial])

    def test_devices_in_the_usual_folder(self):
        os.mkdir(self.dir + "/.android")
        os.rename(self.dir + "/avd", self.dir + "/.android/avd")
        for name in self.avds:  # they say where they are in full
            path = "%s/.android/avd/%s.ini" % (self.dir, name)
            with open(path) as f:
                text = f.read()
            with open(path, "w") as f:
                f.write(text.replace(self.dir + "/avd", self.dir + "/.android/avd"))
        del self.env["ANDROID_AVD_HOME"]
        self.home_at(self.dir)
        self.assertRegex(str(self.droid("one")[0]), "^emulator-")


class AndroidMatching(AndroidBase):
    def pick(self, *args):
        """Which device a request gets. It is closed again at once."""
        serial, err = self.droid("one", *args)
        self.assertRegex(str(serial), "^emulator-", "%s: %s" % (args, err))
        name = next(n for n, s in self.listed().items() if s["serial"] == serial)
        self.finish("one", serial, "--close")
        self.until(lambda: not self.emulators() and not self.states(), "%s closing" % name)
        return name

    def test_model_shape_and_version(self):
        for args, name in [(("--device", "android"), "Pixel_9"), (("--device", "android tablet"), "Pixel_Tablet"),
                           (("--device", "android watch"), "Wear_Round"), (("--device", "Pixel 9"), "Pixel_9"),
                           (("--device", "small_phone"), "Small_Phone"), (("--os", "15"), "Pixel_9"), (("--os", "35"), "Pixel_9"),
                           (("--os", "14"), "Small_Phone"), (("--device", "android tablet", "--os", "34"), "Pixel_Tablet")]:
            self.assertEqual(self.pick(*args), name, args)


class AndroidChoices(AndroidBase):
    def test_no_match_says_what_there_is(self):
        for args in [("--device", "android tv"), ("--os", "11"), ("--device", "Pixel 9", "--os", "34"), ("--os", "33")]:
            code, err = self.droid("one", *args)  # the only one with 33 is the watch
            self.assertEqual(code, 2, (args, err))
            self.assertIn("Pixel_9 (pixel 9, Android 15 (API 35))", err)
            self.assertIn("ask the user before downloading", err)
        self.assertEqual(self.opened(), [])

    def test_plain_android_never_gives_a_watch(self):
        for s in ("one", "two", "three"):
            self.assertRegex(str(self.droid(s)[0]), "^emulator-")
        code, err = self.droid("one", "--another")
        self.assertEqual(code, 6, err)
        self.assertNotIn("Wear_Round", self.opened())


class AndroidTight(AndroidBase):
    knobs = {"HEAVY_PARK": "1.5"}
    avds = ("Pixel_9",)

    def test_only_one_and_it_is_in_use(self):
        os.makedirs(self.sdk + "/system-images/android-35/google_apis/arm64-v8a")
        serial = self.droid("one")[0]
        code, err = self.droid("two")
        self.assertEqual(code, 6, err)
        self.assertIn('Pixel_9 (Android 15 (API 35)): in use by "One"', err)
        self.assertIn('avdmanager create avd -n <name> -k "system-images;android-35;google_apis;arm64-v8a"', err)
        self.assertIn("ask them first", err)
        w = self.start("sim", "get", "--device", "android", "--wait", session="two")
        time.sleep(1)
        self.assertIsNone(w.poll())
        self.finish("one", serial)
        self.assertEqual(w.communicate(timeout=30)[0].strip(), serial)
        self.assertEqual(self.listed()["Pixel_9"]["session"], "two")

    def test_a_phone_is_not_made_from_a_watch_image(self):
        for image in ("android-35/google_apis", "android-36/android-wear"):
            os.makedirs("%s/system-images/%s/arm64-v8a" % (self.sdk, image))
        self.droid("one")
        self.assertIn('"system-images;android-35;google_apis;arm64-v8a"', self.droid("two")[1])

    def test_simultaneous_requests_for_the_only_one(self):
        ps = [self.start("sim", "get", "--device", "android", session=s) for s in ("one", "two", "three")]
        for p in ps:
            p.communicate(timeout=60)
        self.assertEqual(sorted(p.returncode for p in ps), [0, 6, 6])
        self.assertEqual(self.opened(), ["Pixel_9"])


class AndroidRoom(AndroidBase):
    avds = ("Pixel_9",)

    def test_memory_follows_the_devices_own_setting(self):
        self.add_avd("Big_Phone", *self.shapes["Big_Phone"])
        self.memory(6)  # 3.5 GB and the 3 GB margin don't fit
        code, err = self.droid("one")
        self.assertEqual(code, 6)
        self.assertIn("opening another needs 3.5 GB", err)
        self.memory(9)
        code, err = self.droid("one", "--device", "Pixel 8 Pro")
        self.assertEqual(code, 6)
        self.assertIn("opening another needs 7.0 GB", err)
        self.memory(13)
        self.assertRegex(str(self.droid("one", "--device", "Pixel 8 Pro")[0]), "^emulator-")
        code, err = self.droid("two")  # it hasn't used its 7 GB yet
        self.assertEqual(code, 6)
        self.assertIn("7.0 GB of it already promised", err)
        self.memory(14)
        self.assertRegex(str(self.droid("two")[0]), "^emulator-")

    def test_room_for_the_one_that_would_open(self):
        self.add_avd("Big_Phone", *self.shapes["Big_Phone"])
        self.droid("one")  # the first choice, and small
        self.memory(12)
        code, err = self.droid("two")
        self.assertEqual(code, 6, err)
        self.assertIn("opening another needs 7.0 GB", err)
        self.assertEqual(self.opened(), ["Pixel_9"])

    def test_a_finished_one_is_closed_to_make_room(self):
        self.add_avd("Pixel_Tablet", *self.shapes["Pixel_Tablet"])
        serial = self.droid("one")[0]
        self.finish("one", serial)
        self.memory(5)
        w = self.start("sim", "get", "--device", "android tablet", "--wait", session="two")
        self.until(lambda: self.sdklog("reboot -p") and not self.emulators(), "the finished one closing")
        self.memory(20)
        self.assertRegex(w.communicate(timeout=30)[0], "^emulator-")
        self.assertEqual(self.opened(), ["Pixel_9", "Pixel_Tablet"])


class AndroidNotes(AndroidBase):
    knobs = {"HEAVY_SIM_SPEED": "0.005"}  # unused ones close after 3 s, not 10 min

    def test_idle_one_is_powered_off(self):
        serial = self.droid("one")[0]
        self.finish("one", serial)
        self.until(lambda: not self.emulators(), "the helper closing it", 15)
        self.assertEqual(self.sdklog("reboot -p"), ["adb -s %s shell reboot -p" % serial])
        self.until(lambda: self.states() == {}, "its note going away")
        self.assertIn("closed: nobody used it", self.cli("sim", "log")[1])

    def test_one_that_ignores_the_power_off_is_stopped(self):
        open(self.sdk + "/ignore-poweroff", "w").close()
        self.finish("one", self.droid("one")[0], "--close")
        time.sleep(2)  # the helper looks several times
        self.assertEqual((self.states(), list(self.emulators())), ({"Pixel_9": "closing"}, ["Pixel_9"]))
        self.assertEqual(len(self.sdklog("reboot -p")), 1)
        db = sqlite3.connect(self.dir + "/h/queue.db", timeout=30)
        with db:
            db.execute("UPDATE droids SET since=since-61")  # a minute later
        db.close()
        self.until(lambda: not self.emulators(), "it being stopped")
        self.until(lambda: self.states() == {}, "its note going away")

    def test_the_users_own_emulator_is_left_alone(self):
        self.user_opens("Pixel_9")
        code, err = self.droid("one", "--device", "Pixel 9")
        self.assertEqual(code, 6, err)
        self.assertIn("opened by the user or outside Heavy", err)
        serial = self.droid("one")[0]
        self.assertEqual(self.opened(), ["Pixel_9", "Small_Phone"])
        self.assertEqual(self.cli("sim", "keep", serial)[0], 0)
        self.assertEqual(self.cli("sim", "done", "emulator-5554", "--close", session="one")[0], 2)
        time.sleep(3.5)
        self.assertEqual(self.states(), {"Pixel_9": "user", "Small_Phone": "user"})
        self.assertEqual(sorted(self.emulators()), ["Pixel_9", "Small_Phone"])
        self.assertEqual(self.sdklog("reboot -p"), [])


class AndroidSessions(AndroidBase):
    def test_session_that_ends_frees_its_emulator(self):
        serial = self.droid("one")[0]
        end_group(self.one.pid)
        self.one.wait()
        self.assertEqual(self.droid("two")[0], serial)
        self.assertEqual(self.opened(), ["Pixel_9"])

    def test_one_closed_outside_heavy_is_opened_again(self):
        self.droid("one")
        kill(self.emulators()["Pixel_9"])
        self.until(lambda: not self.emulators(), "it ending")
        self.assertRegex(str(self.droid("one")[0]), "^emulator-")
        self.assertEqual(self.opened(), ["Pixel_9", "Pixel_9"])

    def test_killed_while_opening(self):
        open(self.sdk + "/never-ready", "w").close()
        p = self.start("sim", "get", "--device", "Pixel 9", session="one")
        self.until(self.emulators, "it opening")
        p.kill()
        p.wait()
        code, err = self.droid("two", "--device", "Pixel 9")
        self.assertEqual(code, 6, err)
        self.assertIn('starting up for "One"', err)
        end_group(self.one.pid)
        self.one.wait()
        two = self.start("sim", "get", "--device", "Pixel 9", session="two")
        time.sleep(1.5)
        self.assertIsNone(two.poll())  # Android inside it hasn't finished starting
        os.remove(self.sdk + "/never-ready")
        out, err = two.communicate(timeout=30)
        self.assertRegex(out, "^emulator-", err)
        self.assertEqual(self.opened(), ["Pixel_9"])
        self.assertEqual(self.listed()["Pixel_9"]["session"], "two")

    def test_opened_again_by_the_user(self):
        serial = self.droid("one")[0]
        kill(self.emulators()["Pixel_9"])
        self.until(lambda: not self.emulators(), "it ending")
        self.user_opens("Pixel_9")
        for s in ("one", "two"):
            code, err = self.droid(s, "--device", "Pixel 9")
            self.assertEqual(code, 6, err)
            self.assertIn("opened by the user or outside Heavy", err)
        self.assertEqual(self.cli("sim", "done", serial, "--close", session="one")[0], 2)
        self.assertEqual((self.states(), self.sdklog("reboot -p")), ({"Pixel_9": "user"}, []))
        self.assertIn("Pixel_9", self.emulators())

    def test_shown_under_its_session(self):
        self.droid("one")
        self.assertIn(self.emulators()["Pixel_9"], [p["pid"] for p in self.group(self.snap(), "one")["processes"]])


class AndroidTrouble(AndroidBase):
    def test_failed_start(self):
        open(self.sdk + "/fail", "w").close()
        code, err = self.droid("one")
        self.assertEqual(code, 1)
        self.assertIn("Pixel_9 didn't start: Not enough space to create userdata partition", err)
        self.assertEqual(self.states(), {})
        os.remove(self.sdk + "/fail")
        self.assertRegex(str(self.droid("two")[0]), "^emulator-")

    def test_not_from_inside_a_job(self):
        ask = ["run", "--mem", "1G", "--", HEAVY, "sim", "get", "--device", "android"]
        code, out, err = self.cli(*ask, session="one")
        self.assertEqual(code, 2, err)
        self.assertIn("can't be opened from inside a Heavy job", out + err)
        self.assertEqual((self.opened(), self.states()), ([], {}))
        serial = self.droid("one")[0]  # one that is open already is fine
        code, out, err = self.cli(*ask, session="one")
        self.assertEqual((code, out.strip().split("\n")[-1]), (0, serial), err)

    def test_no_sdk(self):
        del self.env["HEAVY_ANDROID"]
        code, err = self.droid("one")
        self.assertEqual(code, 2)
        self.assertIn("Android's emulator isn't installed here", err)
        self.assertIn("Ask the user before installing", err)
        self.assertIn("Android's emulator isn't installed here", self.droid("one", "--device", "Pixel 9")[1])
        self.assertEqual(self.get("one")[0], "C")  # Apple's still work

    def test_a_session_with_other_folders_keeps_the_notes(self):
        """ANDROID_AVD_HOME may be set in one session's shell and not in another's, or in the app's."""
        serial = self.droid("one")[0]
        usual = self.env["ANDROID_AVD_HOME"]
        self.env["ANDROID_AVD_HOME"] = self.dir + "/elsewhere"
        self.assertEqual(self.states(), {"Pixel_9": "in_use"})
        self.snap()
        self.env["ANDROID_AVD_HOME"] = usual
        self.assertEqual(self.states(), {"Pixel_9": "in_use"})
        self.assertEqual(self.droid("one")[0], serial)
        self.assertEqual(self.opened(), ["Pixel_9"])

    def test_notes_from_an_older_heavy(self):
        os.mkdir(self.dir + "/h")
        db = sqlite3.connect(self.dir + "/h/queue.db")
        with db:
            db.execute("CREATE TABLE sims(udid TEXT PRIMARY KEY, name TEXT, os TEXT, opened INT, state TEXT, session TEXT, agent INT, "
                       "agent_start TEXT, since REAL, until REAL, shared INT DEFAULT 1, booted_at REAL, back_session TEXT, back_until REAL)")
            db.execute("INSERT INTO sims VALUES(?,'iPhone SE','iOS 27.2',1,'done','old',0,'',?,NULL,1,?,NULL,NULL)",
                       (udid("C"), time.time() - 5, time.time() - 99))
        db.close()
        open(self.dir + "/booted-" + udid("C"), "w").close()
        ps = [self.start("sim", "get", "--device", "android", session=s) for s in ("one", "two")]  # both upgrade it
        got = [p.communicate(timeout=60) for p in ps]
        self.assertEqual([p.returncode for p in ps], [0, 0], got)
        self.assertEqual(self.states(), {"iPhone SE": "done", "Pixel_9": "in_use", "Small_Phone": "in_use"})
        self.assertEqual(self.get("three")[0], "C")
        self.assertEqual(self.simlog(), [])
        db = sqlite3.connect(self.dir + "/h/queue.db")
        rows, columns = db.execute("SELECT name FROM sims").fetchall(), db.execute("PRAGMA table_info(sims)").fetchall()
        db.close()
        self.assertEqual((rows, len(columns)), ([("iPhone SE",)], 14))  # the older one may still be in use beside this one


class AndroidBesideApple(AndroidBase):
    def test_each_gets_its_own_kind(self):
        self.assertEqual(self.get("one", "--device", "iPhone")[0], "C")
        self.assertEqual(self.opened(), [])
        serial = self.droid("one")[0]
        self.assertRegex(str(serial), "^emulator-")
        self.assertEqual(self.states(), {"iPhone SE": "in_use", "Pixel_9": "in_use"})
        self.done("one", "C")
        self.finish("one", serial)
        self.assertEqual(self.droid("two")[0], serial)  # a free one of the other kind doesn't count
        self.assertEqual(self.get("two", "--device", "iPhone")[0], "C")
        self.assertEqual(self.get("three", "--device", "watch")[0], "F")
        self.assertEqual((self.simlog(), self.opened()), (["boot C", "boot F"], ["Pixel_9"]))

    def test_a_full_house_does_not_offer_the_other_kind(self):
        self.finish("one", self.droid("one")[0], "--back", "20m")
        self.memory(5)
        code, err = self.get("two", "--device", "iPhone")
        self.assertEqual(code, 6, err)
        self.assertNotIn("Pixel_9", err)
        self.memory(20)
        self.assertEqual(self.get("two", "--device", "iPhone")[0], "C")
        self.done("two", "C", "--back", "20m")
        self.memory(5)
        code, err = self.droid("three", "--device", "android tablet")
        self.assertEqual(code, 6, err)
        self.assertNotIn("iPhone", err)


class AndroidHook(AndroidBase):
    ask = SimHook.ask

    def bash(self, session, command):
        return self.ask(session, "Bash", command=command, run_in_background=True)

    def blocked(self, session, why, *commands):
        for c in commands:
            self.assertIn(why, self.bash(session, c) or "(allowed)", c)

    def allowed(self, session, *commands):
        for c in commands:
            self.assertIsNone(self.bash(session, c), c)

    def test_opening_and_closing(self):
        self.blocked("one", "heavy sim get --device Pixel_9", "emulator -avd Pixel_9", "nohup emulator @Pixel_9 -no-window &",
                     self.sdk + "/emulator/emulator -avd Pixel_9 -port 5554", "cd x && bash -c 'emulator -avd Pixel_9'")
        self.blocked("one", "heavy sim done <serial>", "adb emu kill", "adb -s emulator-5554 emu kill", "adb -s emulator-5554 shell reboot -p")
        self.blocked("one", "ask the user before stopping it", "adb kill-server", "adb kill-server; adb start-server")
        self.blocked("one", "heavy sim done <serial>", "adb -s emulator-5554 shell 'reboot -p'")
        self.blocked("one", "heavy sim get --device android", "flutter emulators --launch x")
        self.blocked("one", "every session's emulator", "pkill qemu-system-aarch64", "pkill -f qemu-system", "killall emulator")
        self.allowed("one", "adb -d reboot -p", "flutter emulators", "pkill node")
        self.allowed("one", "emulator -list-avds", "heavy run --mem 4G --stays-open -- emulator -avd Pixel_9", "adb devices",
                     "git commit -m 'adb kill-server; adb emu kill'", "adb start-server")

    def test_closing_through_a_job(self):
        self.blocked("one", "heavy sim done <serial>", "heavy run -- bash -c 'sleep 1; adb emu kill'", "heavy run -- adb emu kill")
        self.blocked("one", "ask the user before stopping it", "heavy run --mem 1G -- bash -c 'adb kill-server'")

    def test_apples_simulators_are_not_affected(self):
        self.droid("one")
        self.assertEqual(self.get("two")[0], "C")
        self.allowed("two", "xcrun simctl io booted screenshot x", "xcrun simctl install %s builds/Pixel_9/a.app" % udid("C"),
                     "ls ~/.android/avd/Pixel_9.avd")

    def test_another_sessions_emulator(self):
        unclear = ["adb install a.apk", "adb install -t a.apk", "adb logcat -d", "adb -P 5038 shell ls", "adb -e install a.apk", "adb shell pm list packages", "cd x && %s/platform-tools/adb install a.apk" % self.sdk,
                   "heavy run --mem 4G -- ./gradlew connectedAndroidTest", "heavy run -- ./gradlew :app:installDebug",
                   "heavy run --mem 4G -- bash -c 'cd app && ./gradlew connectedDebugAndroidTest'",
                   "heavy run -- bash -c 'adb install a.apk'"]
        self.allowed("two", *unclear)  # nobody has one
        mine = self.droid("one")[0]
        self.allowed("one", *unclear)  # nobody else has one
        self.blocked("two", "doesn't say which Android device", *unclear)
        self.assertIsNotNone(self.bash("two", "./gradlew connectedAndroidTest"))  # needs Heavy as well
        self.blocked("two", "to another session", "adb -s %s install a.apk" % mine, "ANDROID_SERIAL=%s adb install a.apk" % mine,
                     "heavy run -- bash -c 'adb -s %s shell ls'" % mine,
                     "ANDROID_SERIAL=%s heavy run -- ./gradlew connectedAndroidTest" % mine)
        self.allowed("two", "adb devices", "adb -d install a.apk", "heavy sim done " + mine, "heavy sim get --device " + mine,
                     "heavy run -- ./gradlew assembleDebug", "adb version", "ls")
        self.allowed("two", "cat ~/.heavy/%s.log" % mine, "grep %s notes.txt" % mine, "git commit -m 'try %s'" % mine)
        own = self.droid("two")[0]
        self.allowed("two", "adb -s %s install a.apk" % own, "ANDROID_SERIAL=%s adb install a.apk" % own,
                     "ANDROID_SERIAL=%s heavy run -- ./gradlew connectedAndroidTest" % own,
                     "heavy run -- bash -c 'ANDROID_SERIAL=%s ./gradlew connectedAndroidTest'" % own,
                     "heavy run -- bash -c 'adb -s %s shell ls'" % own)
        self.blocked("two", "doesn't say which Android device", "adb install a.apk")
        self.blocked("one", "to another session", "adb -s %s install a.apk" % own)
        self.finish("one", mine, "--back", "20m")
        self.blocked("two", "to another session", "adb -s %s install a.apk" % mine)  # its app is still on it


class WindowsInstall(Base):
    """What installing on Windows adds, in a pretend home folder with a space in its name."""
    windows = unittest.skipUnless(sys.platform == "win32", "only on Windows")

    def setUp(self):
        super().setUp()
        self.home = os.path.join(self.dir, "Ann Lee")
        self.env.update(HOME=self.home, USERPROFILE=self.home, TEMP=self.dir, TMP=self.dir)
        for name in ["CLAUDE_CONFIG_DIR", "CODEX_HOME", "COPILOT_HOME", "OPENCODE_CONFIG_DIR"]:
            self.env.pop(name, None)
        for folder in [".claude", ".codex", ".copilot", ".cursor", ".gemini/config"]:
            os.makedirs(os.path.join(self.home, folder))
        self.bin = os.path.join(self.home, ".local", "bin")
        self.command = os.path.join(self.bin, "heavy.exe")

    def bytes(self, name, new=None):
        path = os.path.join(self.home, name)
        if new is not None:
            with open(path, "wb") as f:
                f.write(new)
        with open(path, "rb") as f:
            return f.read()

    def test_line_endings_and_byte_mark_stay(self):
        mark = b"\xef\xbb\xbf"
        rules = mark + b"# Mine\r\n\r\nBe brief.\r\n\r\n"
        settings = mark + b'{\r\n  "zeta": "a",\r\n  "alpha": 1\r\n}\r\n'
        self.bytes(".claude/CLAUDE.md", rules)
        self.bytes(".claude/settings.json", settings)
        self.assertEqual(self.cli("install")[0], 0)
        now = self.bytes(".claude/CLAUDE.md"), self.bytes(".claude/settings.json")
        self.assertTrue(now[0].startswith(rules))
        for text in now:
            self.assertIn(b"heavy", text)
            self.assertEqual(text.count(mark), 1)
            self.assertEqual(text.count(b"\n"), text.count(b"\r\n"))
        self.cli("install")
        self.assertEqual((self.bytes(".claude/CLAUDE.md"), self.bytes(".claude/settings.json")), now)
        self.assertEqual(self.cli("uninstall", "--user-said-so")[0], 0)
        self.assertEqual((self.bytes(".claude/CLAUDE.md"), self.bytes(".claude/settings.json")), (rules, settings))

    @windows
    def test_every_check_runs_in_the_shells_agents_use(self):
        os.makedirs(self.bin)
        self.bytes(".local/bin/gemini.cmd", b"")  # or its folder would count as Antigravity's alone
        self.cli("install")
        def hook(name, root, event):
            return json.loads(self.bytes(name))[root][event][0]["hooks"][0]
        claude = hook(".claude/settings.json", "hooks", "PreToolUse")
        codex = hook(".codex/hooks.json", "hooks", "PreToolUse")["command"]
        cursor = json.loads(self.bytes(".cursor/hooks.json"))["hooks"]["preToolUse"][0]["command"]
        gemini = hook(".gemini/settings.json", "hooks", "BeforeTool")["command"]
        antigravity = hook(".gemini/config/hooks.json", "heavy", "PreToolUse")["command"]
        copilot = json.loads(self.bytes(".copilot/hooks/heavy.json"))["hooks"]["preToolUse"][0]["powershell"]
        powershell = lambda command: ["powershell", "-NoProfile", "-NonInteractive", "-Command", command]
        cmd = lambda command: 'cmd /d /c "%s"' % command
        runs = {"claude": [[claude["command"]] + claude["args"]], "copilot": [powershell(copilot)], "antigravity": [cmd(antigravity)]}
        for agent, command in [("codex", codex), ("cursor", cursor), ("gemini", gemini)]:
            runs[agent] = [powershell(command), cmd(command)]
        payloads = Agents.payloads(self, "docker build .")
        payloads["claude"] = payloads["codex"]
        def answers(agent):
            for run in runs[agent]:
                p = subprocess.run(run, input=json.dumps(payloads[agent]), env=self.env, cwd=self.home + "/.gemini/config",
                                   stdout=subprocess.PIPE, universal_newlines=True, timeout=180)  # PowerShell can take a minute on GitHub
                yield p.returncode, p.stdout.strip()
        for agent in runs:
            for code, out in answers(agent):
                self.assertEqual(code, 0, agent)
                self.assertIn("heavy run --mem", out, agent)
                json.loads(out)
        os.remove(self.command)
        self.assertEqual(list(answers("copilot")), [(0, "")])  # it would refuse every command
        self.assertEqual(list(answers("antigravity")), [(0, "{}")])

    @windows
    def test_installs_over_a_running_command(self):
        self.cli("install")
        p = subprocess.Popen([self.command, "run", "--mem", "1G", "--", sys.executable, "-c", "import time; time.sleep(5)"], env=self.env,
                             cwd=self.dir, stdout=subprocess.PIPE, stderr=subprocess.PIPE, universal_newlines=True)
        self.procs.append(p)
        self.state(1, "running")
        code, _, err = self.cli("install")
        self.assertEqual(code, 0, err)
        self.assertEqual(len(os.listdir(self.bin)), 2)  # the old one still runs
        self.assertEqual(p.wait(timeout=30), 0)
        self.cli("install")
        self.assertEqual(os.listdir(self.bin), ["heavy.exe"])

    @windows
    def test_the_installed_command_removes_itself(self):
        self.cli("install")
        p = subprocess.run([self.command, "uninstall", "--user-said-so"], env=self.env, cwd=self.dir, timeout=60)
        self.assertEqual(p.returncode, 0)
        self.assertEqual(os.listdir(self.bin), [])

    @windows
    def test_says_how_to_add_it_to_the_path(self):
        self.assertIn("OpenSubKey", self.cli("install")[2])
        self.env["PATH"] = self.env.get("PATH", "") + ";" + self.bin + "\\"
        self.assertNotIn("OpenSubKey", self.cli("install")[2])

    @windows
    def test_rules_fit_windows(self):
        self.cli("install")
        rules = self.bytes(".claude/CLAUDE.md").decode()
        self.assertIn("$env:ANDROID_SERIAL=", rules)
        self.assertIn("this computer", rules)
        for word in ["Xcode", "this Mac", "iPhone", "UDID"]:
            self.assertNotIn(word, rules)
        self.assertIn("PowerShell", json.loads(self.bytes(".claude/settings.json"))["hooks"]["PreToolUse"][0]["matcher"])


class InBackground(Base):
    """Agents such as Codex end whatever a command leaves running."""
    def ended_by_tool(self, *args):
        """Run a command, then end its whole process group, as Codex does."""
        p = self.start(*args, session="", **OWN_GROUP)
        _, err = p.communicate(timeout=20)
        try:
            os.kill(p.pid, signal.CTRL_BREAK_EVENT) if WINDOWS else os.killpg(p.pid, signal.SIGKILL)
        except OSError:
            pass
        return p.returncode, err

    def test_job_carries_on(self):
        code, err = self.ended_by_tool("run", "--background", "--mem", "1G", "--", "sh", "-c", "sleep 1; echo built; exit 5")
        self.assertEqual(code, 0, err)
        self.assertIn("heavy wait 1", err)
        self.assertEqual(self.cli("wait", "1")[0], 5)
        with open(re.search(r"goes to (\S+\.log)", err).group(1)) as f:
            self.assertIn("built", f.read())

    def test_paused_job_starts_when_memory_frees_up(self):
        self.env["HEAVY_PARK"] = "0.5"
        self.memory(1)
        self.assertEqual(self.cli("run", "--mem", "2G", "--", "true", session="")[0], 75)
        code, err = self.ended_by_tool("resume", "1", "--background")
        self.assertEqual(code, 0, err)
        self.assertEqual(self.job(1)["state"], "queued")
        self.memory(20)
        self.assertEqual(self.cli("wait", "1")[0], 0)

    def test_paused_job_reports_memory_as_it_is_now(self):
        self.env["HEAVY_PARK"] = "0.5"
        self.memory(1)
        self.cli("run", "--mem", "2G", "--", "true", session="")
        self.assertIn("short", self.cli("status")[1])
        self.assertIn("heavy approve 1", self.cli("wait", "1", session="")[2])
        self.memory(20)
        out = self.cli("status")[1]
        self.assertIn("enough memory now", out)
        self.assertNotIn("short", out)
        err = self.cli("wait", "1", session="")[2]
        self.assertIn("heavy resume 1 --background", err)
        self.assertNotIn("approve", err)

    def test_refusals_come_back(self):
        code, err = self.ended_by_tool("run", "--background", "--mem", "900G", "--", "true")
        self.assertEqual(code, 2)
        self.assertIn("can never fit", err)
        self.assertEqual(self.ended_by_tool("resume", "99", "--background")[0], 2)

    def test_while_heavy_is_off(self):
        self.cli("off", "--user-said-so")
        code, err = self.ended_by_tool("run", "--background", "--", "touch", self.log)
        self.assertEqual(code, 0, err)
        self.until(lambda: os.path.exists(self.log), "the job")


@unittest.skipUnless(WINDOWS, "needs Windows")
class WindowsBasics(SimBase):
    """What works differently there, or not at all without special care."""
    knobs = {"HEAVY_LINGER_MB": "0.1"}

    def pids(self, name, count):
        """The numbers that programs wrote down as they started."""
        found = []

        def all_there():
            if os.path.exists(self.dir + "/" + name):
                with open(self.dir + "/" + name) as f:
                    found[:] = [int(pid) for pid in f]
            return len(found) == count
        self.until(all_there, "%d programs starting" % count)
        return found

    def leave_behind(self, *chain):
        """Run a chain to its end. What it leaves keeps its output open, as anywhere, so that goes into a file."""
        with open(self.dir + "/said", "w") as f:
            p = subprocess.Popen([HEAVY, "run", "--mem", "1G", "--", compiled(), "--do", "chain", "chain", *chain], env=self.env,
                                 cwd=self.dir, stdout=f, stderr=f, **OWN_GROUP)
            self.procs.append(p)
            code = p.wait(timeout=60)
        with open(self.dir + "/said") as f:
            return code, f.read()

    def test_memory_readings_match_the_system(self):
        del self.env["HEAVY_FAKE_AVAIL"]

        class Status(ctypes.Structure):
            _fields_ = [("size", _u32), ("load", _u32)] + [(n, ctypes.c_uint64) for n in ("total", "free", "commit", "commit_free", "a", "b", "c")]
        m = Status(size=ctypes.sizeof(Status))
        self.assertTrue(_kernel.GlobalMemoryStatusEx(ctypes.byref(m)))
        for s in (self.status(), self.snap()):
            self.assertAlmostEqual(s["total_mb"], m.total / 2 ** 20, delta=1)
            self.assertGreater(s["available_mb"], min(m.free, m.commit_free) / 2 ** 20 - 1500)
            self.assertLess(s["available_mb"], m.free / 2 ** 20 + 1500)
            self.assertIn(s["pressure"], (1, 2, 4))

    def test_a_job_is_measured_and_shown(self):
        self.start("run", "--name", "holder", "--", stand_in(self.dir + "/holder"), "--do", "hold", "300", "6", session="one")
        self.until(lambda: (self.job(1) or {}).get("peak", 0) > 280, "its memory being counted")
        self.assertLess(self.job(1)["peak"], 400)
        mine = self.group(self.snap(), "one")
        [p] = [p for p in mine["processes"] if p["job"] == 1 and p["mb"] > 280]
        self.assertEqual(p["name"], "holder")
        self.assertLess(sum(g["mb"] for g in self.snap()["groups"]), 2 * self.snap()["total_mb"] + 64 * 1024)
        self.assertFalse([p["name"] for g in self.snap()["groups"] for p in g["processes"] if "\\" in p["name"] or p["name"].endswith(".exe")])

    def test_exit_codes(self):
        for code in (0, 1, 7, 255, 1000, 0xC0000005):
            self.assertEqual(self.cli("run", "--again", "--", compiled(), "--do", "exit", str(code))[0], code)
        crash = ["run", "--", compiled(), "--do", "exit", str(0xC0000409)]
        self.assertEqual([self.cli(*crash)[0] for _ in range(3)], [0xC0000409, 0xC0000409, 4])

    def test_everything_below_a_job_is_counted_and_stopped(self):
        w = self.start("run", "--mem", "1G", "--", compiled(), "--do", "chain", "chain", "3", "150", "90", "90")
        pids = self.pids("chain", 4)
        self.until(lambda: self.job(1)["peak"] > 150, "the last one's memory being counted")
        self.assertEqual(self.cli("cancel", "1")[0], 0)
        self.assertEqual(w.wait(timeout=30), 130)
        self.assertEqual([pid for pid in pids if alive(pid)], [])

    def test_leftovers_are_found_when_those_between_have_ended(self):
        """Windows only remembers who started a program for as long as you look from above."""
        code, err = self.leave_behind("3", "150", "3", "0")
        self.assertEqual(code, 0, err)
        last = self.pids("chain", 4)[-1]
        self.assertIn("left processes", err)
        self.assertIn(" %d" % last, err)
        self.assertGreater(self.job(1)["peak"], 150)
        self.assertEqual(self.job(1)["state"], "lingering")
        self.assertEqual(self.cli("cancel", "1")[0], 0)
        self.assertFalse(alive(last))

    def test_leftovers_are_found_when_a_job_ends_at_once(self):
        code, err = self.leave_behind("2", "1", "0", "0")
        self.assertEqual(code, 0, err)
        last = self.pids("chain", 3)[-1]
        self.assertEqual(self.job(1)["state"], "lingering", err)
        self.assertEqual(self.cli("cancel", "1")[0], 0)
        self.assertFalse(alive(last))

    def test_helpers_do_not_hold_the_output_open(self):
        mine = self.dir + "/heavy.exe"  # so its helper can be told from those of other tests
        shutil.copy(HEAVY, mine)
        helper = lambda: [line for _, line, _ in programs().values() if self.dir in slashes(line) and line.endswith("sim tidy")]
        for args in (["sim", "get"], ["run", "--background", "--", "sleep", "20"]):
            p = subprocess.Popen([mine] + args, env=dict(self.env, CLAUDE_CODE_SESSION_ID="one"), cwd=self.dir,
                                 stdout=subprocess.PIPE, stderr=subprocess.PIPE, **OWN_GROUP)
            self.procs.append(p)
            p.wait(timeout=30)
            ended = time.monotonic()
            out = p.communicate(timeout=15)
            self.assertLess(time.monotonic() - ended, 3, args)
            self.assertEqual(p.returncode, 0, out)
            self.assertTrue(helper(), "its helper must still be there, or this shows nothing")
        self.state(1, "running")

    SCRIPTS = {"tool.cmd": "@echo off\r\necho got %~1\r\nexit /b 7\r\n", "tool.bat": "@echo off\r\necho got %~1\r\nexit /b 7\r\n",
               "tool.ps1": "Write-Output \"got $($args[0])\"\r\nexit 7\r\n",
               "tool.sh": "#!/bin/sh\necho \"got $1\"\nexit 7\n", "script": "#!/usr/bin/env bash\necho \"got $1\"\nexit 7\n",
               "tool": "#!/bin/sh\necho \"got $1\"\nexit 7\n"}

    def scripts(self, folder):
        os.makedirs(folder)
        for name, text in self.SCRIPTS.items():
            with open(folder + "/" + name, "w", newline="") as f:
                f.write(text)

    def test_scripts_start(self):
        for folder in (self.dir + "/plain", self.dir + "/with some spaces"):
            self.scripts(folder)
            for name in self.SCRIPTS:
                for path in (folder + "/" + name, (folder + "/" + name).replace("/", "\\")):
                    code, out, err = self.cli("run", "--again", "--", path, "two words")
                    self.assertEqual((code, out.strip()), (7, "got two words"), (path, err))

    def test_scripts_on_the_path_start_by_name(self):
        """As with npm: a shell script, and the one for Windows beside it."""
        self.scripts(self.dir + "/some bin")
        self.env["PATH"] = self.dir.replace("/", "\\") + "\\some bin;" + self.env["PATH"]
        code, out, err = self.cli("run", "--", "tool", "two words")
        self.assertEqual((code, out.strip()), (7, "got two words"), err)

    def test_bash_is_the_one_from_git(self):
        root = os.environ["SystemRoot"]
        self.env["PATH"] = "%s\\System32;%s" % (root, root)  # where Linux's would be found
        code, out, err = self.cli("run", "--", "bash", "-c", "echo $OSTYPE; sleep 0.1 && exit 5")
        self.assertEqual(code, 5, err)
        self.assertIn(out.strip(), ("msys", "cygwin"))  # older and newer Git; Linux's says linux-gnu

    def test_arguments_arrive_as_given(self):
        given = ["a b", 'say "hi"', "C:\\some dir\\", "", "100%", "a&b|c", "^", "*.py", "caf\u00e9 \u6587"]
        show = "import json, sys; print(json.dumps(sys.argv[1:]))"
        self.assertEqual(json.loads(self.cli("run", "--", PYTHON, "-c", show, *given)[1]), given)

    def test_folders_with_spaces_and_other_alphabets(self):
        for name in ("with some spaces", "\u00dcn\u00efc\u00f6de \u6587\u4ef6 \u0444"):
            folder, home = self.dir + "/" + name, self.dir
            os.makedirs(folder)
            self.env["HEAVY_HOME"] = folder + "/h"
            self.dir = folder
            try:
                code, out, err = self.cli("run", "--name", name, "--", stand_in(folder + "/" + name), "--do", "exit", "3")
                self.assertEqual(code, 3, err)
                self.assertEqual(self.cli("run", "--", "bash", "-c", "echo \"$1\" > \"$1.txt\"; cat *.txt", "x", name)[:2], (0, name + "\n"))
                self.assertEqual((self.job(1)["name"], slashes(self.job(1)["cwd"])), (name, folder))
                self.assertIn(name, self.cli("status")[1])
            finally:
                self.dir = home


class Agents(Base):
    """Setting up every agent, in a pretend home folder."""
    FOLDERS = {".claude": "CLAUDE.md", ".codex": "AGENTS.md", ".copilot": "copilot-instructions.md",
               ".cursor": None, ".gemini": "GEMINI.md", ".gemini/config": None, ".config/opencode": "AGENTS.md"}
    CHECKS = {".claude": "settings.json", ".codex": "hooks.json", ".copilot": "hooks/heavy.json",
              ".cursor": "hooks.json", ".gemini": "settings.json", ".gemini/config": "hooks.json", ".config/opencode": "plugins/heavy.js"}

    def setUp(self):
        super().setUp()
        self.home_at(self.dir + "/home")
        for name in ["CLAUDE_CONFIG_DIR", "CODEX_HOME", "COPILOT_HOME", "OPENCODE_CONFIG_DIR"]:
            self.env.pop(name, None)
        for folder in self.FOLDERS:
            os.makedirs(self.home + "/" + folder)
        self.opencode("opencode v2.2.5")
        shutil.copy(self.dir + "/bin/opencode" + self.CMD, self.dir + "/bin/gemini" + self.CMD)

    CMD = ".cmd" if WINDOWS else ""  # the kind npm puts there

    def opencode(self, version):
        os.makedirs(self.dir + "/bin", exist_ok=True)
        with open(self.dir + "/bin/opencode" + self.CMD, "w") as f:
            f.write(("@echo %s\n" if WINDOWS else "#!/bin/sh\necho %s\n") % version)
        os.chmod(self.dir + "/bin/opencode" + self.CMD, 0o755)
        system = [TOOLS, os.environ["SystemRoot"] + "/System32"] if WINDOWS else ["/usr/bin", "/bin"]
        self.env["PATH"] = os.pathsep.join([self.dir + "/bin"] + system)

    def put(self, name, text):
        with open(self.home + "/" + name, "w") as f:
            f.write(text)

    def files(self):
        """Every agent file and what it holds."""
        out = {}
        for folder in self.FOLDERS:
            for at, _, names in os.walk(self.home + "/" + folder):
                for n in names:
                    path = os.path.join(at, n)
                    with open(path) as f:
                        out[slashes(os.path.relpath(path, self.home))] = f.read()
        return out

    def test_every_agent_is_set_up_and_put_back(self):
        mine = {".codex/AGENTS.md": "# Mine\n\nBe brief.\n", ".gemini/GEMINI.md": "Be kind.\n",
                ".gemini/settings.json": '{\n  "theme": "x",\n  "hooks": {\n    "BeforeTool": [\n      {\n        "matcher": "a",\n        "hooks": []\n      }\n    ]\n  }\n}\n',
                ".cursor/hooks.json": '{\n  "version": 1,\n  "hooks": {\n    "preToolUse": [\n      {\n        "command": "./mine.sh"\n      }\n    ]\n  }\n}\n'}
        for name, text in mine.items():
            self.put(name, text)
        code, _, err = self.cli("install")
        self.assertEqual(code, 0, err)
        for name in ["Claude Code", "Codex", "Copilot CLI", "Cursor", "Gemini CLI", "Antigravity", "OpenCode", "/hooks"]:
            self.assertIn(name, err)
        now = self.files()
        for folder, name in self.FOLDERS.items():
            if name:
                self.assertIn("Heavy is the resource manager", now[folder + "/" + name], folder)
            self.assertIn("heavy", now[folder + "/" + self.CHECKS[folder]], folder)
        self.assertTrue(now[".codex/AGENTS.md"].startswith(mine[".codex/AGENTS.md"]))
        self.assertEqual(len(json.loads(now[".cursor/hooks.json"])["hooks"]["preToolUse"]), 2)
        self.assertEqual(json.loads(now[".gemini/settings.json"])["hooks"]["BeforeTool"][1]["hooks"][0]["timeout"], 10000)
        self.cli("install")
        self.assertEqual(self.files(), now)  # again changes nothing
        self.assertEqual(self.cli("uninstall", "--user-said-so")[0], 0)
        left = self.files()
        self.assertEqual({k: v.strip() for k, v in left.items()}, {**{k: v.strip() for k, v in mine.items()}, ".claude/settings.json": "{}"})

    def agents(self):
        return {a["key"]: a for a in json.loads(self.cli("agents", "--json")[1])}

    def on(self):
        return sorted(k for k, a in self.agents().items() if a["on"])

    def test_choosing_agents(self):
        self.put(".codex/AGENTS.md", "Mine.\n")
        self.assertEqual(self.cli("agents", "on", "codex", "--user-said-so")[0], 2)  # nothing installed yet
        self.assertEqual(self.cli("install", "--agents", "claude,codex")[0], 2)  # an agent needs the user's word
        self.assertEqual(self.cli("install", "--agents", "claude,codex", "--user-said-so")[0], 0)
        self.assertEqual(self.on(), ["claude", "codex"])
        self.assertTrue(self.agents()["cursor"]["declined"])
        self.assertEqual(self.cli("agents", "off", "codex")[0], 2)
        self.assertEqual(self.cli("agents", "off", "codex", "--user-said-so")[0], 0)
        now = self.files()
        self.assertEqual(now[".codex/AGENTS.md"].strip(), "Mine.")
        self.assertNotIn(".codex/hooks.json", now)
        self.assertNotIn("Also found", self.cli("install")[2])
        self.assertEqual(self.on(), ["claude"])
        self.assertEqual(self.cli("agents", "on", "codex", "cursor", "--user-said-so")[0], 0)
        self.assertEqual(self.on(), ["claude", "codex", "cursor"])
        self.assertFalse(self.agents()["cursor"]["declined"])
        self.assertIn("Cursor", self.cli("agents")[1])

    def test_an_update_adds_no_agent_by_itself(self):
        hidden = self.home + "/later"
        os.rename(self.home + "/.codex", hidden)
        self.cli("install")
        self.assertNotIn("codex", self.agents())
        os.rename(hidden, self.home + "/.codex")
        self.assertIn("heavy agents on codex", self.cli("install")[2])
        self.assertNotIn("codex", self.on())
        self.assertFalse(self.agents()["codex"]["declined"])

    def test_turning_all_off_lasts_until_uninstalled(self):
        self.cli("install")
        everything = self.on()
        self.assertEqual(len(everything), 7)
        self.assertEqual(self.cli("agents", "off", *everything, "--user-said-so")[0], 0)
        self.assertEqual(self.files().keys() - {".claude/settings.json", ".gemini/settings.json"}, set())
        self.cli("install")
        self.assertEqual(self.on(), [])
        self.cli("uninstall", "--user-said-so")
        self.cli("install")
        self.assertEqual(self.on(), everything)

    def test_antigravity_and_gemini_share_a_file(self):
        self.cli("install")
        self.cli("agents", "off", "gemini", "--user-said-so")
        self.assertIn("Heavy is the resource manager", self.files()[".gemini/GEMINI.md"])
        self.cli("agents", "off", "antigravity", "--user-said-so")
        self.assertNotIn(".gemini/GEMINI.md", self.files())
        os.remove(self.dir + "/bin/gemini" + self.CMD)
        self.assertNotIn("gemini", self.agents())  # only Antigravity's folder is left to go by

    def test_antigravity_in_the_terminal_only(self):
        shutil.rmtree(self.home + "/.gemini")
        os.remove(self.dir + "/bin/gemini" + self.CMD)
        self.assertNotIn("antigravity", self.agents())
        os.makedirs(self.home + "/.gemini/antigravity-cli")
        self.assertNotIn("gemini", self.agents())
        self.cli("install")
        self.assertIn("antigravity", self.on())
        now = self.files()
        self.assertIn("BypassSandbox", now[".gemini/GEMINI.md"])
        self.assertIn("--agent antigravity", now[".gemini/config/hooks.json"])
        self.cli("agents", "off", "antigravity", "--user-said-so")
        self.assertFalse([k for k in self.files() if "gemini" in k])
        shutil.rmtree(self.home + "/.gemini")
        shutil.copy(self.dir + "/bin/opencode" + self.CMD, self.dir + "/bin/agy" + self.CMD)  # installed, never opened
        self.assertEqual(self.cli("agents", "on", "antigravity", "--user-said-so")[0], 0)
        self.assertIn("antigravity", self.on())

    def test_an_agent_it_cannot_set_up_says_why(self):
        self.opencode("1.18.29")
        self.cli("install")
        self.assertIn("OpenCode 2", self.agents()["open-code"]["problem"])
        code, _, err = self.cli("agents", "on", "open-code", "--user-said-so")
        self.assertEqual(code, 1)
        self.assertIn("OpenCode is unchanged", err)

    def test_each_agent_gets_words_that_fit_it(self):
        self.cli("install")
        now = self.files()
        self.assertIn("run_in_background: true", now[".claude/CLAUDE.md"])
        self.assertIn("with `background: true`", now[".config/opencode/AGENTS.md"])
        for name in [".codex/AGENTS.md", ".gemini/GEMINI.md", ".copilot/copilot-instructions.md"]:
            self.assertIn("heavy run --background", now[name])
            self.assertIn("sandbox", now[name])
            self.assertNotIn("wakes you when it", now[name])
        self.assertIn("require_escalated", now[".codex/AGENTS.md"])
        self.assertNotIn("require_escalated", now[".gemini/GEMINI.md"])
        self.assertIn("BypassSandbox", now[".gemini/GEMINI.md"])
        general = self.cli("rules")[1]
        self.assertIn("heavy run --background", general)
        for text in [v for k, v in now.items() if k.endswith(".md") and ".claude" not in k] + [general]:
            for word in ["run_in_background", "desktop app", "{GB}"]:
                self.assertNotIn(word, text)
            self.assertIn("`--mem` is your honest guess", text)
        self.assertLess(len(now[".codex/AGENTS.md"]), 16000)  # it reads 32 KB in all

    def test_only_agents_that_are_here(self):
        for folder in [".claude", ".cursor", ".gemini", ".config/opencode", ".copilot"]:
            shutil.rmtree(self.home + "/" + folder)
        self.assertIn("installed for Codex.", self.cli("install")[2])
        self.assertEqual(sorted(os.listdir(self.home)), [".codex", ".config", ".local"])
        shutil.rmtree(self.home + "/.codex")
        self.assertIn("no coding agent", self.cli("install")[2])

    def test_a_file_it_cannot_read_leaves_only_that_agent_alone(self):
        self.put(".gemini/settings.json", "{ // mine\n}\n")
        code, _, err = self.cli("install")
        self.assertEqual(code, 0)
        self.assertIn("Gemini CLI isn't set up", err)
        now = self.files()
        self.assertEqual({k: v for k, v in now.items() if "gemini" in k and "config" not in k and "GEMINI" not in k}, {".gemini/settings.json": "{ // mine\n}\n"})
        self.assertIn(".codex/hooks.json", now)
        self.assertEqual(self.cli("uninstall", "--user-said-so")[0], 0)

    def test_codex_reads_the_override_first(self):
        self.put(".codex/AGENTS.override.md", "Mine.\n")
        self.cli("install")
        now = self.files()
        self.assertIn("Heavy", now[".codex/AGENTS.override.md"])
        self.assertNotIn(".codex/AGENTS.md", now)

    def test_an_old_opencode_is_left_alone(self):
        self.opencode("1.18.29")
        self.assertIn("OpenCode isn't set up: Heavy needs OpenCode 2", self.cli("install")[2])
        self.assertFalse([k for k in self.files() if "opencode" in k])

    def ask(self, agent, payload):
        p = subprocess.run([HEAVY, "hook", "--agent", agent], input=json.dumps(payload), env=self.env, cwd=self.dir,
                           stdout=subprocess.PIPE, universal_newlines=True, timeout=30)
        self.assertEqual(p.returncode, 0)
        return json.loads(p.stdout) if p.stdout else None

    def payloads(self, command):
        return {
            "codex": {"session_id": "a", "hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": {"command": command}},
            "copilot": {"sessionId": "a", "toolName": "bash", "toolArgs": {"command": command}},
            "cursor": {"conversation_id": "a", "tool_name": "Shell", "tool_input": {"command": command, "working_directory": "/"}},
            "gemini": {"session_id": "a", "hook_event_name": "BeforeTool", "tool_name": "run_shell_command", "tool_input": {"command": command}},
            "antigravity": {"conversationId": "a", "hookEventName": "PreToolUse", "cwd": "/", "toolCall": {"id": "1", "name": "run_command", "args": {"CommandLine": command, "WaitMsBeforeAsync": 5000}}},
            "open-code": {"session_id": "a", "tool_name": "shell", "tool_input": {"command": command}}}

    def test_each_agents_hook_messages(self):
        why = {"codex": lambda r: (r["hookSpecificOutput"]["permissionDecision"], r["hookSpecificOutput"]["permissionDecisionReason"]),
               "copilot": lambda r: (r["permissionDecision"], r["permissionDecisionReason"]),
               "cursor": lambda r: (r["permission"], r["agent_message"]),
               "gemini": lambda r: (r["decision"], r["reason"]), "antigravity": lambda r: (r["decision"], r["reason"]), "open-code": lambda r: (r["decision"], r["reason"])}
        for agent, payload in self.payloads("cd a && xcodebuild test").items():
            decision, reason = why[agent](self.ask(agent, payload))
            self.assertEqual(decision, "deny", agent)
            self.assertIn("heavy run --mem", reason)
            self.assertNotIn("run_in_background", reason)
        for agent, payload in self.payloads("ls -la").items():
            self.assertEqual(self.ask(agent, payload), {"decision": "allow"} if agent == "antigravity" else None, agent)
        # Only an agent with a background setting is sent back to use it.
        for agent, payload in self.payloads("heavy run --mem 1G -- make").items():
            self.assertEqual("heavy run" in str(self.ask(agent, payload)), agent == "open-code", agent)
        inside = self.payloads("")["open-code"]
        inside["tool_input"] = {"command": "heavy run -- make", "background": True}
        self.assertIsNone(self.ask("open-code", inside))
        text = {"toolName": "bash", "toolArgs": json.dumps({"command": "xcodebuild test"})}
        self.assertIsNotNone(self.ask("copilot", text))
        words = {"tool_name": "Bash", "tool_input": {"command": ["bash", "-lc", "xcodebuild test"]}}
        self.assertIsNotNone(self.ask("codex", words))

    def test_antigravity_is_never_left_without_an_answer(self):
        """It refuses every command it gets no clear answer about."""
        allow = {"decision": "allow"}
        self.assertEqual(self.ask("antigravity", {"unexpected": 1}), allow)
        self.cli("install")
        with open(self.home + "/.gemini/config/hooks.json") as f:
            command = json.load(f)["heavy"]["PreToolUse"][0]["hooks"][0]["command"]
        def answer():
            p = subprocess.run('cmd /d /c "%s"' % command if WINDOWS else SHELL + [command],
                               input=json.dumps(self.payloads("xcodebuild test")["antigravity"]), env=self.env, cwd=self.home + "/.gemini/config", stdout=subprocess.PIPE, universal_newlines=True, timeout=30)
            return json.loads(p.stdout)
        self.assertEqual(answer()["decision"], "deny")
        self.cli("off", "--user-said-so")
        self.assertEqual(answer(), allow)
        os.rename(self.home + "/.local/bin/heavy" + EXE, self.home + "/gone")
        self.assertEqual(answer(), {} if WINDOWS else allow)

    def test_a_session_keeps_its_name_between_commands(self):
        env = {k: v for k, v in self.env.items() if "SESSION" not in k}
        run = lambda: subprocess.run(SHELL + ["'%s' run --again --mem 1G -- true; exit $?" % HEAVY], env=env, cwd=self.dir, timeout=30,
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode
        self.assertEqual([run(), run()], [0, 0])
        db = sqlite3.connect(self.dir + "/h/queue.db")
        names = [r[0] for r in db.execute("SELECT session FROM jobs")]
        db.close()
        self.assertEqual(len(names), 2)
        self.assertEqual(len(set(names)), 1, names)


class PowerShellHook(AndroidBase):
    def ask(self, command, session="one", background=True, tool="PowerShell"):
        p = subprocess.run(HOOK, input=json.dumps({"tool_name": tool, "session_id": session, "tool_input": {
            "command": command, "run_in_background": background}}), env=self.env, stdout=subprocess.PIPE, text=True)
        self.assertEqual(p.returncode, 0)
        return json.loads(p.stdout)["hookSpecificOutput"]["permissionDecisionReason"] if p.stdout else None

    def blocked(self, why, *commands, **more):
        for c in commands:
            self.assertIn(why, self.ask(c, **more) or "(allowed)", c)

    def allowed(self, *commands, **more):
        for c in commands:
            self.assertIsNone(self.ask(c, **more), c)

    def test_heavy_commands(self):
        self.blocked("resource manager", r".\gradlew assembleDebug", r"cd C:\x; .\gradlew.bat build", r"C:\x\GRADLEW.BAT build",
                     r"& 'C:\Program Files\Unity\Editor\Unity.exe' -batchmode", r'& "C:\a b\gradlew.bat" build', r". .\gradlew build",
                     r"$env:A = 'x'; gradle build", r"$log = .\gradlew build 2>&1", r"$log=& '.\gradlew.bat' build", "docker.exe build -t x .",
                     "ollama run llama3", "docker `\n  build .", "docker `\r\n  build .", "echo hi && gradle build", "x || gradle build",
                     "if (Test-Path x) { gradle build } else { ls }", "1..2 | ForEach-Object { docker build . }", "(gradle build)",
                     "ls # it's fine\ngradle build", "<# don't #> gradle build", "$t = @'\nit's\n'@\ngradle build",
                     r"msbuild app.sln /m", r"& 'C:\VS\MSBuild.exe' a.sln /verbosity:minimal", "devenv a.sln /Build Release", r"devenv.com a.sln /rebuild",
                     r"C:\UE\RunUAT.bat BuildCookRun", r"C:\UE\UnrealEditor-Cmd.exe a.uproject", r"py -3 C:\x\train_model.py")

    def test_commands_inside_commands(self):
        self.blocked("resource manager", "Start-Process gradle -ArgumentList 'build','-x' -Wait",
                     r"Start-Process -FilePath .\gradlew.bat -WorkingDirectory C:\x -ArgumentList 'build --info'",
                     "start docker -Args 'build .' -NoNewWindow", 'powershell -Command "cd x; gradle build"', "pwsh -c 'gradle build'",
                     "powershell.exe -NoProfile -ExecutionPolicy Bypass -Command gradle build", "pwsh -c { gradle build }",
                     r"""powershell "& 'C:\a b\gradlew.bat' build" """, "cmd /c gradlew.bat build", 'cmd.exe /d /c "cd x && gradlew build"',
                     "cmd /c 'cd x & \"C:\\a b\\gradlew.bat\" build'", "iex 'gradle build'", "bash -c 'gradle build'",
                     "Start-Process powershell -ArgumentList '-Command \"cd x; gradle build\"'")

    def test_ordinary_commands(self):
        self.allowed("Get-ChildItem", "git commit -m 'run gradle build; docker build .'", 'Write-Output "gradle build"', "'gradle build'",
                     "$x = 'gradle build'", '$x = "a `"b`"; gradle build"', "'it''s; gradle build'", '"say ""x""; gradle build"',
                     "# gradle build", "<# a\ngradle build\n#> ls", "@'\ngradle build\n'@ | Out-File a.txt", '@"\ngradle build\n"@ | Set-Content a',
                     "$h = @{ gradle = 'build'; docker = 'build' }", "Select-String gradle build.txt", r".\gradlew --stop", "docker ps",
                     "gradle.bat --version", "msbuild -version", "devenv a.sln", "dotnet build", "powershell -File x.ps1", "cmd /c dir",
                     "Start-Process notepad", "Start-Process", "powershell", "cmd", "heavy status", "git show stash@{0}", "${env:X} = 'gradle build'")

    def test_what_it_cannot_read_is_allowed(self):
        self.allowed("gradle build 'open", 'gradle build "open', "gradle build <# open", "gradle build; @'\nopen", "gradle build ${open", '"`', "`", "&",
                     "", ". ", "= =", "@'", "{}{}()")

    def test_a_byte_order_mark_is_ignored(self):  # Cursor sends one on Windows
        call = "\ufeff" + json.dumps({"tool_name": "PowerShell", "tool_input": {"command": "gradle build"}})
        self.assertIn("deny", subprocess.run(HOOK, input=call, env=self.env, stdout=subprocess.PIPE, text=True).stdout)

    def test_messages_suit_the_shell(self):
        shell = "powershell" if sys.platform == "win32" else "pwsh"
        self.blocked("heavy run -- %s -NoProfile -Command '...'" % shell, "gradle build", "bash -c 'gradle build'")
        self.blocked("heavy run -- bash -c '...'", "gradle build", tool="Bash")
        job = r"heavy.exe run --mem 8G -- powershell -NoProfile -Command 'cd x; .\gradlew build'"
        self.allowed(job)
        self.blocked("run_in_background", job, r"& 'C:\x\heavy.exe' run -- gradle build", background=False)

    @unittest.skipIf(sys.platform == "win32", "Git's bash starts Windows programs too, so there these names count")
    def test_sh_is_unchanged(self):
        self.allowed(r"'C:\x\gradlew.bat' build", "gradlew.bat build", "GRADLE build", "pwsh -c 'gradle build'", tool="Bash")

    def test_emulators(self):
        self.blocked("heavy sim get --device Pixel_9", r"& 'C:\sdk\emulator\emulator.exe' -avd Pixel_9", "Start-Process emulator -ArgumentList '-avd','Pixel_9'")
        self.blocked("every session's emulator", "Stop-Process -Name qemu-system* -Force", "taskkill /F /IM qemu-system-x86_64.exe", "kill -Name emulator",
                     "Get-Process qemu-system* | Stop-Process", "heavy run -- taskkill /IM qemu-system-x86_64.exe")
        self.blocked("ask the user before stopping it", "adb.exe kill-server", "heavy run -- powershell -Command 'adb kill-server'")
        self.allowed("Stop-Process -Name node", "Stop-Process -Id 5", "Get-Process node | Stop-Process", "taskkill /IM node.exe")

    def test_another_sessions_emulator(self):
        unclear = ["adb install a.apk", r"& 'C:\sdk\adb.exe' install a.apk", r"heavy run -- .\gradlew.bat connectedAndroidTest"]
        self.allowed(*unclear, session="two")
        mine = self.droid("one")[0]
        self.allowed(*unclear)
        self.blocked("$env:ANDROID_SERIAL='<serial>';", *unclear, session="two")
        self.allowed("Get-Content %s.log" % mine, "heavy sim done " + mine, session="two")
        theirs = ["$env:ANDROID_SERIAL='%s'; adb install a.apk", '$Env:android_serial = "%s"; heavy run -- .\\gradlew connectedAndroidTest',
                  "adb -s %s install a.apk", "$s = '%s'; adb -s $s install a.apk"]
        self.blocked("to another session", *[c % mine for c in theirs], session="two")
        self.allowed(*[c % mine for c in theirs])


class Hook(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp(prefix="heavytest")
        self.addCleanup(remove_folder, self.dir)

    def check(self, command, background):
        """The reason the real hook program gives for blocking, or None."""
        out = self.run_hook(json.dumps({"tool_name": "Bash", "tool_input": {
            "command": command, "run_in_background": background}}), self.dir).stdout
        return json.loads(out)["hookSpecificOutput"]["permissionDecisionReason"] if out else None

    def test_blocked(self):
        for c in ["xcodebuild -scheme A build", "cd x && ./gradlew assembleDebug", "FOO=1 xcodebuild test",
                  "echo hi\nxcodebuild test", "bash -c 'cd a; xcodebuild test'", "nohup emulator -avd Pixel &",
                  "/Applications/Unity/Hub/Editor/6/Unity.app/Contents/MacOS/Unity -batchmode",
                  ".venv/bin/python -u /tmp/batch3d.py x.json", "docker compose build", "ollama run llama3",
                  "time -p nice -n 5 xcodebuild test", "for i in 1 2; do xcodebuild test; done",
                  "(xcodebuild test 2>&1 | tail -5)", "docker build -t x .", "python3 train_model.py"]:
            self.assertIsNotNone(self.check(c, True), c)

    def test_allowed(self):
        for c in ["ls -la", "git commit -m 'run xcodebuild test; ollama run x'", "grep -r xcodebuild .",
                  "xcodebuild -version", "xcodebuild -list", "python3 app.py", "docker ps", "ollama list",
                  "cat > n.txt <<'EOF'\nxcodebuild test\nEOF\necho ok", "./gradlew --stop", "heavy status",
                  "echo 'a\nxcodebuild test\n'", "cat trellis.py", "docker compose up -d", "pgrep qemu"]:
            self.assertIsNone(self.check(c, False), c)

    def test_more_tools_and_the_users_own_list(self):
        godot = "/Applications/Godot.app/Contents/MacOS/Godot --headless "
        for c in [godot + "--export-release iOS a.ipa", "ffmpeg -i a.mov -c:v libx265 b.mp4", "pytest -n auto", "python3 -m pytest -nauto t",
                  "cargo build --release", "swift build -c release", "UnrealBuildTool Game Mac"]:
            self.assertIsNotNone(self.check(c, True), c)
        for c in [godot + "-s t.gd", "ffmpeg -i a.mov -frames:v 1 b.png", "ffmpeg -i a.mov -c copy b.mp4", "pytest tests/a.py", "cargo build",
                  "npm run build", "swift build", "cargo run --release"]:
            self.assertIsNone(self.check(c, False), c)
        with open(self.dir + "/commands.txt", "w") as f:
            f.write("# mine\nheavy npm run build\nlight cargo build --release\nheavy python* run_all*.py\nnonsense\nlight xcodebuild\n")
        for c in ["npm run build", "python3.12 tools/x.py; python3 run_all_tests.py"]:
            self.assertIsNotNone(self.check(c, True), c)
        for c in ["cargo build --release", "npm run dev", "xcodebuild test"]:
            self.assertIsNone(self.check(c, False), c)

    def test_comments_and_heredocs(self):
        for c in ["# don't stop\nxcodebuild test", "xcodebuild test # it's fine", "grep '<<EOF' f\nxcodebuild test"]:
            self.assertIsNotNone(self.check(c, True), c)
        self.assertIsNone(self.check("cat <<A <<B\n1\nA\nxcodebuild test\nB\nls", False))

    def test_heavy_run_must_be_in_background(self):
        c = "cd a && heavy run --mem 8G -- xcodebuild test"
        self.assertIsNone(self.check(c, True))
        self.assertIn("run_in_background", self.check(c, False))

    def run_hook(self, text, home):
        return subprocess.run(HOOK, input=text.encode(),
                              env=dict(os.environ, HEAVY_HOME=home), stdout=subprocess.PIPE)

    def test_real_protocol_switch_and_garbage(self):
        d = self.dir
        call = json.dumps({"tool_name": "Bash", "tool_input": {"command": "xcodebuild test"}})
        out = json.loads(self.run_hook(call, d).stdout)["hookSpecificOutput"]
        self.assertEqual(out["permissionDecision"], "deny")
        for bad in ["not json", "{}", json.dumps({"tool_name": "Bash", "tool_input": {"command": "echo 'open"}})]:
            r = self.run_hook(bad, d)
            self.assertEqual((r.returncode, r.stdout), (0, b""))
        open(os.path.join(d, "off"), "w").close()
        self.assertEqual(self.run_hook(call, d).stdout, b"")


if __name__ == "__main__":
    unittest.main()
