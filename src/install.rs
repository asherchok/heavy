//! Puts Heavy into Claude Code, and takes it out again: the `heavy` command, the rules every session
//! reads, and the check on commands. Changes only Heavy's own parts of the user's files.
use crate::config::Config;
use crate::{say, sys, Res, EX_USAGE};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const RULES: &str = include_str!("rules.md");
const START: &str = "<!-- heavy:start (added by `heavy install`; `heavy uninstall` removes it) -->";
const END: &str = "<!-- heavy:end -->";
/// Rules added before the markers existed run from this heading to the next one.
const OLD_START: &str = "# Heavy is the resource manager on this Mac\n";
const HOOK: &str = r#"[ -x "$HOME/.local/bin/heavy" ] && "$HOME/.local/bin/heavy" hook || true"#;
const MATCHER: &str = "Bash|mcp__Claude_Code_iOS_Simulator__control";

struct Places {
    program: PathBuf,
    claude: PathBuf,
}

fn places() -> Res<Places> {
    let home = std::env::var_os("HOME").map(PathBuf::from).ok_or("can't find your home folder")?;
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()).map(PathBuf::from);
    Ok(Places { program: home.join(".local/bin/heavy"), claude: claude.unwrap_or_else(|| home.join(".claude")) })
}

fn read(path: &Path) -> Res<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("can't read {}: {e}", path.display()).into()),
    }
}

/// Swap in new contents in one step, keeping a copy of the old ones, the file's permissions, and any link to it.
fn write(cfg: &Config, path: &Path, old: Option<&str>, new: &str) -> Res<()> {
    let real = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let temp = real.with_extension("heavy-new");
    if let Some(old) = old {
        let copies = cfg.home.join("backups");
        sys::private_dir(&cfg.home)?;
        sys::private_dir(&copies)?;
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
        let copy = copies.join(format!("{name}.{}", crate::store::now() as u64));
        std::fs::write(&copy, old)?;
        sys::private_file(&copy)?;
    }
    std::fs::write(&temp, new)?;
    if let Ok(meta) = std::fs::metadata(&real) {
        std::fs::set_permissions(&temp, meta.permissions())?;
    }
    std::fs::rename(&temp, &real)?;
    Ok(())
}

/// The text without Heavy's section, and where that section was.
fn without_rules(text: &str) -> Res<(String, Option<usize>)> {
    let (from, to) = if let Some(from) = text.find(START) {
        let end = text[from..].find(END).ok_or("Heavy's section in CLAUDE.md has lost its end marker, so I left it alone")?;
        (from, from + end + END.len())
    } else if let Some(from) = text.find(OLD_START).filter(|i| *i == 0 || text[..*i].ends_with('\n')) {
        let body = from + OLD_START.len();
        (from, text[body..].find("\n# ").map_or(text.len(), |i| body + i + 1))
    } else {
        return Ok((text.to_string(), None));
    };
    let to = to + text[to..].len() - text[to..].trim_start_matches('\n').len();
    Ok((format!("{}{}", &text[..from], &text[to..]), Some(from)))
}

/// Sessions on Linux needn't read about simulators.
fn rules_for(mac: bool) -> String {
    if mac {
        return RULES.trim().to_string();
    }
    let (mut out, mut skip) = (vec![], false);
    for line in RULES.trim().lines() {
        if line.starts_with("- ") {
            skip = line.starts_with("- iOS, iPadOS");
        }
        if !skip {
            out.push(line);
        }
    }
    out.join("\n").replace("this Mac", "this computer").replace("This Mac", "This computer")
}

fn with_rules(text: &str, total_mb: f64) -> Res<String> {
    let (rest, at) = without_rules(text)?;
    let (before, after) = rest.split_at(at.unwrap_or(rest.len()));
    let rules = rules_for(cfg!(target_os = "macos")).replace("{GB}", &format!("{:.0}", total_mb / 1024.0));
    let gap = if before.is_empty() || before.ends_with("\n\n") { "" } else if before.ends_with('\n') { "\n" } else { "\n\n" };
    let next = if after.is_empty() { "" } else { "\n" };
    Ok(format!("{before}{gap}{START}\n{rules}\n{END}\n{next}{after}"))
}

fn is_ours(hook: &Value) -> bool {
    hook["command"].as_str().is_some_and(|c| c.contains("/.local/bin/heavy\" hook") || c.contains("/heavy/hook.py"))
}

/// Take Heavy's check out of the settings, tidying up only what that leaves empty.
fn remove_hook(settings: &mut Value) -> bool {
    let Some(groups) = settings.pointer_mut("/hooks/PreToolUse").and_then(Value::as_array_mut) else { return false };
    let mut found = false;
    groups.retain_mut(|g| {
        let Some(list) = g.get_mut("hooks").and_then(Value::as_array_mut) else { return true };
        let before = list.len();
        list.retain(|h| !is_ours(h));
        found |= list.len() < before;
        !(list.is_empty() && before > 0)
    });
    if found && groups.is_empty() {
        if let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) {
            hooks.shift_remove("PreToolUse");
            if hooks.is_empty() {
                settings.as_object_mut().map(|s| s.shift_remove("hooks"));
            }
        }
    }
    found
}

fn has_hook(settings: &Value) -> bool {
    let groups = settings["hooks"]["PreToolUse"].as_array();
    let ours: Vec<&Value> = groups.into_iter().flatten()
        .filter(|g| g["hooks"].as_array().is_some_and(|l| l.iter().any(is_ours))).collect();
    ours.len() == 1 && ours[0]["matcher"] == MATCHER && ours[0]["hooks"][0]["command"] == HOOK
}

