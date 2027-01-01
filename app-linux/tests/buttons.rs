//! Presses the app's buttons against the real `heavy` command in ~/.local/bin, with a throwaway queue and pretend
//! memory readings. Opens no windows. One test, because the settings are environment variables.
use gtk::glib;
use heavy_app::{data::*, monitor::Monitor};
use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

struct Bench { folder: PathBuf, started: RefCell<Vec<Child>> }

impl Drop for Bench {
    fn drop(&mut self) {
        for c in self.started.borrow_mut().iter_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

impl Bench {
    /// A fresh, empty queue.
    fn queue(&self, name: &str, gb: u32) {
        std::env::set_var("HEAVY_HOME", self.folder.join(name));
        self.memory(gb);
    }
    fn memory(&self, gb: u32) { std::fs::write(self.folder.join("avail"), format!("{gb} 1")).unwrap() }
    /// Submits a job as some other session would.
    fn submit(&self, mem: &str, seconds: &str, session: &str) {
        let child = Command::new(installed()).args(["run", "--mem", mem, "--name", session, "--", "sleep", seconds])
            .env("CLAUDE_CODE_SESSION_ID", session).stderr(Stdio::null()).spawn().unwrap();
        self.started.borrow_mut().push(child);
    }
}

async fn job(m: &Monitor, name: &str, state: &str) -> Job {
    for _ in 0..100 {
        m.read_snapshot().await;
        let s = m.state();
        if let Some(j) = s.snapshot.active.iter().chain(&s.snapshot.recent).find(|j| j.name == name && j.state == state) { return j.clone() }
        glib::timeout_future(Duration::from_millis(100)).await;
    }
    panic!("{name} never became {state}; problem: {:?}", m.state().problem)
}

fn waiting(m: &Monitor) -> Vec<String> {
    m.state().snapshot.active.iter().filter(|j| j.is_waiting()).map(|j| j.name.clone()).collect()
}

fn monitor() -> (Rc<Monitor>, Rc<RefCell<Vec<String>>>) {
    let (m, told) = (Monitor::new(), Rc::new(RefCell::new(vec![])));
    let t = told.clone();
    m.on_notice(move |text| t.borrow_mut().push(text.to_string()));
    (m, told)
}

#[test]
fn buttons() {
    let bench = Bench { folder: std::env::temp_dir().join(format!("heavyapp-{}", std::process::id())), started: RefCell::default() };
    std::fs::create_dir_all(&bench.folder).unwrap();
    for (k, v) in [("HEAVY_FAKE_AVAIL", bench.folder.join("avail").as_path()), ("HEAVY_POLL", Path::new("0.2")), ("HEAVY_PARK", Path::new("60"))] {
        std::env::set_var(k, v);
    }
    std::env::remove_var("HEAVY_TICKET");
    glib::MainContext::default().block_on(async {
        approve_and_stop(&bench).await;
        move_up_and_cancel(&bench).await;
        reserve(&bench).await;
        switch(&bench).await;
        failure(&bench).await;
        history(&bench).await;
        emulator(&bench).await;
        agents(&bench).await;
    });
}

async fn approve_and_stop(b: &Bench) {
    b.queue("approve", 5);
    let (m, told) = monitor();
    b.submit("13G", "60", "big");
    assert!(m.approve(&job(&m, "big", "queued").await).await);
    assert!(m.cancel(&job(&m, "big", "running").await).await);
    job(&m, "big", "cancelled").await;
    assert!(told.borrow().is_empty());
}

async fn move_up_and_cancel(b: &Bench) {
    b.queue("move", 5);
    let (m, _) = monitor();
    for name in ["first", "second"] {
        b.submit("13G", "0.1", name);
        job(&m, name, "queued").await;
    }
    assert!(m.move_up(&job(&m, "second", "queued").await).await);
    assert_eq!(waiting(&m), ["second", "first"]);
    assert!(m.cancel(&job(&m, "first", "queued").await).await);
    assert_eq!(waiting(&m), ["second"]);
}

async fn reserve(b: &Bench) {
    b.queue("reserve", 15);
    let (m, _) = monitor();
    b.submit("13G", "60", "held"); // 13 and the usual 3 is more than 15
    job(&m, "held", "queued").await;
    assert_eq!(m.state().reserve_gb(), Some(3));
    assert!(m.keep_free(2).await);
    assert_eq!(m.state().reserve_gb(), Some(2));
    job(&m, "held", "running").await;
}

async fn switch(b: &Bench) {
    b.queue("switch", 5);
    let (m, _) = monitor();
    b.submit("13G", "0.1", "held");
    job(&m, "held", "queued").await;
    assert!(m.turn(false).await);
    assert!(!m.state().snapshot.enabled);
    job(&m, "held", "done").await; // nothing holds it back any more
    assert!(m.turn(true).await);
    assert!(m.state().snapshot.enabled);
}

async fn failure(b: &Bench) {
    b.queue("failure", 5);
    let (m, told) = monitor();
    b.submit("13G", "1", "gone");
    let old = job(&m, "gone", "queued").await;
    assert!(m.cancel(&old).await);
    assert!(!m.approve(&old).await);
    assert_eq!(*told.borrow(), ["#1 is not waiting"]);
}

async fn history(b: &Bench) {
    b.queue("history", 5);
    let (m, _) = monitor();
    m.read_snapshot().await; // also records a sample
    m.set_range(1).await;
    let s = m.state();
    assert_eq!((s.range_hours, s.history.as_ref().map(|h| h.samples.len())), (1, Some(1)));
}

/// A pretend SDK, whose emulator is a script that only waits.
async fn emulator(b: &Bench) {
    b.queue("emulator", 15);
    let (sdk, avds) = (b.folder.join("sdk"), b.folder.join("avds"));
    for (file, text) in [("emulator/emulator", "exec \"$(dirname \"$0\")/qemu-system-pretend\" \"$@\""),
                         ("emulator/qemu-system-pretend", "sleep 30"), ("platform-tools/adb", "echo 1")] {
        let path = sdk.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let device = avds.join("Pixel_9.avd");
    std::fs::create_dir_all(&device).unwrap();
    std::fs::write(avds.join("Pixel_9.ini"), format!("path={}\n", device.display())).unwrap();
    std::fs::write(device.join("config.ini"), "hw.device.name=pixel_9\nimage.sysdir.1=system-images/android-35/google_apis/x86_64/\n").unwrap();
    std::env::set_var("HEAVY_ANDROID", &sdk);
    std::env::set_var("ANDROID_AVD_HOME", &avds);

    let (m, told) = monitor();
    m.read_snapshot().await;
    assert!(m.state().snapshot.simulators.is_empty());
    assert!(Command::new(installed()).args(["sim", "get", "--device", "android"]).stdout(Stdio::null()).status().unwrap().success());
    m.read_snapshot().await;
    let open = m.state().snapshot.simulators.clone();
    assert_eq!(open.iter().map(|s| (s.name.as_str(), s.os.as_str())).collect::<Vec<_>>(), [("Pixel_9", "Android 15 (API 35)")]);
    assert!(open[0].can_keep());
    assert!(m.keep(&open[0].udid).await);
    let kept = m.state().snapshot.simulators.clone();
    assert_eq!((kept.len(), kept[0].state.as_str(), kept[0].can_keep()), (1, "user", false));
    assert!(told.borrow().is_empty());
    for name in ["HEAVY_ANDROID", "ANDROID_AVD_HOME"] { std::env::remove_var(name) }
}

/// The command changes agents' settings in the home folder, so this gives it a throwaway one.
async fn agents(b: &Bench) {
    let (home, real) = (b.folder.join("home"), installed());
    for name in [".claude", ".codex", ".local/bin"] { std::fs::create_dir_all(home.join(name)).unwrap() }
    std::fs::copy(real, home.join(".local/bin/heavy")).unwrap();
    for name in ["CLAUDE_CONFIG_DIR", "CODEX_HOME", "COPILOT_HOME", "OPENCODE_CONFIG_DIR"] { std::env::remove_var(name) }
    std::env::set_var("HOME", &home);
    let (m, told) = monitor();
    m.read_agents().await;
    let on = |m: &Monitor| m.state().agents.iter().map(|a| (a.key.clone(), a.on)).collect::<Vec<_>>();
    assert_eq!(on(&m), [("claude".into(), false), ("codex".into(), false)]);
    assert!(m.state().agents.iter().all(Agent::is_undecided));
    let codex = ["codex".to_string()];
    assert!(m.use_agents(&codex, true).await);
    assert_eq!(on(&m)[1], ("codex".into(), true));
    assert!(home.join(".codex/AGENTS.md").exists());
    assert!(m.use_agents(&codex, false).await);
    assert!(!home.join(".codex/AGENTS.md").exists());
    assert!(!m.state().agents[1].is_undecided());
    assert!(told.borrow().is_empty());

    std::fs::remove_file(home.join(".local/bin/heavy")).unwrap();
    m.read_snapshot().await;
    assert!(m.state().is_missing());
}
