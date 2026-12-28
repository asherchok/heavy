//! Looks on GitHub for a newer release. It only tells the user; it never downloads or installs anything.
use crate::style::VERSION;
use adw::prelude::*;
use gtk::{gio, glib};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/asherchok/heavy/releases/latest";

pub struct Release { pub version: String, pub url: String }

/// Checks when the app opens and once a day, unless turned off in Settings. Calls `found` when there is a newer version.
pub fn keep_checking(found: Rc<dyn Fn(&Release)>) {
    glib::spawn_future_local(async move {
        let mut told = String::new();
        loop {
            if is_automatic() {
                if let Ok(Some(r)) = check().await {
                    if r.version != told { found(&r) }
                    told = r.version;
                }
            }
            glib::timeout_future(Duration::from_secs(86400)).await;
        }
    });
}

/// The user asked, so this always shows an answer.
pub fn check_and_tell(parent: &gtk::Widget) {
    let dialog = adw::AlertDialog::new(Some("Checking for updates…"), None);
    dialog.add_response("close", "Close");
    dialog.set_close_response("close");
    dialog.present(Some(parent));
    let parent = parent.downgrade();
    glib::spawn_future_local(async move {
        let (heading, body) = match check().await {
            Ok(Some(r)) => {
                dialog.set_response_label("close", "Later");
                dialog.add_response("open", "Open the download page");
                dialog.set_response_appearance("open", adw::ResponseAppearance::Suggested);
                dialog.set_default_response(Some("open"));
                let url = r.url;
                dialog.connect_response(Some("open"), move |_, _| {
                    let window = parent.upgrade().and_then(|p| p.root()).and_downcast::<gtk::Window>();
                    gtk::UriLauncher::new(&url).launch(window.as_ref(), gio::Cancellable::NONE, |_| {});
                });
                (format!("Heavy {} is available", r.version),
                 format!("You have {VERSION}. The download page says what changed and how to update."))
            }
            Ok(None) => ("Heavy is up to date".into(), format!("You have {VERSION}.")),
            Err(why) => ("Couldn’t check for updates".into(), why),
        };
        dialog.set_heading(Some(&heading));
        dialog.set_body(&body);
    });
}

pub fn is_older(a: &str, than: &str) -> bool {
    let parts = |v: &str| { let mut p: Vec<u32> = v.split('.').map(|x| x.parse().unwrap_or(0)).collect(); p.resize(p.len().max(3), 0); p };
    parts(a) < parts(than)
}

async fn check() -> Result<Option<Release>, String> {
    gio::spawn_blocking(|| match ask() {
        Ok(answer) => Ok(answer.update_for(VERSION, std::env::consts::ARCH)),
        Err(None) => Ok(None),
        Err(Some(why)) => Err(why),
    }).await.unwrap_or_else(|_| Err("Something went wrong inside the app.".into()))
}

/// Waits for GitHub. An error without a reason means that there is no release yet.
fn ask() -> Result<Answer, Option<String>> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(20)).user_agent("heavy-app").build();
    match agent.get(LATEST).call() {
        Ok(response) => response.into_json()
            .map_err(|_| Some("GitHub sent something this app can’t read. Try again later.".into())),
        Err(ureq::Error::Status(404, _)) => Err(None),
        Err(ureq::Error::Status(code, _)) => Err(Some(format!("GitHub answered with error {code}. Try again later."))),
        Err(_) => Err(Some("GitHub can’t be reached. Check your internet connection and try again.".into())),
    }
}

/// What GitHub says about a release.
#[derive(Deserialize)]
struct Answer { tag_name: String, html_url: String, assets: Vec<Asset> }
#[derive(Deserialize)]
struct Asset { name: String }

