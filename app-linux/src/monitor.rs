//! Reads Heavy every few seconds, tells the screens, and passes on what the user presses.
use crate::data::*;
use gtk::{gio, glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

/// Everything the screens show. They get a shared copy each time any of it changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// The last good reading; empty until the first one.
    pub snapshot: Snapshot,
    pub loaded: bool,
    pub problem: Option<Problem>,
    /// Session id to name, also for sessions that have ended since the app opened.
    pub session_names: HashMap<String, String>,
    pub agents: Vec<Agent>,
    pub history: Option<History>,
    /// 1, 6, 24 or 168.
    pub range_hours: u32,
    pub setting_up: bool,
}

impl State {
    pub fn is_missing(&self) -> bool { self.problem == Some(Problem::NotInstalled) }
    pub fn groups(&self, kind: Kind) -> impl Iterator<Item = &Group> { self.snapshot.groups.iter().filter(move |g| g.kind == kind) }
    pub fn ai_mb(&self) -> f64 { self.snapshot.groups.iter().filter(|g| g.kind != Kind::Other).map(|g| g.mb).sum() }
    /// Memory that jobs must leave free. Missing while an older command is installed.
    pub fn reserve_gb(&self) -> Option<u32> { self.snapshot.reserve_mb.map(|mb| (mb / 1024.0).round() as u32) }
}

type Watcher = Box<dyn Fn(&Rc<State>) -> bool>;
type Notice = Rc<dyn Fn(&str)>;

pub struct Monitor {
    state: RefCell<Rc<State>>,
    watchers: RefCell<Vec<Watcher>>,
    notice: RefCell<Option<Notice>>,
    running: Cell<bool>,
}

fn words(list: &[&str]) -> Vec<String> { list.iter().map(|s| s.to_string()).collect() }

/// Runs the installed command off the main thread.
pub async fn heavy(arguments: Vec<String>) -> Res<String> { command(installed(), arguments).await }

async fn command(program: std::path::PathBuf, arguments: Vec<String>) -> Res<String> {
    gio::spawn_blocking(move || run(&program, &arguments)).await
        .unwrap_or_else(|_| Err(Problem::Failed("Something went wrong inside the app.".into())))
}

impl Monitor {
    pub fn new() -> Rc<Self> {
        Rc::new(Monitor {
            state: RefCell::new(Rc::new(State { range_hours: 24, ..State::default() })),
            watchers: RefCell::default(),
            notice: RefCell::default(),
            running: Cell::new(false),
        })
    }

    pub fn state(&self) -> Rc<State> { self.state.borrow().clone() }

    /// Calls `f` now and after every change, until `widget` is gone. `f` gets the widget, so it needn't hold it.
    pub fn watch<W: IsA<gtk::Widget>>(&self, widget: &W, f: impl Fn(&W, &Rc<State>) + 'static) {
        f(widget, &self.state());
        let weak = widget.downgrade();
        self.watchers.borrow_mut().push(Box::new(move |s| weak.upgrade().map(|w| f(&w, s)).is_some()));
    }

    fn change(&self, f: impl FnOnce(&mut State)) {
        let old = self.state();
        let mut new = (*old).clone();
        f(&mut new);
        if new == *old { return }
        let new = Rc::new(new);
        *self.state.borrow_mut() = new.clone();
        // Taken out while they run, so a watcher may add another.
        let mut watchers = self.watchers.take();
        watchers.retain(|w| w(&new));
        watchers.append(&mut self.watchers.borrow_mut());
        *self.watchers.borrow_mut() = watchers;
    }

