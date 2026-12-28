//! Colours, wording and small widgets that several screens share.
use gtk::{glib, prelude::*};

pub const VERSION: &str = env!("HEAVY_VERSION");
/// Chart colours as (light, dark) backgrounds need them.
pub const AI: (u32, u32) = (0x257de0, 0x338ced);
pub const JOBS: (u32, u32) = (0xf47230, 0xe76624);
pub const OTHER: (u32, u32) = (0x00b894, 0x00a888);

pub fn is_dark() -> bool { adw::StyleManager::default().is_dark() }

/// Red, green and blue from 0 to 1, for the background in use.
pub fn rgb(color: (u32, u32)) -> (f64, f64, f64) {
    let hex = if is_dark() { color.1 } else { color.0 };
    (f64::from(hex >> 16 & 255) / 255.0, f64::from(hex >> 8 & 255) / 255.0, f64::from(hex & 255) / 255.0)
}

pub fn memory_text(mb: f64) -> String {
    let mb = mb + 0.0; // an empty sum is -0
    if mb >= 1000.0 { format!("{:.1} GB", mb / 1024.0) } else { format!("{mb:.0} MB") }
}

/// Local day and time, such as "Mon 14:05".
pub fn time_text(epoch: f64) -> String {
    glib::DateTime::from_unix_local(epoch as i64).and_then(|t| t.format("%a %H:%M")).map(|s| s.to_string()).unwrap_or_default()
}

/// The name and symbolic icon for a pressure level.
pub fn level(pressure: i32) -> (&'static str, &'static str, &'static str) {
    match pressure {
        4.. => ("Critical", "dialog-error-symbolic", "error"),
        2..=3 => ("Tight", "dialog-warning-symbolic", "warning"),
        _ => ("Normal", "object-select-symbolic", "success"),
    }
}

/// Text aligned to the start, with these CSS classes ("dim-label", "caption", "heading", "title-2", "numeric").
pub fn label(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder().label(text).xalign(0.0).css_classes(classes.to_vec()).build()
}

/// A titled box with a background. Add the content to the box it returns.
pub fn card(title: &str) -> gtk::Box {
    let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).css_classes(["card", "heavy-card"]).build();
    b.append(&label(title, &["heading"]));
    b
}

/// Chunky, the cat.
pub fn chunky(width: i32) -> gtk::Image {
    let bytes = glib::Bytes::from_static(include_bytes!("../chunky.png"));
    let cat = gtk::Image::builder().pixel_size(width).halign(gtk::Align::Center)
        .accessible_role(gtk::AccessibleRole::Presentation).build();
    cat.set_paintable(gtk::gdk::Texture::from_bytes(&bytes).ok().as_ref());
    cat
}

pub const CSS: &str = ".heavy-card { padding: 16px; }";
