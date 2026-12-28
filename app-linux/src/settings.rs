//! The Settings dialog.
use crate::data::Agent;
use crate::monitor::{Monitor, State};
use crate::updates;
use adw::prelude::*;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

pub fn show(monitor: &Rc<Monitor>, parent: &gtk::Widget) {
    let page = adw::PreferencesPage::new();
    let agents = Rc::new(Agents {
        group: adw::PreferencesGroup::builder().title("Coding agents that use Heavy")
            .description("Restart open sessions after a change. An agent that is off can start big jobs without waiting \
                for memory.").build(),
        none: adw::ActionRow::builder().title("No coding agents found").css_classes(["dim-label"]).build(),
        rows: RefCell::default(),
        following: Cell::new(false),
        changing: Cell::new(false),
    });
    agents.group.add(&agents.none);
    let memory = Rc::new(Memory {
        group: adw::PreferencesGroup::builder().title("Memory").build(),
        row: adw::SpinRow::with_range(1.0, 1.0, 1.0),
        following: Cell::new(false),
        presses: Cell::new(0),
        saving: Cell::new(false),
    });
    memory.row.set_numeric(true);
    memory.group.add(&memory.row);
    memory.row.adjustment().connect_value_changed(glib::clone!(#[weak] memory, #[strong] monitor, move |_| {
        memory.pressed(&monitor)
    }));
    page.add(&agents.group);
    page.add(&memory.group);
    page.add(&updates_group(monitor));

    let dialog = adw::PreferencesDialog::builder().title("Settings").build();
    dialog.add(&page);
    // The watcher owns `agents` and `memory`, and goes away with the dialog.
    monitor.watch(&dialog, glib::clone!(#[weak] monitor, move |_, s| {
        agents.follow(&monitor, s);
        memory.follow(s);
    }));
    dialog.present(Some(parent));
    glib::spawn_future_local(glib::clone!(#[strong] monitor, async move { monitor.read_agents().await }));
}

/// What the user should know before choosing this agent.
pub fn about(agent: &Agent) -> String {
    if !agent.problem.is_empty() { return format!("Can’t be used yet: {}", agent.problem) }
    let untried = if agent.tried { "" } else { "Not fully tested yet" };
    [untried, &agent.note].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n")
}

fn can_change(agent: &Agent, changing: bool, missing: bool) -> bool {
    !changing && !missing && (agent.on || agent.problem.is_empty())
}

struct Agents {
    group: adw::PreferencesGroup,
    none: adw::ActionRow,
    rows: RefCell<Vec<(Agent, adw::SwitchRow)>>,
    /// Moving a switch to match Heavy must not count as the user pressing it.
    following: Cell<bool>,
    changing: Cell<bool>,
}

impl Agents {
    fn follow(self: &Rc<Self>, monitor: &Rc<Monitor>, s: &State) {
        let same = |a: &Agent, b: &Agent| Agent { on: b.on, declined: b.declined, ..a.clone() } == *b;
        let unchanged = {
            let rows = self.rows.borrow();
            rows.len() == s.agents.len() && rows.iter().zip(&s.agents).all(|((a, _), b)| same(a, b))
        };
        if !unchanged {
            for (_, row) in self.rows.take() { self.group.remove(&row) }
            *self.rows.borrow_mut() = s.agents.iter().map(|a| (a.clone(), self.row(monitor, a))).collect();
        }
        self.none.set_visible(s.agents.is_empty());
        self.following.set(true);
        for ((_, row), agent) in self.rows.borrow().iter().zip(&s.agents) {
            if !self.changing.get() { row.set_active(agent.on) }
            row.set_sensitive(can_change(agent, self.changing.get(), s.is_missing()));
        }
        self.following.set(false);
    }

    fn row(self: &Rc<Self>, monitor: &Rc<Monitor>, agent: &Agent) -> adw::SwitchRow {
        let row = adw::SwitchRow::builder().use_markup(false).title(&agent.name).title_lines(1).subtitle(about(agent)).build();
        let key = agent.key.clone();
        row.connect_active_notify(glib::clone!(#[weak(rename_to = me)] self, #[strong] monitor, move |row| {
            if me.following.get() { return }
            let (on, key) = (row.is_active(), key.clone());
            me.changing.set(true);
            me.follow(&monitor, &monitor.state());
            glib::spawn_future_local(glib::clone!(#[strong] monitor, async move {
                monitor.use_agents(&[key], on).await;
                me.changing.set(false);
                me.follow(&monitor, &monitor.state());
            }));
        }));
        self.group.add(&row);
        row
    }
}

