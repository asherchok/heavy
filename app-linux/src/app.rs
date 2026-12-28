//! The window: a sidebar of screens, and whichever one is chosen.
use crate::monitor::{Monitor, State};
use crate::{data, history, jobs, overview, processes, report, settings, setup, style, updates};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::Cell;
use std::rc::Rc;

pub const ID: &str = "com.asherchok.Heavy";

const SCREENS: [(&str, &str, &str); 5] = [
    ("overview", "Overview", "computer-symbolic"),
    ("ai", "AI work", "starred-symbolic"),
    ("other", "Everything else", "view-app-grid-symbolic"),
    ("jobs", "Jobs", "view-list-symbolic"),
    ("history", "History", "document-open-recent-symbolic"),
];

pub fn run() -> glib::ExitCode {
    let app = adw::Application::builder().application_id(ID).build();
    app.connect_startup(|_| {
        let css = gtk::CssProvider::new();
        css.load_from_string(style::CSS);
        if let Some(display) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
    });
    app.connect_activate(|app| match app.active_window() {
        Some(open) => open.present(),
        None => window(app, &Monitor::new()).present(),
    });
    app.run()
}

pub fn window(app: &adw::Application, monitor: &Rc<Monitor>) -> adw::ApplicationWindow {
    let window = adw::ApplicationWindow::builder().application(app).title("Heavy").icon_name(ID)
        .default_width(1040).default_height(760).width_request(360).height_request(400).build();

    let screens = gtk::Stack::new();
    for (name, view) in [("overview", overview::view(monitor)), ("ai", processes::ai_view(monitor)),
                         ("other", processes::other_view(monitor)), ("jobs", jobs::view(monitor)), ("history", history::view(monitor))] {
        screens.add_named(&view, Some(name));
    }
    let problem = adw::StatusPage::builder().icon_name("dialog-warning-symbolic").title("Can’t read Heavy").build();
    let spinner = gtk::Spinner::builder().spinning(true).width_request(32).height_request(32)
        .halign(gtk::Align::Center).valign(gtk::Align::Center).build();
    let body = gtk::Stack::new();
    body.add_named(&spinner, Some("loading"));
    body.add_named(&screens, Some("screens"));
    body.add_named(&setup::view(monitor), Some("setup"));
    body.add_named(&problem, Some("problem"));
    monitor.watch(&body, move |body, s| {
        if let Some(p) = &s.problem { problem.set_description(Some(&glib::markup_escape_text(&p.to_string()))) }
        body.set_visible_child_name(match &s.problem {
            Some(_) if s.is_missing() && data::bundled().is_some() => "setup",
            Some(_) => "problem",
            None if s.loaded => "screens",
            None => "loading",
        });
    });

    let content_bars = adw::ToolbarView::builder().content(&body).build();
    content_bars.add_top_bar(&adw::HeaderBar::new());
    let content = adw::NavigationPage::builder().title("Overview").child(&content_bars).build();

    let list = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
    for (_, title, icon) in SCREENS {
        let row = gtk::Box::builder().spacing(12).build();
        row.append(&gtk::Image::from_icon_name(icon));
        row.append(&style::label(title, &[]));
        list.append(&row);
    }
    let side = gtk::Box::new(gtk::Orientation::Vertical, 0);
    side.append(&gtk::ScrolledWindow::builder().vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).child(&list).build());
    let bottom = footer(monitor);
    side.append(&bottom);
    let menu = gio::Menu::new();
    for (text, action) in [("Settings", "win.settings"), ("Check for updates", "win.updates"), ("Report a problem", "win.report")] {
        menu.append(Some(text), Some(action));
    }
    let side_header = adw::HeaderBar::new();
    side_header.pack_end(&gtk::MenuButton::builder().icon_name("open-menu-symbolic").tooltip_text("Menu").primary(true).menu_model(&menu).build());
    let side_bars = adw::ToolbarView::builder().content(&side).build();
    side_bars.add_top_bar(&side_header);
    let split = adw::NavigationSplitView::builder().min_sidebar_width(200.0).max_sidebar_width(240.0)
        .sidebar(&adw::NavigationPage::builder().title("Heavy").child(&side_bars).build()).content(&content).build();
    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MaxWidth, 640.0, adw::LengthUnit::Sp));
    narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(narrow);

    list.connect_row_selected(glib::clone!(#[weak] screens, #[weak] content, move |_, row| {
        let Some((name, title, _)) = row.and_then(|r| SCREENS.get(r.index() as usize)) else { return };
        screens.set_visible_child_name(name);
        content.set_title(title);
    }));
    list.connect_row_activated(glib::clone!(#[weak] split, move |_, _| split.set_show_content(true)));
    split.set_show_content(true); // a narrow window opens on the screen, not on the list of them
    let first = std::env::var("HEAVY_APP_SCREEN").ok().and_then(|w| SCREENS.iter().position(|s| s.0 == w)).unwrap_or(0);
    let row = list.row_at_index(first as i32);
    list.select_row(row.as_ref());

    // Tab would otherwise go through the rows and open each one's screen; that's what the arrow keys are for.
    let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    keys.connect_key_pressed(glib::clone!(#[weak] bottom, #[weak] side_header, #[upgrade_or] glib::Propagation::Proceed, move |_, key, _, _| {
        let moved = match key {
            gtk::gdk::Key::Tab => bottom.child_focus(gtk::DirectionType::TabForward),
            gtk::gdk::Key::ISO_Left_Tab => side_header.child_focus(gtk::DirectionType::TabBackward),
            _ => false,
        };
        if moved { glib::Propagation::Stop } else { glib::Propagation::Proceed }
    }));
    list.add_controller(keys);

    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&split));
    window.set_content(Some(&toasts));
    if let Some(row) = row { window.connect_map(move |_| { row.grab_focus(); }); }

    let action = |name: &str, keys: &[&str], f: Box<dyn Fn(&gtk::Widget)>| {
        let a = gio::SimpleAction::new(name, None);
        a.connect_activate(glib::clone!(#[weak] window, move |_, _| f(window.upcast_ref())));
        window.add_action(&a);
        app.set_accels_for_action(&format!("win.{name}"), keys);
    };
    let m = monitor.clone();
    action("settings", &["<Control>comma"], Box::new(move |w| settings::show(&m, w)));
    action("updates", &[], Box::new(updates::check_and_tell));
    action("report", &[], Box::new(report::show));
    action("close", &["<Control>w", "<Control>q"], Box::new(|w| if let Some(w) = w.downcast_ref::<gtk::Window>() { w.close() }));

    monitor.on_notice(glib::clone!(#[weak] window, move |text| {
        let d = adw::AlertDialog::new(Some("Heavy"), Some(text));
        d.add_response("ok", "OK");
        d.present(Some(&window));
    }));
    updates::keep_checking(Rc::new(glib::clone!(#[weak] toasts, move |r: &updates::Release| {
        toasts.add_toast(adw::Toast::builder().title(format!("Heavy {} is available", r.version))
            .button_label("See it").action_name("win.updates").timeout(0).build());
    })));
    monitor.start();
    window
}