impl Answer {
    /// A release may skip this app, when only another system needed it.
    fn update_for(self, current: &str, processor: &str) -> Option<Release> {
        let file = format!("heavy-app-linux-{}", if processor == "aarch64" { "arm64" } else { processor });
        let version = self.tag_name.strip_prefix('v').unwrap_or(&self.tag_name).to_string();
        // The version is shown as it is and the address is opened, so take only what they can really be.
        let sound = version.chars().all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c))
            && self.html_url.starts_with("https://github.com/");
        (sound && self.assets.iter().any(|a| a.name.starts_with(&file)) && is_older(current, &version))
            .then_some(Release { version, url: self.html_url })
    }
}

/// The only thing the app itself remembers. Everything else belongs to the heavy command.
#[derive(Deserialize, Serialize)]
struct Saved { check_for_updates: bool }

fn file() -> PathBuf { glib::user_config_dir().join("heavy-app/settings.json") }

pub fn is_automatic() -> bool { read(&file()) }
pub fn set_automatic(on: bool) -> std::io::Result<()> { write(&file(), on) }

fn read(file: &Path) -> bool {
    let saved = std::fs::read(file).ok().and_then(|text| serde_json::from_slice::<Saved>(&text).ok());
    saved.is_none_or(|s| s.check_for_updates)
}

fn write(file: &Path, on: bool) -> std::io::Result<()> {
    if let Some(folder) = file.parent() { std::fs::create_dir_all(folder)? }
    std::fs::write(file, serde_json::to_vec(&Saved { check_for_updates: on })?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(tag: &str, url: &str, files: &[&str], current: &str, processor: &str) -> Option<Release> {
        let assets: Vec<_> = files.iter().map(|f| serde_json::json!({"name": f, "size": 1})).collect();
        let text = serde_json::json!({"tag_name": tag, "html_url": url, "draft": false, "assets": assets}).to_string();
        serde_json::from_str::<Answer>(&text).unwrap().update_for(current, processor)
    }
    const PAGE: &str = "https://github.com/x/y";
    const X86: &str = "heavy-app-linux-x86_64.tar.gz";

    #[test]
    fn only_newer_versions_count() {
        for (current, tag, expected) in [("0.9.8", "v0.9.9", true), ("0.9.8", "v0.10.0", true), ("0.9.8", "v1.0", true),
                                         ("0.9.8", "v0.9.8", false), ("1.0", "v1.0.0", false), ("0.10.0", "v0.9.9", false)] {
            assert_eq!(update(tag, PAGE, &[X86], current, "x86_64").is_some(), expected, "{current} to {tag}");
        }
        assert_eq!(update("v1.2.3", PAGE, &[X86], "1.0", "x86_64").unwrap().version, "1.2.3");
    }

    #[test]
    fn a_release_for_other_systems_is_no_update() {
        assert!(update("v2.0.0", PAGE, &["heavy-macos.zip", "heavy-linux-x86_64.tar.gz"], "0.9.8", "x86_64").is_none());
        assert!(update("v2.0.0", PAGE, &[X86], "0.9.8", "aarch64").is_none());
        assert!(update("v2.0.0", PAGE, &["heavy-app-linux-arm64.tar.gz"], "0.9.8", "aarch64").is_some());
    }

    #[test]
    fn odd_addresses_and_versions_are_ignored() {
        for url in ["http://github.com/x/y", "https://github.com.example.org/x", "file:///etc/passwd"] {
            assert!(update("v2.0.0", url, &[X86], "0.9.8", "x86_64").is_none(), "{url}");
        }
        assert!(update("v2.0.0<b>", PAGE, &[X86], "0.9.8", "x86_64").is_none());
    }

    #[test]
    fn remembers_whether_to_check() {
        let folder = std::env::temp_dir().join(format!("heavy-app-test-{}", std::process::id()));
        let file = folder.join("new/settings.json");
        assert!(read(&file));
        write(&file, false).unwrap();
        assert!(!read(&file));
        write(&file, true).unwrap();
        assert!(read(&file));
        std::fs::write(&file, "nonsense").unwrap();
        assert!(read(&file));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
