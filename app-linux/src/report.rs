//! Makes a problem report the user can read, edit and save. It never sends anything.
use crate::{monitor, style};
use adw::prelude::*;
use gtk::{gio, glib};

pub fn show(parent: &gtk::Widget) {
    let (note, note_box) = editor("What went wrong?", 72);
    let when = adw::ComboRow::builder().title("When?")
        .model(&gtk::StringList::new(&["In the last 2 hours", "Around a certain time"])).build();
    let now = glib::DateTime::now_local().map_or((12, 0), |t| (t.hour(), t.minute()));
    let (hour, minute) = (clock_part("Hour", 23, now.0), clock_part("Minute", 59, now.1));
    let time = adw::ActionRow::builder().title("Time").build();
    time.add_suffix(&hour);
    time.add_suffix(&gtk::Label::new(Some(":")));
    time.add_suffix(&minute);
    when.bind_property("selected", &time, "visible").transform_to(|_, chosen: u32| Some(chosen == 1)).sync_create().build();
    let rows = adw::PreferencesGroup::new();
    rows.add(&when);
    rows.add(&time);

    let make = gtk::Button::builder().label("Make report").halign(gtk::Align::End).css_classes(["suggested-action"]).build();
    let problem = gtk::Box::builder().spacing(8).visible(false).build();
    let problem_text = wrapped("", &["error"]);
    problem.append(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
    problem.append(&problem_text);

    let result = column();
    result.set_visible(false);
    result.append(&wrapped("Read it through before you share it. You can edit it here.", &["heading"]));
    let (report, report_box) = editor("Report", 260);
    report.set_monospace(true);
    result.append(&report_box);
    let (copy, save) = (gtk::Button::with_label("Copy"), gtk::Button::with_label("Save…"));
    let buttons = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
    buttons.append(&copy);
    buttons.append(&save);
    result.append(&buttons);

    let content = column();
    for side in ["margin-top", "margin-bottom", "margin-start", "margin-end"] { content.set_property(side, 18) }
    let ask = gtk::Box::new(gtk::Orientation::Vertical, 6);
    ask.append(&style::label("What went wrong?", &["heading"]));
    ask.append(&wrapped("What you expected, and what happened instead", &["dim-label", "caption"]));
    ask.append(&note_box);
    content.append(&ask);
    content.append(&rows);
    content.append(&wrapped("Names, folders, commands and chats are left out. Nothing is sent.", &["dim-label"]));
    content.append(&make);
    content.append(&problem);
    content.append(&result);

    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true).child(&content).build()));
    let bars = adw::ToolbarView::builder().content(&toasts).build();
    bars.add_top_bar(&adw::HeaderBar::new());
    let dialog = adw::Dialog::builder().title("Report a problem").content_width(600).child(&bars).default_widget(&make)
        .focus_widget(&note).build();

    // The dialog doesn't grow by itself when more is shown.
    let fit = glib::clone!(#[weak] dialog, #[weak] bars, move || {
        dialog.set_content_height(bars.measure(gtk::Orientation::Vertical, dialog.content_width()).1);
    });
    for part in [time.upcast_ref::<gtk::Widget>(), problem.upcast_ref(), result.upcast_ref()] {
        part.connect_visible_notify(glib::clone!(#[strong] fit, move |_| fit()));
    }
    let complain = glib::clone!(#[weak] problem, #[weak] problem_text, move |why: Option<&str>| {
        problem_text.set_label(why.unwrap_or_default());
        problem.set_visible(why.is_some());
    });
    make.connect_clicked(glib::clone!(#[weak] note, #[weak] report, #[strong] complain, move |make| {
        let around = (when.selected() == 1).then(|| (hour.value_as_int(), minute.value_as_int()));
        let arguments = arguments(&text(&note), around);
        make.set_sensitive(false);
        glib::spawn_future_local(glib::clone!(#[weak] make, #[weak] result, #[strong] complain, async move {
            match monitor::heavy(arguments).await {
                Ok(made) => {
                    report.buffer().set_text(&made);
                    result.set_visible(true);
                    make.set_label("Make it again");
                    complain(None);
                }
                Err(e) => complain(Some(&e.to_string())),
            }
            make.set_sensitive(true);
        }));
    }));
    copy.connect_clicked(glib::clone!(#[weak] report, #[weak] toasts, move |copy| {
        copy.clipboard().set_text(&text(&report));
        toasts.add_toast(adw::Toast::new("Copied"));
    }));
    save.connect_clicked(glib::clone!(#[weak] report, #[weak] toasts, move |save| {
        glib::spawn_future_local(glib::clone!(#[weak] save, #[strong] complain, async move {
            save.set_sensitive(false);
            match save_as(&save, text(&report)).await {
                Ok(true) => { complain(None); toasts.add_toast(adw::Toast::new("Saved")) }
                Ok(false) => {}
                Err(e) => complain(Some(&format!("Couldn’t save the report: {}", e.message()))),
            }
            save.set_sensitive(true);
        }));
    }));
    dialog.present(Some(parent));
}

