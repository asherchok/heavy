//! Shown when the heavy command isn't installed yet: choose the coding agents and install it.
use crate::data::Agent;
use crate::monitor::{Monitor, State};
use crate::{settings, style};
use adw::prelude::*;
use gtk::glib;
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

pub fn view(monitor: &Rc<Monitor>) -> gtk::Widget {
    let text = |t: &str, classes: &[&str]| {
        gtk::Label::builder().label(t).wrap(true).justify(gtk::Justification::Center).css_classes(classes.to_vec()).build()
    };
    let question = text("", &[]);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let button = gtk::Button::builder().label("Set up Heavy").halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"]).build();
    let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(16).valign(gtk::Align::Center)
        .margin_top(24).margin_bottom(24).margin_start(24).margin_end(24).build();
    content.append(&style::chunky(140));
    content.append(&text("Set up Heavy", &["title-2"]));
    content.append(&question);
    content.append(&list);
    content.append(&button);
    content.append(&text("Heavy adds a section to each one’s instructions and a check on its commands. It keeps copies of the files \
        it changes, and you can change your mind in Settings. It also puts the heavy command in ~/.local/bin.", &["dim-label"]));
    let page = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never)
        .child(&adw::Clamp::builder().maximum_size(508).child(&content).build()).build();

    let unticked = Rc::new(RefCell::new(HashSet::<String>::new()));
    page.connect_map(glib::clone!(#[strong] monitor, move |_| {
        glib::spawn_future_local(glib::clone!(#[strong] monitor, async move { monitor.read_agents().await }));
    }));
    button.connect_clicked(glib::clone!(#[strong] monitor, #[strong] unticked, move |_| {
        let agents = answer(&monitor.state().agents, &unticked.borrow());
        glib::spawn_future_local(glib::clone!(#[strong] monitor, async move { monitor.set_up(agents).await; }));
    }));
    let shown = RefCell::new(None::<Vec<Agent>>);
    monitor.watch(&page, glib::clone!(#[weak] monitor, move |_, s| {
        button.set_sensitive(is_ready(s, &unticked.borrow()));
        list.set_sensitive(!s.setting_up);
        if shown.borrow().as_ref() == Some(&s.agents) { return }
        question.set_label(if s.agents.is_empty() {
            "Heavy found no coding agents on this computer. You can add them later in Settings."
        } else {
            "Which of these should ask Heavy before starting big jobs?"
        });
        list.set_visible(!s.agents.is_empty());
        list.remove_all();
        for agent in &s.agents {
            let usable = agent.problem.is_empty();
            let tick = gtk::CheckButton::builder().valign(gtk::Align::Center)
                .active(usable && !unticked.borrow().contains(&agent.key)).build();
            let row = adw::ActionRow::builder().use_markup(false).title(&agent.name).title_lines(1).subtitle(settings::about(agent))
                .activatable_widget(&tick).sensitive(usable).build();
            row.add_prefix(&tick);
            tick.update_property(&[gtk::accessible::Property::Label(&agent.name)]);
            let key = agent.key.clone();
            tick.connect_toggled(glib::clone!(#[weak] button, #[weak] monitor, #[strong] unticked, move |tick| {
                if tick.is_active() { unticked.borrow_mut().remove(&key); } else { unticked.borrow_mut().insert(key.clone()); }
                button.set_sensitive(is_ready(&monitor.state(), &unticked.borrow()));
            }));
            list.append(&row);
        }
        *shown.borrow_mut() = Some(s.agents.clone());
    }));
    page.upcast()
}

/// The agents to add, or None when there are none to choose from.
fn answer(agents: &[Agent], unticked: &HashSet<String>) -> Option<Vec<String>> {
    if agents.is_empty() { return None }
    Some(agents.iter().filter(|a| a.problem.is_empty() && !unticked.contains(&a.key)).map(|a| a.key.clone()).collect())
}

fn is_ready(s: &State, unticked: &HashSet<String>) -> bool {
    !s.setting_up && answer(&s.agents, unticked).is_none_or(|chosen| !chosen.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(key: &str, problem: &str) -> Agent {
        Agent { key: key.into(), name: key.into(), note: String::new(), problem: problem.into(), on: false, declined: false, tried: true }
    }

    #[test]
    fn adds_the_ticked_agents_that_can_be_used() {
        let agents = [agent("a", ""), agent("b", "too old"), agent("c", "")];
        assert_eq!(answer(&agents, &HashSet::new()), Some(vec!["a".to_string(), "c".to_string()]));
        assert_eq!(answer(&agents, &HashSet::from(["a".to_string()])), Some(vec!["c".to_string()]));
    }

    #[test]
    fn can_be_set_up_without_agents_but_not_with_all_unticked() {
        let mut s = State::default();
        assert!(answer(&s.agents, &HashSet::new()).is_none() && is_ready(&s, &HashSet::new()));
        s.agents = vec![agent("a", "")];
        assert!(is_ready(&s, &HashSet::new()) && !is_ready(&s, &HashSet::from(["a".to_string()])));
        s.setting_up = true;
        assert!(!is_ready(&s, &HashSet::new()));
    }
}
