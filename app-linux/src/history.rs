//! Memory over time, and what used the most.
use crate::data::{Kind, Peak};
use crate::{chart, monitor::Monitor, style};
use adw::prelude::*;
use gtk::{glib, pango};
use std::cell::RefCell;
use std::rc::Rc;

const RANGES: [(u32, &str); 4] = [(1, "1 hour"), (6, "6 hours"), (24, "24 hours"), (168, "7 days")];

pub fn view(monitor: &Rc<Monitor>) -> gtk::Widget {
    let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(16)
        .margin_top(16).margin_bottom(16).margin_start(16).margin_end(16).build();
    page.append(&ranges(monitor));
    let over_time = style::card("Memory over time");
    over_time.append(&chart::chart(monitor, 300));
    page.append(&over_time);
    let highest = style::card("Highest use in this period");
    highest.append(&peaks(monitor));
    page.append(&highest);
    let clamp = adw::Clamp::builder().maximum_size(1000).child(&page).build();
    gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build().upcast()
}

fn ranges(monitor: &Rc<Monitor>) -> gtk::Box {
    let b = gtk::Box::builder().css_classes(["linked"])
        .accessible_role(gtk::AccessibleRole::Group).build();
    b.update_property(&[gtk::accessible::Property::Label("Range")]);
    let mut buttons: Vec<gtk::ToggleButton> = vec![];
    for (hours, title) in RANGES {
        // As a child, the text gets less padding than a button's own label, so that all four fit a narrow window.
        let text = gtk::Label::builder().label(title).ellipsize(pango::EllipsizeMode::End).build();
        let button = gtk::ToggleButton::builder().child(&text).hexpand(true).build();
        button.set_group(buttons.first());
        button.connect_toggled(glib::clone!(#[strong] monitor, move |button| {
            if !button.is_active() || monitor.state().range_hours == hours { return }
            glib::spawn_future_local(glib::clone!(#[strong] monitor, async move { monitor.set_range(hours).await }));
        }));
        b.append(&button);
        buttons.push(button);
    }
    monitor.watch(&b, move |_, s| {
        for ((hours, _), button) in RANGES.iter().zip(&buttons) { if *hours == s.range_hours { button.set_active(true) } }
    });
    b
}

fn peaks(monitor: &Rc<Monitor>) -> gtk::Grid {
    let grid = gtk::Grid::builder().column_spacing(12).row_spacing(6).build();
    let shown: RefCell<Option<Vec<Peak>>> = RefCell::default();
    monitor.watch(&grid, move |grid, s| {
        let new = s.history.as_ref().map(|h| h.peaks.clone()).unwrap_or_default();
        if shown.borrow().as_ref() == Some(&new) { return }
        while let Some(old) = grid.first_child() { grid.remove(&old) }
        if new.is_empty() { grid.attach(&style::label("Nothing recorded yet", &["dim-label"]), 0, 0, 1, 1) }
        for (row, peak) in (0..).zip(&new) {
            let name = style::label(&peak.name, &[]);
            name.set_ellipsize(pango::EllipsizeMode::End);
            name.set_hexpand(true);
            name.set_tooltip_text(Some(&peak.name));
            let memory = style::label(&style::memory_text(peak.mb), &["numeric"]);
            memory.set_xalign(1.0);
            grid.attach(&name, 0, row, 1, 1);
            let kind = if peak.kind == Kind::Other { "Not AI" } else { "AI" };
            grid.attach(&style::label(kind, &["dim-label"]), 1, row, 1, 1);
            grid.attach(&style::label(&style::time_text(peak.time), &["dim-label", "numeric"]), 2, row, 1, 1);
            grid.attach(&memory, 3, row, 1, 1);
        }
        shown.replace(Some(new));
    });
    grid
}
