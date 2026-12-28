//! The first screen: memory now, what needs the user, and who uses the most.
use crate::data::{Group, Kind};
use crate::monitor::{Monitor, State};
use crate::{chart, style};
use gtk::{glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const TOP: usize = 8;

pub fn view(monitor: &Rc<Monitor>) -> gtk::Widget {
    let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(16)
        .margin_top(16).margin_bottom(16).margin_start(13).margin_end(13).build();
    page.append(&tiles(monitor));
    let memory = style::card("Memory over time");
    memory.append(&chart::chart(monitor, 220));
    // A FlowBox pads its children by 3, so this lines the cards up with the tiles.
    for card in [attention(monitor), memory.upcast(), top_users(monitor)] {
        card.set_margin_start(3);
        card.set_margin_end(3);
        page.append(&card);
    }
    let clamp = adw::Clamp::builder().maximum_size(1200).child(&page).build();
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build().upcast()
}

fn tiles(monitor: &Rc<Monitor>) -> gtk::Widget {
    let flow = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).homogeneous(true)
        .min_children_per_line(2).max_children_per_line(5).column_spacing(12).row_spacing(12).build();
    let tile = |title: &str, detail: &str| {
        let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).width_request(136)
            .css_classes(["card", "heavy-card"]).build();
        let (value, icon, detail) = (style::label("", &["title-2", "numeric"]), gtk::Image::new(), style::label(detail, &["caption", "dim-label"]));
        icon.set_visible(false);
        value.set_ellipsize(gtk::pango::EllipsizeMode::End);
        detail.set_wrap(true);
        let line = gtk::Box::builder().spacing(6).build();
        line.append(&icon);
        line.append(&detail);
        b.append(&style::label(title, &["dim-label"]));
        b.append(&value);
        b.append(&line);
        flow.append(&gtk::FlowBoxChild::builder().focusable(false).child(&b).build());
        (value, icon, detail)
    };
    let (available, _, total) = tile("Available", "");
    let (pressure, icon, _) = tile("Memory pressure", "reported by Linux");
    let (ai, ..) = tile("Used by AI", "sessions, apps and jobs");
    let (swap, ..) = tile("Swap", "moved to disk");
    let (waiting, ..) = tile("Waiting", "jobs held by Heavy");
    icon.set_visible(true);
    monitor.watch(&flow, move |_, s| {
        let now = &s.snapshot;
        available.set_label(&style::memory_text(now.available_mb));
        total.set_label(&format!("of {}", style::memory_text(now.total_mb)));
        let (name, symbol, class) = style::level(now.pressure);
        pressure.set_label(name);
        icon.set_icon_name(Some(symbol));
        icon.set_css_classes(&[class]);
        ai.set_label(&style::memory_text(s.ai_mb() + 0.0)); // An empty sum is -0.
        swap.set_label(&style::memory_text(now.swap_mb));
        waiting.set_label(&now.active.iter().filter(|j| j.is_waiting()).count().to_string());
    });
    flow.upcast()
}

/// An icon and a sentence that wraps.
fn note(icon: &str, text: &str) -> (gtk::Box, gtk::Label) {
    let b = gtk::Box::builder().spacing(10).build();
    let label = style::label(text, &[]);
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.set_hexpand(true);
    b.append(&gtk::Image::builder().icon_name(icon).valign(gtk::Align::Start).build());
    b.append(&label);
    (b, label)
}

fn notes(s: &State) -> Vec<(&'static str, String)> {
    let mut list = vec![];
    if s.loaded && !s.snapshot.enabled {
        list.push(("system-shutdown-symbolic", "Heavy is off. Jobs start at once, without a memory check.".to_string()));
    }
    for j in s.snapshot.active.iter().filter(|j| j.asked && !j.approved && j.state != "running") {
        list.push(("dialog-question-symbolic", format!("{} (#{}) can’t start: {}", j.name, j.id, j.note)));
    }
    for g in s.groups(Kind::Session).filter(|g| g.skipped_heavy) {
        list.push(("dialog-warning-symbolic", format!("{} is using {} without going through Heavy", g.name, style::memory_text(g.loose_mb))));
    }
    list
}

fn and_list(names: &[&str]) -> String {
    match names {
        [rest @ .., a, b] if !rest.is_empty() => format!("{}, {a} and {b}", rest.join(", ")),
        _ => names.join(" and "),
    }
}

