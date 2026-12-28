//! Who is using memory, down to single processes.
use crate::data::{Group, Kind};
use crate::monitor::{Monitor, State};
use crate::style;
use adw::prelude::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub fn ai_view(monitor: &Rc<Monitor>) -> gtk::Widget {
    page(&[section(monitor, "Sessions", "No AI sessions are running.", |s| s.groups(Kind::Session).collect()),
           section(monitor, "AI apps", "No AI apps are running.", |s| s.groups(Kind::AiApp).collect())])
}

pub fn other_view(monitor: &Rc<Monitor>) -> gtk::Widget {
    page(&[section(monitor, "Programs", "Nothing over 50 MB.", |s| s.groups(Kind::Other).filter(|g| g.mb >= 50.0).collect())])
}

fn page(sections: &[adw::PreferencesGroup]) -> gtk::Widget {
    let page = adw::PreferencesPage::new();
    for s in sections { page.add(s) }
    page.upcast()
}

/// Rows are kept by group id and updated in place, so that open ones stay open.
fn section(monitor: &Rc<Monitor>, title: &str, empty: &str, pick: fn(&State) -> Vec<&Group>) -> adw::PreferencesGroup {
    let total = gtk::Label::builder().css_classes(["numeric", "dim-label"]).build();
    let nothing = gtk::Label::builder().label(empty).css_classes(["dim-label"])
        .margin_top(16).margin_bottom(16).margin_start(12).margin_end(12).build();
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"])
        .overflow(gtk::Overflow::Hidden).build();
    list.set_placeholder(Some(&nothing));
    let order: Rc<RefCell<Vec<String>>> = Rc::default();
    let places = order.clone();
    list.set_sort_func(move |a, b| {
        let place = |row: &gtk::ListBoxRow| places.borrow().iter().position(|id| *id == row.widget_name());
        place(a).cmp(&place(b)).into()
    });
    let section = adw::PreferencesGroup::builder().title(title).header_suffix(&total).build();
    section.add(&list);

    let rows: RefCell<HashMap<String, GroupRow>> = RefCell::default();
    monitor.watch(&section, move |_, s| {
        let groups = pick(s);
        total.set_label(&style::memory_text(groups.iter().map(|g| g.mb).sum::<f64>() + 0.0)); // An empty sum is -0.
        let ids: Vec<String> = groups.iter().map(|g| g.id.clone()).collect();
        let mut rows = rows.borrow_mut();
        rows.retain(|id, r| {
            let stays = ids.contains(id);
            if !stays { list.remove(&r.row) }
            stays
        });
        let moved = order.replace(ids) != *order.borrow();
        for g in groups {
            rows.entry(g.id.clone()).or_insert_with(|| {
                let r = GroupRow::new(&g.id);
                list.append(&r.row);
                r
            }).show(g);
        }
        if moved { list.invalidate_sort() }
    });
    section
}

struct GroupRow { row: adw::ExpanderRow, memory: gtk::Label, warning: gtk::Image, lines: Vec<(adw::ActionRow, gtk::Label)> }

fn memory_label() -> gtk::Label { gtk::Label::builder().css_classes(["numeric"]).build() }

impl GroupRow {
    fn new(id: &str) -> Self {
        let row = adw::ExpanderRow::builder().name(id).use_markup(false).title_lines(1).build();
        let warning = gtk::Image::builder().icon_name("dialog-warning-symbolic").css_classes(["warning"])
            .tooltip_text("Skipped Heavy").accessible_role(gtk::AccessibleRole::Presentation).build();
        let memory = memory_label();
        row.add_suffix(&warning);
        row.add_suffix(&memory);
        GroupRow { row, memory, warning, lines: vec![] }
    }

    fn show(&mut self, g: &Group) {
        self.row.set_title(&g.name);
        self.row.set_subtitle(&about(g));
        self.memory.set_label(&style::memory_text(g.mb));
        self.warning.set_visible(g.skipped_heavy);

        let more = g.count.saturating_sub(g.processes.len());
        let wanted = g.processes.len() + usize::from(more > 0);
        while self.lines.len() > wanted { if let Some((old, _)) = self.lines.pop() { self.row.remove(&old) } }
        while self.lines.len() < wanted {
            // Wraps: ellipsized, GTK warns about names shorter than the dots, such as “ld”.
            let line = adw::ActionRow::builder().use_markup(false).build();
            let memory = memory_label();
            memory.add_css_class("dim-label");
            line.add_suffix(&memory);
            self.row.add_row(&line);
            self.lines.push((line, memory));
        }
        for ((line, memory), p) in self.lines.iter().zip(&g.processes) {
            let job = p.job.map(|j| format!(" · Heavy job #{j}")).unwrap_or_default();
            line.set_title(&p.name);
            line.set_subtitle(&format!("PID {}{job}", p.pid));
            memory.set_label(&style::memory_text(p.mb));
        }
        if let Some((line, memory)) = self.lines.last().filter(|_| more > 0) {
            line.set_title(&format!("and {more} smaller ones"));
            line.set_subtitle("");
            memory.set_label("");
        }
    }
}

/// What the row says under the name: the session, how many processes, and how its jobs were started.
fn about(g: &Group) -> String {
    let mut parts: Vec<String> = vec![];
    if let Some(s) = &g.session { parts.extend([s.agent.clone(), s.status.clone(), crate::data::last_part(&s.cwd).to_string()]) }
    parts.push(if g.count == 1 { "1 process".into() } else { format!("{} processes", g.count) });
    parts.retain(|p| !p.is_empty());
    let mut text = parts.join(" · ");
    let mut heavy = vec![];
    if g.job_mb > 0.0 { heavy.push(format!("{} through Heavy", style::memory_text(g.job_mb))) }
    if g.skipped_heavy { heavy.push(format!("{} skipped Heavy", style::memory_text(g.loose_mb))) }
    if !heavy.is_empty() { text = format!("{text}\n{}", heavy.join(" · ")) }
    text
}