    /// How to tell the user something after they pressed a button. The window sets this.
    pub fn on_notice(&self, f: impl Fn(&str) + 'static) { *self.notice.borrow_mut() = Some(Rc::new(f)); }
    pub fn tell(&self, text: &str) {
        let f = self.notice.borrow().clone();
        if let Some(f) = f { f(text) }
    }

    /// Starts the regular readings, until the app ends.
    pub fn start(self: &Rc<Self>) {
        if self.running.replace(true) { return }
        let me = self.clone();
        glib::spawn_future_local(async move {
            let mut round = 0u32;
            loop {
                me.read_snapshot().await;
                if round % 6 == 0 { me.read_history().await }
                if round % 60 == 0 { me.read_agents().await }
                round = round.wrapping_add(1);
                glib::timeout_future(Duration::from_secs(5)).await;
            }
        });
    }

    pub async fn read_snapshot(&self) {
        match heavy(words(&["snapshot", "--record"])).await.and_then(|t| parse::<Snapshot>(&t)) {
            Ok(s) => self.change(|state| {
                for x in s.groups.iter().filter_map(|g| g.session.as_ref()) { state.session_names.insert(x.id.clone(), x.name.clone()); }
                state.snapshot = s;
                state.loaded = true;
                state.problem = None;
            }),
            Err(e) => self.change(|state| state.problem = Some(e)),
        }
    }

    pub async fn read_history(&self) {
        let hours = self.state().range_hours;
        let read = heavy(words(&["history", "--hours", &hours.to_string()])).await.and_then(|t| parse::<History>(&t));
        if let Ok(h) = read { self.change(|s| if s.range_hours == hours { s.history = Some(h) }) }
    }

    /// Asks the copy that came with the app until the command is installed.
    pub async fn read_agents(&self) {
        let program = if self.state().is_missing() { bundled().unwrap_or_else(installed) } else { installed() };
        let list = command(program, words(&["agents", "--json"])).await.and_then(|t| parse(&t)).unwrap_or_default();
        self.change(|s| s.agents = list);
    }

    pub async fn set_range(&self, hours: u32) {
        self.change(|s| s.range_hours = hours);
        self.read_history().await;
    }

    // These are the user's own decisions, so they may touch any session's job. Each returns whether it worked, after
    // telling the user about a problem and reading Heavy again.

    async fn act(&self, arguments: Vec<String>) -> bool {
        let result = heavy(arguments).await;
        self.read_snapshot().await;
        if let Err(e) = &result { self.tell(&e.to_string()) }
        result.is_ok()
    }

    pub async fn approve(&self, job: &Job) -> bool {
        let ok = self.act(words(&["approve", &job.id.to_string()])).await;
        if ok && job.state == "parked" {
            let state = self.state();
            let session = state.session_names.get(&job.session).map_or("its session", |s| s);
            self.tell(&format!("Approved, but nothing is standing by to start it. Tell {session}: “resume heavy job {}”.", job.id));
        }
        ok
    }
    pub async fn move_up(&self, job: &Job) -> bool { self.act(words(&["bump", &job.id.to_string()])).await }
    pub async fn cancel(&self, job: &Job) -> bool { self.act(words(&["cancel", &job.id.to_string(), "--user-said-so"])).await }
    pub async fn turn(&self, on: bool) -> bool { self.act(words(if on { &["on"] } else { &["off", "--user-said-so"] })).await }
    pub async fn keep_free(&self, gb: u32) -> bool { self.act(words(&["reserve", &format!("{gb}G")])).await }

    /// Heavy won't close this emulator or lend it out any more.
    pub async fn keep(&self, udid: &str) -> bool { self.act(words(&["sim", "keep", udid])).await }

    /// Adds Heavy to these agents or takes it out, and remembers the answer.
    pub async fn use_agents(&self, keys: &[String], on: bool) -> bool {
        if keys.is_empty() { return true }
        let mut a = words(&["agents", if on { "on" } else { "off" }]);
        a.extend_from_slice(keys);
        a.push("--user-said-so".into());
        let ok = self.act(a).await;
        self.read_agents().await;
        ok
    }

    /// Installs or updates the command from the copy that came with the app. `agents` is the user's choice; without
    /// one, only the agents already using Heavy are refreshed.
    pub async fn set_up(&self, agents: Option<Vec<String>>) -> bool {
        let Some(program) = bundled().filter(|_| !self.state().setting_up) else { return false };
        self.change(|s| s.setting_up = true);
        let mut a = words(&["install"]);
        if let Some(keys) = agents { a.extend(words(&["--agents", &keys.join(","), "--user-said-so"])) }
        let result = command(program, a).await;
        self.read_snapshot().await;
        self.read_agents().await;
        self.change(|s| s.setting_up = false);
        if let Err(e) = &result { self.tell(&e.to_string()) }
        result.is_ok()
    }
}
