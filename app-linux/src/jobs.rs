//! Jobs that run, wait or have ended, the open Android emulators, and the buttons for the user's own decisions about them.
use crate::data::{Job, Simulator};
use crate::monitor::Monitor;
use crate::style::{label, memory_text, time_text};
use adw::prelude::*;
use gtk::{glib, pango};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// All that a job's row shows. A row changes only when this does.
#[derive(Clone, Debug, PartialEq)]
struct Shown { job: Job, session: Option<String>, can_move_up: bool }

/// The wording and icon for a job's state.
fn state(job: &Job) -> (String, &'static str) {
    let (text, icon) = match job.state.as_str() {
        "running" => ("Running", "media-playback-start-symbolic"),
        "serving" => ("Staying open", "media-playlist-repeat-symbolic"),
        "lingering" => ("Closing down", "content-loading-symbolic"),
        "queued" if !job.asked || job.approved => ("Waiting", "document-open-recent-symbolic"),
        "parked" if !job.asked => ("Stopped waiting: its session has to act", "dialog-warning-symbolic"),
        "queued" | "parked" => ("Needs your decision", "dialog-question-symbolic"),
        "done" => ("Finished", "object-select-symbolic"),
        "failed" => return (format!("Failed, exit code {}", job.code.unwrap_or(1)), "dialog-error-symbolic"),
        "lost" => ("Stopped while waiting", "weather-clear-night-symbolic"),
        _ => ("Cancelled", "action-unavailable-symbolic"),
    };
    (text.into(), icon)
}

fn has_buttons(job: &Job) -> bool { job.is_waiting() || matches!(job.state.as_str(), "running" | "serving" | "lingering") }

/// The job that a queued one could be moved in front of, if it isn't first already.
fn next_in_line<'a>(jobs: impl IntoIterator<Item = &'a Job>) -> Option<i64> {
    jobs.into_iter().find(|j| j.state == "queued").map(|j| j.id)
}

fn can_move_up(job: &Job, next: Option<i64>) -> bool { job.state == "queued" && Some(job.id) != next }

pub fn view(monitor: &Rc<Monitor>) -> gtk::Widget {
    let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12)
        .margin_top(18).margin_bottom(24).margin_start(12).margin_end(12).build();
    // In the order they appear on the page.
    let running = Section::<Row>::new(&page, "Running", "Heavy isn’t running anything.");
    let waiting = Section::<Row>::new(&page, "Waiting", "Nothing is waiting.");
    let emulators = Rc::new(Section::<SimulatorRow>::new(&page, "Android emulators", "No emulators are open."));
    let finished = Section::<Row>::new(&page, "Finished, cancelled and expired", "No jobs yet.");
    let sections = Rc::new([running, waiting, finished]);
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never)
        .child(&adw::Clamp::builder().maximum_size(900).child(&page).build()).build();
    let bin = adw::BreakpointBin::builder().width_request(300).height_request(200).child(&scroll).build();
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth, 600.0, adw::LengthUnit::Sp));
    narrow.connect_apply(glib::clone!(#[strong] sections, #[strong] emulators, move |_| {
        sections.iter().for_each(|s| s.set_narrow(true));
        emulators.set_narrow(true);
    }));
    narrow.connect_unapply(glib::clone!(#[strong] sections, #[strong] emulators, move |_| {
        sections.iter().for_each(|s| s.set_narrow(false));
        emulators.set_narrow(false);
    }));
    bin.add_breakpoint(narrow);

    let m = Rc::downgrade(monitor);
    monitor.watch(&bin, move |_, s| {
        let Some(m) = m.upgrade() else { return };
        let (waiting, running): (Vec<&Job>, Vec<&Job>) = s.snapshot.active.iter().partition(|j| j.is_waiting());
        for (section, jobs) in sections.iter().zip([running, waiting, s.snapshot.recent.iter().collect()]) {
            let next = next_in_line(jobs.iter().copied());
            section.show(&m, jobs.into_iter().map(|job| Shown {
                session: s.session_names.get(&job.session).cloned(),
                can_move_up: can_move_up(job, next),
                job: job.clone(),
            }).collect());
        }
        emulators.show(&m, s.snapshot.simulators.clone());
    });
    bin.upcast()
}