/// The switch, the cat and the version.
fn footer(monitor: &Rc<Monitor>) -> gtk::Widget {
    let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6)
        .margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).build();
    let row = gtk::Box::builder().spacing(8).halign(gtk::Align::Center).build();
    let (name, switch) = (style::label("Heavy is on", &[]), gtk::Switch::builder().valign(gtk::Align::Center).build());
    row.append(&name);
    row.append(&switch);
    let cat = style::chunky(96);
    let version = gtk::Label::builder().label(format!("Heavy {}", style::VERSION)).css_classes(["caption"]).build();
    let mismatch = gtk::Label::builder().wrap(true).justify(gtk::Justification::Center).css_classes(["caption", "warning"]).build();
    let update = gtk::Button::builder().label("Update the heavy command").build();
    for w in [row.upcast_ref::<gtk::Widget>(), cat.upcast_ref(), version.upcast_ref(), mismatch.upcast_ref(), update.upcast_ref()] { b.append(w) }

    // Moving the switch to match Heavy must not count as the user pressing it.
    let following = Rc::new(Cell::new(false));
    switch.connect_active_notify(glib::clone!(#[strong] monitor, #[strong] following, move |switch| {
        if following.get() { return }
        let on = switch.is_active();
        glib::spawn_future_local(glib::clone!(#[strong] monitor, #[weak] switch, #[strong] following, async move {
            switch.set_sensitive(false);
            monitor.turn(on).await;
            following.set(true);
            switch.set_active(monitor.state().snapshot.enabled);
            following.set(false);
            switch.set_sensitive(true);
        }));
    }));
    update.connect_clicked(glib::clone!(#[strong] monitor, move |_| {
        glib::spawn_future_local(glib::clone!(#[strong] monitor, async move { monitor.set_up(None).await; }));
    }));
    monitor.watch(&b, move |_, s: &Rc<State>| {
        let on = s.snapshot.enabled;
        name.set_label(if on || !s.loaded { "Heavy is on" } else { "Heavy is off" });
        row.set_visible(!s.is_missing());
        row.set_sensitive(s.loaded && s.problem.is_none());
        following.set(true);
        switch.set_active(on);
        following.set(false);
        cat.set_opacity(if on || !s.loaded { 1.0 } else { 0.35 });
        let other = s.snapshot.version.as_deref().filter(|v| *v != style::VERSION);
        let can_update = other.is_some_and(|v| updates::is_older(v, style::VERSION)) && data::bundled().is_some();
        mismatch.set_visible(other.is_some() && !can_update);
        mismatch.set_label(&format!("The heavy command is {}. Install Heavy again so they match.", other.unwrap_or_default()));
        update.set_visible(can_update);
        update.set_sensitive(!s.setting_up);
    });
    b.upcast()
}