fn arguments(note: &str, around: Option<(i32, i32)>) -> Vec<String> {
    let mut a = vec!["report".to_string(), "--print".into(), format!("--note={}", note.trim())];
    if let Some((hour, minute)) = around { a.push(format!("--around={hour:02}:{minute:02}")) }
    a
}

/// False when the user chose not to save after all.
async fn save_as(button: &gtk::Button, text: String) -> Result<bool, glib::Error> {
    let window = button.root().and_downcast::<gtk::Window>();
    let dialog = gtk::FileDialog::builder().title("Save the report").initial_name("Heavy report.md").build();
    let file = match dialog.save_future(window.as_ref()).await {
        Ok(file) => file,
        Err(e) if e.matches(gtk::DialogError::Dismissed) || e.matches(gtk::DialogError::Cancelled) => return Ok(false),
        Err(e) => return Err(e),
    };
    file.replace_contents_future(text, None, false, gio::FileCreateFlags::REPLACE_DESTINATION).await
        .map(|_| true).map_err(|(_, e)| e)
}

fn column() -> gtk::Box { gtk::Box::new(gtk::Orientation::Vertical, 14) }

fn wrapped(text: &str, classes: &[&str]) -> gtk::Label {
    let l = style::label(text, classes);
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l
}

/// A box to type several lines in.
fn editor(name: &str, height: i32) -> (gtk::TextView, gtk::ScrolledWindow) {
    let view = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).accepts_tab(false)
        .top_margin(10).bottom_margin(10).left_margin(10).right_margin(10).build();
    view.update_property(&[gtk::accessible::Property::Label(name)]);
    let frame = gtk::ScrolledWindow::builder().min_content_height(height).max_content_height(height)
        .css_classes(["card"]).overflow(gtk::Overflow::Hidden).child(&view).build();
    (view, frame)
}

fn text(view: &gtk::TextView) -> String {
    let b = view.buffer();
    b.text(&b.start_iter(), &b.end_iter(), false).into()
}

fn clock_part(name: &str, most: i32, value: i32) -> gtk::SpinButton {
    let b = gtk::SpinButton::with_range(0.0, most.into(), 1.0);
    b.set_valign(gtk::Align::Center);
    b.set_numeric(true);
    b.set_wrap(true);
    b.set_width_chars(2);
    b.set_max_width_chars(2);
    b.set_tooltip_text(Some(name));
    b.update_property(&[gtk::accessible::Property::Label(name)]);
    b.connect_output(|b| {
        b.set_text(&format!("{:02}", b.adjustment().value() as i32));
        glib::Propagation::Stop
    });
    b.set_value(value.into());
    b
}

#[cfg(test)]
mod tests {
    use super::arguments;

    #[test]
    fn passes_on_the_note_and_time_as_they_are() {
        assert_eq!(arguments(" It --stopped\n", None), ["report", "--print", "--note=It --stopped"]);
        assert_eq!(arguments("", Some((9, 5))), ["report", "--print", "--note=", "--around=09:05"]);
    }
}