fn attention(monitor: &Rc<Monitor>) -> gtk::Widget {
    let card = style::card("Needs your attention");
    let list: RefCell<Option<gtk::Box>> = RefCell::default();
    let (undecided, names) = note("list-add-symbolic", "");
    let choose = gtk::Button::builder().label("Choose…").action_name("win.settings").build();
    let not_now = gtk::Button::builder().label("Not now").build();
    let buttons = gtk::Box::builder().spacing(8).margin_start(26).build();
    buttons.append(&choose);
    buttons.append(&not_now);
    card.append(&undecided);
    card.append(&buttons);

    not_now.connect_clicked(glib::clone!(#[strong] monitor, move |button| {
        glib::spawn_future_local(glib::clone!(#[strong] monitor, #[weak] button, async move {
            button.set_sensitive(false);
            let keys: Vec<String> = monitor.state().agents.iter().filter(|a| a.is_undecided()).map(|a| a.key.clone()).collect();
            monitor.use_agents(&keys, false).await;
            button.set_sensitive(true);
        }));
    }));
    let shown = RefCell::new(vec![]);
    monitor.watch(&card, move |card, s| {
        let now = notes(s);
        if *shown.borrow() != now {
            // A new box each time: GTK never lets one that was measured while empty grow with wrapped text.
            let fresh = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).visible(!now.is_empty()).build();
            for (icon, text) in &now { fresh.append(&note(icon, text).0) }
            card.insert_child_after(&fresh, card.first_child().as_ref());
            if let Some(old) = list.replace(Some(fresh)) { card.remove(&old) }
        }
        let new: Vec<&str> = s.agents.iter().filter(|a| a.is_undecided()).map(|a| a.name.as_str()).collect();
        names.set_label(&format!("These don’t use Heavy yet: {}", and_list(&new)));
        undecided.set_visible(!new.is_empty());
        buttons.set_visible(!new.is_empty());
        card.set_visible(!now.is_empty() || !new.is_empty());
        shown.replace(now);
    });
    card.upcast()
}

struct Bar { name: gtk::Label, area: gtk::DrawingArea, kind: gtk::Label, memory: gtk::Label, share: Rc<Cell<(f64, bool)>> }

impl Bar {
    fn new(grid: &gtk::Grid, row: i32) -> Self {
        let name = style::label("", &[]);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name.set_width_chars(10);
        name.set_max_width_chars(28);
        let share = Rc::new(Cell::new((0.0, false)));
        let area = gtk::DrawingArea::builder().hexpand(true).width_request(40).height_request(12).valign(gtk::Align::Center)
            .accessible_role(gtk::AccessibleRole::Presentation).build();
        area.set_draw_func(glib::clone!(#[strong] share, move |area, cr, width, height| {
            let (part, is_ai) = share.get();
            let (r, g, b) = style::rgb(if is_ai { style::AI } else { style::OTHER });
            let (w, h) = ((f64::from(width) * part).max(3.0), f64::from(height));
            let radius = (w / 2.0).min(4.0);
            if area.direction() == gtk::TextDirection::Rtl { cr.translate(f64::from(width) - w, 0.0) }
            let quarter = std::f64::consts::FRAC_PI_2;
            for (i, (x, y)) in [(w - radius, radius), (w - radius, h - radius), (radius, h - radius), (radius, radius)].into_iter().enumerate() {
                cr.arc(x, y, radius, quarter * (i as f64 - 1.0), quarter * i as f64);
            }
            cr.set_source_rgb(r, g, b);
            let _ = cr.fill();
        }));
        adw::StyleManager::default().connect_dark_notify(glib::clone!(#[weak] area, move |_| area.queue_draw()));
        let (kind, memory) = (style::label("", &["caption", "dim-label"]), style::label("", &["numeric"]));
        memory.set_xalign(1.0);
        grid.attach(&name, 0, row, 1, 1);
        grid.attach(&area, 1, row, 1, 1);
        grid.attach(&kind, 2, row, 1, 1);
        grid.attach(&memory, 3, row, 1, 1);
        Bar { name, area, kind, memory, share }
    }

    fn show(&self, group: Option<&&Group>, most: f64) {
        for w in [self.name.upcast_ref::<gtk::Widget>(), self.area.upcast_ref(), self.kind.upcast_ref(), self.memory.upcast_ref()] {
            w.set_visible(group.is_some());
        }
        let Some(g) = group else { return };
        let is_ai = g.kind != Kind::Other;
        self.name.set_label(&g.name);
        self.name.set_tooltip_text(Some(&g.name));
        self.kind.set_label(if is_ai { "AI" } else { "Not AI" });
        self.memory.set_label(&style::memory_text(g.mb));
        self.share.set((g.mb / most.max(1.0), is_ai));
        self.area.queue_draw();
    }
}

fn top_users(monitor: &Rc<Monitor>) -> gtk::Widget {
    let card = style::card("Using the most now");
    let grid = gtk::Grid::builder().column_spacing(12).row_spacing(8).build();
    card.append(&grid);
    let bars: Vec<Bar> = (0..TOP as i32).map(|row| Bar::new(&grid, row)).collect();
    monitor.watch(&card, move |card, s| {
        let mut groups: Vec<&Group> = s.snapshot.groups.iter().collect();
        groups.sort_by(|a, b| b.mb.total_cmp(&a.mb));
        let most = groups.first().map_or(1.0, |g| g.mb);
        for (i, bar) in bars.iter().enumerate() { bar.show(groups.get(i), most) }
        card.set_visible(!groups.is_empty());
    });
    card.upcast()
}