fn add_hook(settings: &mut Value) -> Res<()> {
    remove_hook(settings);
    let odd = "settings.json isn't laid out as expected, so I left it alone";
    let hooks = settings.as_object_mut().ok_or(odd)?.entry("hooks").or_insert(json!({}));
    let groups = hooks.as_object_mut().ok_or(odd)?.entry("PreToolUse").or_insert(json!([]));
    groups.as_array_mut().ok_or(odd)?
        .push(json!({"matcher": MATCHER, "hooks": [{"type": "command", "command": HOOK, "timeout": 10}]}));
    Ok(())
}

fn parse(path: &Path, text: Option<&str>) -> Res<Value> {
    match text.filter(|t| !t.trim().is_empty()) {
        None => Ok(json!({})),
        Some(t) => serde_json::from_str(t)
            .map_err(|e| format!("{} isn't valid JSON ({e}), so nothing was changed", path.display()).into()),
    }
}

fn pretty(v: &Value) -> Res<String> {
    Ok(serde_json::to_string_pretty(v)? + "\n")
}

pub fn install(cfg: &Config) -> Res<i32> {
    let p = places()?;
    // Work everything out first, so a problem with one file leaves them all untouched.
    let claude = p.claude.is_dir();
    let (rules, settings) = (p.claude.join("CLAUDE.md"), p.claude.join("settings.json"));
    let (old_rules, old_settings) = if claude { (read(&rules)?, read(&settings)?) } else { (None, None) };
    let new_rules = with_rules(old_rules.as_deref().unwrap_or(""), cfg.memory()?.total_mb)?;
    let mut value = parse(&settings, old_settings.as_deref())?;
    let hooked = has_hook(&value);
    if !hooked {
        add_hook(&mut value)?;
    }

    let me = std::env::current_exe()?.canonicalize()?;
    if p.program.canonicalize().ok().as_ref() != Some(&me) {
        let folder = p.program.parent().ok_or("no folder for the command")?;
        std::fs::create_dir_all(folder)?;
        let temp = folder.join(".heavy.new");
        // Only the contents: copied whole, a download's quarantine mark would come along.
        std::fs::write(&temp, std::fs::read(&me)?)?;
        std::fs::set_permissions(&temp, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        std::fs::rename(&temp, &p.program)?; // running jobs keep the old copy
    }
    if !claude {
        say(&format!("the command is installed, but Claude Code isn't set up here ({} is missing). Run `heavy install` \
                      again once it is.", p.claude.display()));
        return Ok(0);
    }
    if old_rules.as_deref() != Some(&new_rules) {
        write(cfg, &rules, old_rules.as_deref(), &new_rules)?;
    }
    if !hooked {
        write(cfg, &settings, old_settings.as_deref(), &pretty(&value)?)?;
    }
    say(&format!("Heavy {} is installed. New Claude Code sessions will use it; restart open ones to give them the rules.",
                 env!("CARGO_PKG_VERSION")));
    Ok(0)
}

pub fn uninstall(cfg: &Config, delete_data: bool) -> Res<i32> {
    let p = places()?;
    let mut sims_open = false;
    if cfg.home.join("queue.db").exists() {
        let procs = sys::processes()?;
        let busy = crate::store::Store::open(cfg)?.locked(|t| {
            t.reap(cfg, &procs)?;
            sims_open = !crate::sims::open_by_heavy(t)?.is_empty();
            t.jobs("WHERE state IN ('queued','running','serving') ORDER BY id", [])
        })?;
        if !busy.is_empty() {
            let list: Vec<String> = busy.iter().map(|j| format!("#{} {}", j.id, j.name)).collect();
            say(&format!("not uninstalled: Heavy still has {}. Let them finish or cancel them first.", list.join(", ")));
            return Ok(EX_USAGE);
        }
    }
    let (rules, settings) = (p.claude.join("CLAUDE.md"), p.claude.join("settings.json"));
    let (old_rules, old_settings) = (read(&rules)?, read(&settings)?);
    let mut value = parse(&settings, old_settings.as_deref())?;
    let (new_rules, had_rules) = without_rules(old_rules.as_deref().unwrap_or(""))?;
    if remove_hook(&mut value) {
        write(cfg, &settings, old_settings.as_deref(), &pretty(&value)?)?;
    }
    if had_rules.is_some() {
        write(cfg, &rules, old_rules.as_deref(), &new_rules)?;
        if new_rules.trim().is_empty() {
            std::fs::remove_file(&rules)?; // it held nothing else
        }
    }
    if p.program.exists() {
        std::fs::remove_file(&p.program)?;
    }
    if delete_data {
        for name in ["queue.db", "queue.db-journal", "queue.db-wal", "queue.db-shm", "history.db", "history.db-journal",
                     "history.db-wal", "history.db-shm", "off", "together", "commands.txt", "tidy.lock"] {
            match std::fs::remove_file(cfg.home.join(name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        for saved in std::fs::read_dir(cfg.home.join("reports")).into_iter().flatten().flatten() {
            if saved.file_name().to_string_lossy().starts_with("heavy-report-") {
                std::fs::remove_file(saved.path())?;
            }
        }
    }
    say("Heavy is uninstalled. New sessions won't hear of it; open ones may remember it until restarted, and will carry on without it.");
    let folder = cfg.home.display();
    say(&if delete_data { format!("its history is deleted. Copies of the Claude files it changed are in {folder}/backups") }
         else { format!("its history is still in {folder}; delete that folder if you don't want it") });
    if sims_open {
        say("simulators it opened are still open; shut down any you don't need");
    }
    say("if you have Heavy.app, quit it and move it to the Trash");
    Ok(0)
}