/// A row that a section keeps for as long as its job or emulator is there.
trait Line {
    type Shown;
    fn new(monitor: &Rc<Monitor>, shown: &Self::Shown) -> Rc<Self>;
    fn is_for(&self, shown: &Self::Shown) -> bool;
    fn widget(&self) -> &gtk::ListBoxRow;
    fn show(&self, shown: Self::Shown);
    fn set_narrow(&self, narrow: bool);
}

struct Section<L> { list: gtk::ListBox, rows: RefCell<Vec<Rc<L>>>, narrow: Cell<bool> }

impl<L: Line> Section<L> {
    fn new(page: &gtk::Box, title: &str, empty: &str) -> Self {
        let heading = label(title, &["heading"]);
        heading.set_margin_top(6);
        page.append(&heading);
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        list.update_relation(&[gtk::accessible::Relation::LabelledBy(&[heading.upcast_ref()])]);
        let none = label(empty, &["dim-label"]);
        none.set_wrap(true);
        for set in [gtk::Label::set_margin_top, gtk::Label::set_margin_bottom, gtk::Label::set_margin_start, gtk::Label::set_margin_end] {
            set(&none, 12);
        }
        list.set_placeholder(Some(&none));
        page.append(&list);
        Section { list, rows: RefCell::default(), narrow: Cell::new(false) }
    }

    fn set_narrow(&self, narrow: bool) {
        self.narrow.set(narrow);
        self.rows.borrow().iter().for_each(|r| r.set_narrow(narrow));
    }

    /// Keeps the rows of what is still here, so that focus and scrolling survive.
    fn show(&self, monitor: &Rc<Monitor>, items: Vec<L::Shown>) {
        let mut rows = self.rows.borrow_mut();
        rows.retain(|r| {
            let keep = items.iter().any(|shown| r.is_for(shown));
            if !keep { self.list.remove(r.widget()) }
            keep
        });
        for (i, shown) in items.into_iter().enumerate() {
            match rows.iter().position(|r| r.is_for(&shown)) {
                Some(at) if at == i => {}
                Some(at) => {
                    let row = rows.remove(at);
                    self.list.remove(row.widget());
                    self.list.insert(row.widget(), i as i32);
                    rows.insert(i, row);
                }
                None => {
                    let row = L::new(monitor, &shown);
                    row.set_narrow(self.narrow.get());
                    self.list.insert(row.widget(), i as i32);
                    rows.insert(i, row);
                }
            }
            rows[i].show(shown);
        }
    }
}

/// What every row is made of: an icon, and two columns that go under each other in a narrow window.
struct Frame { row: gtk::ListBoxRow, body: gtk::Box, columns: gtk::Box, icon: gtk::Image }

impl Frame {
    fn new(texts: &[&gtk::Label], end: &gtk::Box) -> Self {
        let left = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).hexpand(true).build();
        for l in texts { left.append(*l) }
        let columns = gtk::Box::builder().spacing(12).hexpand(true).build();
        columns.append(&left);
        columns.append(end);
        let icon = gtk::Image::builder().css_classes(["dim-label"]).valign(gtk::Align::Start).margin_top(2)
            .accessible_role(gtk::AccessibleRole::Presentation).build();
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        line.append(&icon);
        line.append(&columns);
        let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8)
            .margin_top(10).margin_bottom(10).margin_start(12).margin_end(12).build();
        body.append(&line);
        let row = gtk::ListBoxRow::builder().activatable(false).child(&body).build();
        Frame { row, body, columns, icon }
    }
}

fn small() -> gtk::Label { label("", &["caption", "dim-label"]) }

/// Small text below the name, on two lines at most.
fn small_wrapping() -> gtk::Label {
    let l = small();
    l.set_ellipsize(pango::EllipsizeMode::End);
    l.set_wrap(true);
    l.set_wrap_mode(pango::WrapMode::WordChar);
    l.set_lines(2);
    l
}

/// Text that may be cut short, so the tooltip has all of it.
fn set_text(l: &gtk::Label, text: &str) {
    l.set_label(text);
    l.set_tooltip_text(Some(text).filter(|t| !t.is_empty()));
}

