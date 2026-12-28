//! Memory by owner over time.
use crate::data::{History, Sample};
use crate::{monitor::Monitor, style};
use gtk::{cairo, gdk, glib, pango, prelude::*};
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

type Color = (u32, u32);
type Drawn = Result<(), cairo::Error>;
const LEGEND: [(&str, Color); 3] =
    [("AI sessions and apps", style::AI), ("Jobs run by Heavy", style::JOBS), ("Everything else", style::OTHER)];
const DAY: f64 = 86400.0;

/// The chart with its legend, or a note while there is too little history. Follows the monitor by itself.
pub fn chart(monitor: &Rc<Monitor>, height: i32) -> gtk::Widget {
    let area = gtk::DrawingArea::builder().vexpand(true).hexpand(true).css_classes(["caption"])
        .accessible_role(gtk::AccessibleRole::Img).build();
    area.update_property(&[gtk::accessible::Property::Label("Memory over time by owner")]);
    let pointer = Rc::new(Cell::new(None));
    area.set_draw_func(glib::clone!(#[strong] monitor, #[strong] pointer, move |area, cr, w, h| {
        if let Some(history) = monitor.state().history.as_ref().filter(|h| h.samples.len() > 1) {
            // Cairo remembers its own errors, and there is nothing better to do about one than to leave the chart out.
            let _ = draw(area, cr, history, pointer.get(), f64::from(w), f64::from(h));
        }
    }));
    let motion = gtk::EventControllerMotion::new();
    let hover = Rc::new(glib::clone!(#[weak] area, move |x: Option<f64>| {
        pointer.set(x);
        area.queue_draw();
    }));
    motion.connect_enter(glib::clone!(#[strong] hover, move |_, x, _| hover(Some(x))));
    motion.connect_motion(glib::clone!(#[strong] hover, move |_, x, _| hover(Some(x))));
    motion.connect_leave(move |_| hover(None));
    area.add_controller(motion);
    redraw_with_theme(&area);

    let legend = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).max_children_per_line(3)
        .column_spacing(12).row_spacing(2).build();
    for (name, color) in LEGEND {
        let item = gtk::Box::builder().spacing(6).build();
        item.append(&swatch(color));
        item.append(&style::label(name, &["caption", "dim-label"]));
        legend.append(&gtk::FlowBoxChild::builder().focusable(false).child(&item).build());
    }
    let full = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    full.append(&legend);
    full.append(&style::label("GB, including swapped", &["caption", "dim-label"]));
    full.append(&area);

    let empty = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6)
        .valign(gtk::Align::Center).build();
    empty.append(&gtk::Image::builder().icon_name("document-open-recent-symbolic").pixel_size(32)
        .css_classes(["dim-label"]).build());
    for (text, class) in [("Collecting history", "heading"),
                          ("Heavy records memory every 10 seconds while this app is open.", "dim-label")] {
        empty.append(&gtk::Label::builder().label(text).wrap(true).justify(gtk::Justification::Center)
            .css_classes([class]).build());
    }

    let stack = gtk::Stack::builder().height_request(height).vexpand(false).build();
    stack.add_named(&empty, Some("empty"));
    stack.add_named(&full, Some("full"));
    let shown = Cell::new(None);
    monitor.watch(&stack, move |stack, s| {
        let samples = s.history.as_ref().map_or(&[][..], |h| &h.samples);
        stack.set_visible_child_name(if samples.len() > 1 { "full" } else { "empty" });
        // Each reading adds a sample or, after a change of range, starts elsewhere.
        let time = |s: Option<&Sample>| s.map(|s| s.time.to_bits());
        let now = Some((samples.len(), time(samples.first()), time(samples.last())));
        if shown.replace(now) != now { area.queue_draw() }
    });
    stack.upcast()
}

fn swatch(color: Color) -> gtk::DrawingArea {
    let a = gtk::DrawingArea::builder().content_width(10).content_height(10).valign(gtk::Align::Center)
        .accessible_role(gtk::AccessibleRole::Presentation).build();
    a.set_draw_func(move |_, cr, w, h| {
        fill(cr, color);
        rounded(cr, 0.0, 0.0, f64::from(w), f64::from(h), 2.0);
        let _ = cr.fill();
    });
    redraw_with_theme(&a);
    a
}

fn redraw_with_theme(area: &gtk::DrawingArea) {
    adw::StyleManager::default().connect_dark_notify(glib::clone!(#[weak] area, move |_| area.queue_draw()));
}

fn draw(area: &gtk::DrawingArea, cr: &cairo::Context, history: &History, pointer: Option<f64>, w: f64, h: f64) -> Drawn {
    let samples = &history.samples;
    let times: Vec<f64> = samples.iter().map(|s| s.time).collect();
    let (Some(&start), Some(&end)) = (times.first(), times.last()) else { return Ok(()) };
    let ink = area.color();
    let dim = ink.with_alpha(ink.alpha() * 0.65);
    let layout = |text: &str| area.create_pango_layout(Some(text));
    let size = |l: &pango::Layout| { let (w, h) = l.pixel_size(); (f64::from(w), f64::from(h)) };

    let amounts = amount_ticks(samples.iter().map(total_gb).fold(0.0, f64::max));
    let top_amount = amounts.last().copied().unwrap_or(1.0);
    let amounts: Vec<_> = amounts.into_iter().map(|a| (a, layout(&a.to_string()))).collect();
    let axis = amounts.iter().map(|(_, l)| size(l).0).fold(0.0, f64::max);
    let line = size(&layout("0")).1;
    let (left, right, top, bottom) = (axis + 8.0, w - 2.0, line / 2.0, h - line - 6.0);
    if right <= left || bottom <= top { return Ok(()) }
    let x_of = |time: f64| left + (time - start) / (end - start).max(1.0) * (right - left);
    let y_of = |gb: f64| bottom - gb / top_amount * (bottom - top);

    for run in runs(&times, history.bucket_seconds) {
        let run = &samples[run];
        // A lone sample would have no width, so every run is drawn at least 2 pixels wide.
        let (first, last) = (x_of(run[0].time), x_of(run[run.len() - 1].time));
        let widen = if last - first < 2.0 { 1.0 } else { 0.0 };
        let mut low = vec![0.0; run.len()];
        for (i, (_, color)) in LEGEND.into_iter().enumerate() {
            let high: Vec<f64> = run.iter().zip(&low).map(|(s, l)| l + parts(s)[i] / 1024.0).collect();
            cr.line_to(first - widen, y_of(high[0]));
            for (s, gb) in run.iter().zip(&high) { cr.line_to(x_of(s.time), y_of(*gb)) }
            cr.line_to(last + widen, y_of(high[high.len() - 1]));
            cr.line_to(last + widen, y_of(low[low.len() - 1]));
            for (s, gb) in run.iter().zip(&low).rev() { cr.line_to(x_of(s.time), y_of(*gb)) }
            cr.line_to(first - widen, y_of(low[0]));
            cr.close_path();
            fill(cr, color);
            cr.fill()?;
            low = high;
        }
    }

    // Over the areas, so amounts can be read off anywhere.
    cr.set_line_width(1.0);
    for (gb, label) in &amounts {
        let y = y_of(*gb).round() + 0.5;
        paint(cr, &ink.with_alpha(0.15));
        cr.move_to(left, y);
        cr.line_to(right, y);
        cr.stroke()?;
        let (lw, lh) = size(label);
        write(cr, label, axis - lw, y - lh / 2.0, &dim);
    }
    let days = end - start > 2.0 * DAY;
    let widest = size(&layout("00:00")).0;
    for time in time_ticks(start, end, ((right - left) / (widest * 2.0)) as usize, utc_offset) {
        let label = layout(&local(time, if days { "%a" } else { "%H:%M" }));
        let lw = size(&label).0;
        write(cr, &label, (x_of(time) - lw / 2.0).clamp(0.0, (w - lw).max(0.0)), bottom + 6.0, &dim);
    }

    let hovered = pointer.and_then(|x| nearest(&times, start + (x - left) / (right - left) * (end - start)));
    if let Some(s) = hovered.map(|i| &samples[i]) {
        let x = x_of(s.time);
        paint(cr, &dim);
        cr.move_to(x, top);
        cr.line_to(x, bottom);
        cr.stroke()?;
        tip(area, cr, s, x, (w, h))?;
    }
    Ok(())
}

/// The amounts at one moment, beside the line at `x`.
fn tip(area: &gtk::DrawingArea, cr: &cairo::Context, s: &Sample, x: f64, (w, h): (f64, f64)) -> Drawn {
    let title = area.create_pango_layout(Some(&style::time_text(s.time)));
    let bold = pango::AttrList::new();
    bold.insert(pango::AttrInt::new_weight(pango::Weight::Bold));
    title.set_attributes(Some(&bold));
    let rows = [(LEGEND[2].0, s.other_mb), (LEGEND[1].0, s.jobs_mb), (LEGEND[0].0, s.ai_mb), 
                ("Available", s.available_mb), ("Swap", s.swap_mb)]
        .map(|(name, mb)| [name, &style::memory_text(mb)].map(|text| area.create_pango_layout(Some(text))));
    let widest = |column: usize| f64::from(rows.iter().map(|r| r[column].pixel_size().0).max().unwrap_or(0));
    let (pad, line) = (8.0, f64::from(title.pixel_size().1) + 2.0);
    let inner = (widest(0) + 12.0 + widest(1)).max(f64::from(title.pixel_size().0));
    // One line for the time, five amounts, and a rule before the last two.
    let (tw, th) = (inner + 2.0 * pad, 6.0 * line + 7.0 + 2.0 * pad);
    let (left, top) = (tip_left(x, tw, w), ((h - th) / 2.0).clamp(0.0, 8.0));

    let ink = area.color();
    rounded(cr, left + 0.5, top + 0.5, tw - 1.0, th - 1.0, 6.0);
    let back = if style::is_dark() { 0.21 } else { 1.0 };
    cr.set_source_rgb(back, back, back);
    cr.fill_preserve()?;
    paint(cr, &ink.with_alpha(0.2));
    cr.stroke()?;
    let mut y = top + pad;
    write(cr, &title, left + pad, y, &ink);
    for (i, [name, amount]) in rows.iter().enumerate() {
        y += line;
        if i == 3 {
            paint(cr, &ink.with_alpha(0.2));
            cr.move_to(left + pad, y.round() + 2.5);
            cr.line_to(left + tw - pad, y.round() + 2.5);
            cr.stroke()?;
            y += 7.0;
        }
        write(cr, name, left + pad, y, &ink);
        write(cr, amount, left + tw - pad - f64::from(amount.pixel_size().0), y, &ink);
    }
    Ok(())
}

fn paint(cr: &cairo::Context, c: &gdk::RGBA) {
    cr.set_source_rgba(c.red().into(), c.green().into(), c.blue().into(), c.alpha().into());
}

fn fill(cr: &cairo::Context, color: Color) {
    let (r, g, b) = style::rgb(color);
    cr.set_source_rgb(r, g, b);
}

fn write(cr: &cairo::Context, layout: &pango::Layout, x: f64, y: f64, color: &gdk::RGBA) {
    let snapshot = gtk::Snapshot::new();
    snapshot.append_layout(layout, color);
    let Some(node) = snapshot.to_node() else { return };
    cr.translate(x.round(), y.round());
    node.draw(cr);
    cr.translate(-x.round(), -y.round());
}

fn rounded(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, PI + FRAC_PI_2);
    cr.close_path();
}

fn local(time: f64, format: &str) -> String {
    glib::DateTime::from_unix_local(time as i64).and_then(|t| t.format(format)).map(|s| s.to_string()).unwrap_or_default()
}

fn utc_offset(time: f64) -> f64 {
    glib::DateTime::from_unix_local(time as i64).map_or(0.0, |t| t.utc_offset().as_seconds() as f64)
}

// The arithmetic.

/// In the order they are stacked, from the bottom.
fn parts(s: &Sample) -> [f64; 3] { [s.ai_mb, s.jobs_mb, s.other_mb] }
fn total_gb(s: &Sample) -> f64 { parts(s).iter().sum::<f64>() / 1024.0 }

/// Stretches without a gap. Nothing was recorded where samples are far apart.
fn runs(times: &[f64], bucket_seconds: f64) -> Vec<Range<usize>> {
    let limit = (bucket_seconds * 3.0).max(60.0);
    let mut starts: Vec<usize> = (0..times.len()).filter(|&i| i == 0 || times[i] - times[i - 1] > limit).collect();
    starts.push(times.len());
    starts.windows(2).map(|w| w[0]..w[1]).collect()
}

/// From 0 to at least `max` GB in at most five round steps. Never less than 1 GB in all.
fn amount_ticks(max: f64) -> Vec<f64> {
    let max = max.max(1.0);
    let rough = max / 5.0;
    let ten = 10f64.powf(rough.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0].into_iter().map(|n| n * ten).find(|s| *s >= rough * (1.0 - 1e-9)).unwrap_or(rough).max(0.5);
    (0..=(max / step - 1e-9).ceil() as u32).map(|i| f64::from(i) * step).collect()
}

/// At most `most` round local times between `start` and `end`: midnights when that is more than two days. When no
/// round time falls in between, just the start.
fn time_ticks(start: f64, end: f64, most: usize, offset: impl Fn(f64) -> f64) -> Vec<f64> {
    const STEPS: [f64; 13] =
        [60.0, 300.0, 600.0, 900.0, 1800.0, 3600.0, 7200.0, 10800.0, 14400.0, 21600.0, 43200.0, DAY, 2.0 * DAY];
    let (span, most) = (end - start, most.max(1));
    let least = if span > 2.0 * DAY { DAY } else { 0.0 };
    let step = STEPS.into_iter().find(|s| *s >= least && span / s <= most as f64)
        .unwrap_or((span / most as f64 / DAY).ceil().max(1.0) * DAY);
    let first = ((start + offset(start)) / step).ceil() as i64;
    // The clocks may change on the way, so each tick asks for its own offset.
    let ticks = (first..).map(|i| i as f64 * step).map(|t| t - offset(t - offset(start)));
    let ticks: Vec<f64> = ticks.skip_while(|t| *t < start).take_while(|t| *t <= end).take(most).collect();
    if ticks.is_empty() { vec![start] } else { ticks }
}

/// Which of these ascending times is closest.
fn nearest(times: &[f64], time: f64) -> Option<usize> {
    let after = times.partition_point(|t| *t < time);
    let distance = |i: &usize| (times[*i] - time).abs();
    (after.saturating_sub(1)..times.len().min(after + 1)).min_by(|a, b| distance(a).total_cmp(&distance(b)))
}

/// Right of the line where it fits, otherwise left of it, and always inside.
fn tip_left(x: f64, tip: f64, width: f64) -> f64 {
    let left = if x + 8.0 + tip <= width { x + 8.0 } else { x - 8.0 - tip };
    left.min(width - tip).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_where_nothing_was_recorded() {
        assert!(runs(&[], 10.0).is_empty());
        assert_eq!(runs(&[5.0], 10.0).len(), 1);
        assert_eq!(runs(&[0.0, 60.0, 121.0, 130.0], 10.0), [0..2, 2..4]);
        assert_eq!(runs(&[0.0, 300.0, 601.0], 100.0), [0..2, 2..3]);
    }

    #[test]
    fn amounts_are_round_and_reach_the_top() {
        assert_eq!(amount_ticks(0.0), [0.0, 0.5, 1.0]);
        assert_eq!(amount_ticks(1.2), [0.0, 0.5, 1.0, 1.5]);
        assert_eq!(amount_ticks(10.0), [0.0, 2.0, 4.0, 6.0, 8.0, 10.0]);
        assert_eq!(amount_ticks(17.3), [0.0, 5.0, 10.0, 15.0, 20.0]);
        assert_eq!(amount_ticks(130.0), [0.0, 50.0, 100.0, 150.0]);
        for i in 0..2000 {
            let (max, ticks) = (f64::from(i) / 7.0, amount_ticks(f64::from(i) / 7.0));
            assert!(ticks[ticks.len() - 1] >= max - 1e-6 && (3..=6).contains(&ticks.len()), "{max}: {ticks:?}");
        }
    }

    #[test]
    fn times_are_round_in_local_time() {
        let hour = 3600.0;
        assert_eq!(time_ticks(100.0, 100.0 + hour, 4, |_| 0.0), [900.0, 1800.0, 2700.0, 3600.0]);
        assert_eq!(time_ticks(0.0, DAY, 4, |_| 5.5 * hour), [0.5 * hour, 6.5 * hour, 12.5 * hour, 18.5 * hour]);
        // Midnights only for a week, also with little room, and across a change of clocks.
        assert_eq!(time_ticks(1.0, 7.0 * DAY, 9, |_| 0.0), (1..=7).map(|d| f64::from(d) * DAY).collect::<Vec<_>>());
        assert_eq!(time_ticks(1.0, 7.0 * DAY, 4, |_| 0.0), [2.0 * DAY, 4.0 * DAY, 6.0 * DAY]);
        let clocks = |t: f64| if t < 2.5 * DAY { 0.0 } else { hour };
        assert_eq!(time_ticks(DAY, 4.0 * DAY, 9, clocks), [DAY, 2.0 * DAY, 3.0 * DAY - hour, 4.0 * DAY - hour]);
        // Seconds of history, or none, still get a label.
        assert_eq!(time_ticks(61.0, 71.0, 5, |_| 0.0), [61.0]);
        assert_eq!(time_ticks(61.0, 61.0, 0, |_| 0.0), [61.0]);
    }

    #[test]
    fn finds_the_closest_sample() {
        assert_eq!(nearest(&[], 3.0), None);
        assert_eq!(nearest(&[5.0], -100.0), Some(0));
        let times = [10.0, 20.0, 40.0];
        assert_eq!([0.0, 14.0, 16.0, 31.0, 99.0].map(|t| nearest(&times, t)), [0, 0, 1, 2, 2].map(Some));
    }

    #[test]
    fn the_tip_stays_inside() {
        assert_eq!(tip_left(100.0, 150.0, 400.0), 108.0);
        assert_eq!(tip_left(390.0, 150.0, 400.0), 232.0);
        assert_eq!(tip_left(150.0, 200.0, 280.0), 0.0);
        assert_eq!(tip_left(10.0, 300.0, 280.0), 0.0);
    }
}