struct Memory {
    group: adw::PreferencesGroup,
    row: adw::SpinRow,
    following: Cell<bool>,
    presses: Cell<u32>,
    saving: Cell<bool>,
}

impl Memory {
    fn follow(&self, s: &State) {
        self.group.set_visible(s.reserve_gb().is_some());
        self.row.set_sensitive(!s.is_missing());
        let Some(reserve) = s.reserve_gb() else { return };
        let total = (s.snapshot.total_mb / 1024.0).round() as u32;
        self.group.set_description(Some(&format!("Jobs run side by side until {} of {total} GB is in use. The rest wait. \
            A smaller number fits more jobs but leaves less for your own apps.", total.saturating_sub(reserve))));
        // The value changes only when the user has finished typing; until then the text differs from it.
        let typing = self.row.text().trim() != format!("{:.0}", self.row.value());
        if self.saving.get() || typing { return }
        self.following.set(true);
        self.row.adjustment().set_upper(most_to_keep(total, reserve).into());
        if self.row.value() != f64::from(reserve) { self.row.set_value(reserve.into()) }
        self.row.set_title(&title(reserve));
        self.following.set(false);
    }

    /// Tells Heavy once, shortly after the last press.
    fn pressed(self: &Rc<Self>, monitor: &Rc<Monitor>) {
        if self.following.get() { return }
        self.row.set_title(&title(self.row.value() as u32));
        self.presses.set(self.presses.get().wrapping_add(1));
        if self.saving.replace(true) { return }
        glib::spawn_future_local(glib::clone!(#[strong(rename_to = me)] self, #[strong] monitor, async move {
            loop {
                let seen = me.presses.get();
                glib::timeout_future(Duration::from_millis(700)).await;
                if me.presses.get() != seen { continue }
                let gb = me.row.value() as u32;
                if monitor.state().reserve_gb() != Some(gb) { monitor.keep_free(gb).await; }
                if me.presses.get() == seen { break }
            }
            me.saving.set(false);
            me.follow(&monitor.state());
        }));
    }
}

fn title(gb: u32) -> String { format!("Keep {gb} GB free") }
fn most_to_keep(total: u32, reserve: u32) -> u32 { (total / 2).max(reserve).max(1) }

fn updates_group(monitor: &Rc<Monitor>) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    let row = adw::SwitchRow::builder().title("Check GitHub for updates once a day").active(updates::is_automatic()).build();
    row.connect_active_notify(glib::clone!(#[strong] monitor, move |row| {
        // Going back after a failure calls this again, with nothing left to change.
        if row.is_active() == updates::is_automatic() { return }
        if let Err(e) = updates::set_automatic(row.is_active()) {
            monitor.tell(&format!("Couldn’t save this setting: {e}"));
            row.set_active(updates::is_automatic());
        }
    }));
    group.add(&row);
    group
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(on: bool, problem: &str, note: &str, tried: bool) -> Agent {
        Agent { key: "x".into(), name: "X".into(), note: note.into(), problem: problem.into(), on, declined: false, tried }
    }

    #[test]
    fn says_what_to_know_about_an_agent() {
        assert_eq!(about(&agent(false, "", "", true)), "");
        assert_eq!(about(&agent(false, "", "A note", false)), "Not fully tested yet\nA note");
        assert_eq!(about(&agent(false, "too old", "A note", false)), "Can’t be used yet: too old");
    }

    #[test]
    fn an_agent_with_a_problem_can_only_be_turned_off() {
        assert!(can_change(&agent(false, "", "", true), false, false));
        assert!(!can_change(&agent(false, "too old", "", true), false, false));
        assert!(can_change(&agent(true, "too old", "", true), false, false));
        assert!(!can_change(&agent(true, "", "", true), true, false));
        assert!(!can_change(&agent(true, "", "", true), false, true));
    }

    #[test]
    fn keeps_at_most_half_unless_more_was_chosen() {
        assert_eq!((most_to_keep(36, 8), most_to_keep(36, 20), most_to_keep(1, 0)), (18, 20, 1));
    }
}