struct Row {
    id: i64,
    shown: RefCell<Option<Shown>>,
    narrow: Cell<bool>,
    row: gtk::ListBoxRow,
    columns: gtk::Box,
    right: [gtk::Label; 3],
    icon: gtk::Image,
    name: gtk::Label,
    place: gtk::Label,
    note: gtk::Label,
    buttons: gtk::Box,
    approve: gtk::Button,
    approved: gtk::Label,
    move_up: gtk::Button,
    cancel: gtk::Button,
    spinner: gtk::Spinner,
}

impl Line for Row {
    type Shown = Shown;

    fn new(monitor: &Rc<Monitor>, shown: &Shown) -> Rc<Self> {
        let (name, place, note) = (label("", &[]), small(), small_wrapping());
        for l in [&name, &place] { l.set_ellipsize(pango::EllipsizeMode::End) }
        let right = [label("", &[]), small(), small()];
        let end = gtk::Box::new(gtk::Orientation::Vertical, 2);
        for l in &right { end.append(l) }
        let Frame { row, body, columns, icon } = Frame::new(&[&name, &place, &note], &end);

        let button = |text: &str| gtk::Button::builder().label(text).can_shrink(true).valign(gtk::Align::Center).build();
        let (approve, move_up, cancel) = (button("Run anyway…"), button("Move to front"), button(""));
        let approved = small();
        approved.set_label("Approved by you");
        approved.set_ellipsize(pango::EllipsizeMode::End);
        let spinner = gtk::Spinner::builder().visible(false).build();
        let buttons = gtk::Box::builder().spacing(6).build();
        for w in [approve.upcast_ref::<gtk::Widget>(), approved.upcast_ref(), move_up.upcast_ref(), cancel.upcast_ref(), spinner.upcast_ref()] {
            buttons.append(w);
        }
        body.append(&buttons);

        let me = Rc::new(Row {
            id: shown.job.id, shown: RefCell::new(None), narrow: Cell::new(false), row, columns, right, icon, name, place, note,
            buttons, approve, approved, move_up, cancel, spinner,
        });
        me.approve.connect_clicked(glib::clone!(#[weak] me, #[strong] monitor, move |_| me.confirm(&monitor, true)));
        me.cancel.connect_clicked(glib::clone!(#[weak] me, #[strong] monitor, move |_| me.confirm(&monitor, false)));
        me.move_up.connect_clicked(glib::clone!(#[weak] me, #[strong] monitor, move |_| {
            let (Some(job), monitor) = (me.job(), monitor.clone()) else { return };
            glib::spawn_future_local(async move {
                me.set_working(true);
                monitor.move_up(&job).await;
                me.set_working(false);
            });
        }));
        me
    }

    fn is_for(&self, shown: &Shown) -> bool { self.id == shown.job.id }
    fn widget(&self) -> &gtk::ListBoxRow { &self.row }

    fn show(&self, shown: Shown) {
        if self.shown.borrow().as_ref() == Some(&shown) { return }
        let job = &shown.job;
        let (text, icon) = state(job);
        let name = format!("{}  #{}", job.name, job.id);
        let place = [shown.session.as_deref().unwrap_or_default(), job.folder()].into_iter().filter(|s| !s.is_empty())
            .collect::<Vec<_>>().join(" · ");
        let memory = format!("asked for {}, peaked at {}", memory_text(job.mem_mb), memory_text(job.peak_mb));
        let time = time_text(job.ended.or(job.started).unwrap_or(job.submitted));
        self.row.update_property(&[gtk::accessible::Property::Label(
            &[&name, &text, &place, &job.note, &memory, &time].into_iter().filter(|s| !s.is_empty()).map(|s| s.as_str())
                .collect::<Vec<_>>().join(", "))]);
        self.icon.set_icon_name(Some(icon));
        for (l, t) in [(&self.name, &name), (&self.place, &place), (&self.note, &job.note)] { set_text(l, t) }
        self.note.set_visible(!job.note.is_empty());
        for (l, t) in self.right.iter().zip([&text, &memory, &time]) { l.set_label(t) }

        let waiting = job.is_waiting();
        self.buttons.set_visible(has_buttons(job));
        self.approve.set_visible(waiting && !job.approved);
        self.approved.set_visible(waiting && job.approved);
        self.move_up.set_visible(shown.can_move_up);
        self.cancel.set_label(if waiting { "Cancel…" } else { "Stop…" });
        self.shown.replace(Some(shown));
        self.stack_buttons();
    }

    /// In a narrow window the state, memory and time go under the name, and three buttons go under each other.
    fn set_narrow(&self, narrow: bool) {
        self.columns.set_orientation(if narrow { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal });
        self.columns.set_spacing(if narrow { 2 } else { 12 });
        self.buttons.set_margin_start(if narrow { 0 } else { 28 });
        self.narrow.set(narrow);
        self.stack_buttons();
        for l in &self.right {
            l.set_wrap(narrow);
            l.set_xalign(if narrow { 0.0 } else { 1.0 });
            l.set_justify(if narrow { gtk::Justification::Left } else { gtk::Justification::Right });
        }
    }
}

impl Row {
    fn job(&self) -> Option<Job> { self.shown.borrow().as_ref().map(|s| s.job.clone()) }

    fn stack_buttons(&self) {
        let stacked = self.narrow.get() && self.shown.borrow().as_ref().is_some_and(|s| s.can_move_up);
        self.buttons.set_orientation(if stacked { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal });
    }

    fn set_working(&self, working: bool) {
        for b in [&self.approve, &self.move_up, &self.cancel] { b.set_sensitive(!working) }
        self.spinner.set_visible(working);
        self.spinner.set_spinning(working);
    }

    /// Asks first, then acts on the job that was asked about, wherever it is in the list by then.
    fn confirm(self: &Rc<Self>, monitor: &Rc<Monitor>, approve: bool) {
        let (Some(mut job), Some(window)) = (self.job(), self.row.root()) else { return };
        let (me, monitor) = (self.clone(), monitor.clone());
        glib::spawn_future_local(async move {
            loop {
                let dialog = if approve { approve_dialog(&job, monitor.state().snapshot.available_mb) } else { cancel_dialog(&job) };
                if dialog.choose_future(&window).await != "yes" { return }
                let was_waiting = job.is_waiting();
                if let Some(now) = monitor.state().snapshot.active.iter().find(|j| j.id == job.id) { job = now.clone() }
                // It started while the question was open: stopping it can lose work, so that is a new question.
                if approve || job.is_waiting() == was_waiting { break }
            }
            me.set_working(true);
            if approve { monitor.approve(&job).await } else { monitor.cancel(&job).await };
            me.set_working(false);
        });
    }
}

struct SimulatorRow {
    udid: String,
    shown: RefCell<Option<Simulator>>,
    row: gtk::ListBoxRow,
    columns: gtk::Box,
    name: gtk::Label,
    text: gtk::Label,
    keep: gtk::Button,
    memory: gtk::Label,
}

impl Line for SimulatorRow {
    type Shown = Simulator;

    fn new(monitor: &Rc<Monitor>, shown: &Simulator) -> Rc<Self> {
        let (name, text, memory) = (label("", &[]), small_wrapping(), label("", &["numeric"]));
        name.set_ellipsize(pango::EllipsizeMode::End);
        let keep = gtk::Button::builder().label("Keep for me").can_shrink(true).valign(gtk::Align::Center)
            .tooltip_text("Heavy won’t close this emulator or lend it to another session").build();
        let end = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        end.append(&keep);
        end.append(&memory);
        let Frame { row, columns, icon, .. } = Frame::new(&[&name, &text], &end);
        icon.set_icon_name(Some("phone-symbolic"));

        let me = Rc::new(SimulatorRow { udid: shown.udid.clone(), shown: RefCell::new(None), row, columns, name, text, keep, memory });
        me.keep.connect_clicked(glib::clone!(#[weak] me, #[strong] monitor, move |_| {
            let monitor = monitor.clone();
            glib::spawn_future_local(async move {
                me.keep.set_sensitive(false);
                monitor.keep(&me.udid).await;
                me.keep.set_sensitive(true);
            });
        }));
        me
    }

    fn is_for(&self, shown: &Simulator) -> bool { self.udid == shown.udid }
    fn widget(&self) -> &gtk::ListBoxRow { &self.row }

    fn show(&self, shown: Simulator) {
        if self.shown.borrow().as_ref() == Some(&shown) { return }
        let (name, memory) = (format!("{} ({})", shown.name, shown.os), memory_text(shown.mb));
        self.row.update_property(&[gtk::accessible::Property::Label(&[name.as_str(), &shown.text, &memory].join(", "))]);
        set_text(&self.name, &name);
        set_text(&self.text, &shown.text);
        self.memory.set_label(&memory);
        self.keep.set_visible(shown.can_keep());
        self.shown.replace(Some(shown));
    }

    /// In a narrow window the button and memory go under the text.
    fn set_narrow(&self, narrow: bool) {
        self.columns.set_orientation(if narrow { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal });
        self.columns.set_spacing(if narrow { 6 } else { 12 });
    }
}

/// Escape, Enter and closing it all mean no.
fn question(title: &str, text: &str, no: &str, yes: &str) -> adw::AlertDialog {
    let d = adw::AlertDialog::new(Some(title), Some(text));
    d.add_responses(&[("no", no), ("yes", yes)]);
    d.set_default_response(Some("no"));
    d.set_close_response("no");
    d
}

fn approve_dialog(job: &Job, available_mb: f64) -> adw::AlertDialog {
    question(&format!("Run {} without waiting for memory?", job.name),
        &format!("It asked for {}, and {} is available. Your computer may slow down. It still waits for any job that is already running.",
            memory_text(job.mem_mb), memory_text(available_mb)), "Cancel", "Run anyway")
}

fn cancel_dialog(job: &Job) -> adw::AlertDialog {
    let d = if job.is_waiting() {
        question(&format!("Cancel {}?", job.name), "It won’t run. Its session will be told.", "Keep it", "Cancel the job")
    } else {
        question(&format!("Stop {}?", job.name), "Anything it hasn’t saved will be lost.", "Keep it", "Stop the job")
    };
    d.set_response_appearance("yes", adw::ResponseAppearance::Destructive);
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: i64, state: &str) -> Job {
        Job { id, name: "cargo build".into(), cwd: "/home/sam/webshop".into(), session: "s1".into(), state: state.into(), note: String::new(),
              mem_mb: 8192.0, peak_mb: 0.0, submitted: 0.0, started: None, ended: None, code: None, asked: false, approved: false, exclusive: false }
    }

    #[test]
    fn states_read_like_the_mac_app() {
        for (name, text) in [("running", "Running"), ("serving", "Staying open"), ("lingering", "Closing down"), ("queued", "Waiting"),
                             ("parked", "Stopped waiting: its session has to act"), ("done", "Finished"), ("failed", "Failed, exit code 1"),
                             ("lost", "Stopped while waiting"), ("cancelled", "Cancelled")] {
            assert_eq!(state(&job(1, name)).0, text);
        }
        assert_eq!(state(&Job { code: Some(137), ..job(1, "failed") }).0, "Failed, exit code 137");
        for name in ["queued", "parked"] {
            assert_eq!(state(&Job { asked: true, ..job(1, name) }).0, "Needs your decision");
        }
        assert_eq!(state(&Job { asked: true, approved: true, ..job(1, "queued") }).0, "Waiting");
    }

    #[test]
    fn only_queued_jobs_behind_another_can_move_to_the_front() {
        let jobs = [job(1, "parked"), job(2, "queued"), job(3, "queued"), job(4, "parked")];
        let next = next_in_line(&jobs);
        assert_eq!(next, Some(2));
        assert_eq!(jobs.iter().filter(|j| can_move_up(j, next)).map(|j| j.id).collect::<Vec<_>>(), [3]);
        assert!(!can_move_up(&job(5, "running"), None));
    }

    #[test]
    fn only_unfinished_jobs_have_buttons() {
        for s in ["queued", "parked", "running", "serving", "lingering"] { assert!(has_buttons(&job(1, s)), "{s}") }
        for s in ["done", "failed", "lost", "cancelled"] { assert!(!has_buttons(&job(1, s)), "{s}") }
    }
}
