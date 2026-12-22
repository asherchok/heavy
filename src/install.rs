//! Puts Heavy into the coding agents on this computer, and takes it out again: the `heavy` command, the rules
//! every session reads, and the check on commands. Changes only Heavy's own parts of the user's files.
use crate::agents::{Agent, Background, ALL};
use crate::config::Config;
use crate::{say, sys, Res, EX_USAGE};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const RULES: &str = include_str!("rules.md");
const START: &str = "<!-- heavy:start (added by `heavy install`; `heavy uninstall` removes it) -->";
const END: &str = "<!-- heavy:end -->";
const SUBMIT_ANYWHERE: &str = "\
- Submit: `heavy run --mem 8G -- <command>`. Heavy waits for room, which can take a long time, then runs the job.
  Run it in the background if you can. If you can't, or slow commands get cut off, start it with
  `nohup heavy run --mem 8G -- <command> > job.log 2>&1 &`, then run `heavy wait <id>`: it ends when the job does,
  with the job's exit code. `heavy status` shows the id. If the wait gets cut off, run it again.
- Heavy has to see the whole computer and write to its own folder, `~/.heavy`. If your commands run in a sandbox,
  ask the user to let `heavy` run outside it.
";
/// Rules added before the markers existed run from this heading to the next one.
const OLD_START: &str = "# Heavy is the resource manager on this Mac\n";
const CLAUDE_MATCHER: &str = "Bash|mcp__Claude_Code_iOS_Simulator__control";
const OPENCODE_PLUGIN: &str = include_str!("opencode.js");

fn home() -> Res<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| "can't find your home folder".into())
}

fn program(home: &Path) -> PathBuf {
    home.join(".local/bin/heavy")
}

/// How an agent is told to ask Heavy before it runs a command.
enum Check {
    /// An entry in a file that may also hold the user's own settings.
    Entry { file: &'static str, event: &'static str, entry: Value },
    /// A file of our own.
    File { file: &'static str, text: String },
}

fn check_for(agent: Agent) -> Check {
    let option = if agent == Agent::Claude { String::new() } else { format!(" --agent {}", agent.key()) };
    // Without the command, everything is allowed.
    let command = format!(r#"[ -x "$HOME/.local/bin/heavy" ] && "$HOME/.local/bin/heavy" hook{option} || true"#);
    let grouped = |matcher: &str, timeout: i32| {
        json!({"matcher": matcher, "hooks": [{"type": "command", "command": command, "timeout": timeout}]})
    };
    match agent {
        Agent::Claude => Check::Entry { file: "settings.json", event: "PreToolUse", entry: grouped(CLAUDE_MATCHER, 10) },
        Agent::Codex => Check::Entry { file: "hooks.json", event: "PreToolUse", entry: grouped("Bash", 10) },
        // Milliseconds here, seconds everywhere else.
        Agent::Gemini => Check::Entry { file: "settings.json", event: "BeforeTool", entry: grouped("run_shell_command", 10000) },
        Agent::Cursor => Check::Entry { file: "hooks.json", event: "preToolUse",
            entry: json!({"command": command, "matcher": "Shell", "timeout": 10}) },
        Agent::Copilot => Check::File { file: "hooks/heavy.json", text: format!("{:#}\n", json!({
            "version": 1, "hooks": {"preToolUse": [{"type": "command", "bash": command, "timeoutSec": 10}]}})) },
        Agent::OpenCode => Check::File { file: "plugins/heavy.js", text: OPENCODE_PLUGIN.into() },
    }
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
        let part = |p: Option<&Path>| p.and_then(Path::file_name).and_then(|n| n.to_str()).unwrap_or("").to_string();
        let (folder, file) = (part(path.parent()), part(Some(path)));
        let name = if folder == ".claude" { file } else { format!("{}-{file}", folder.trim_start_matches('.')) };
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
        let end = text[from..].find(END).ok_or("Heavy's section has lost its end marker, so I left the file alone")?;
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

/// The rules in words that fit the agent. None: an agent we know nothing about.
fn rules_text(agent: Option<Agent>, total_mb: f64) -> String {
    let mut text = rules_for(cfg!(target_os = "macos")).replace("{GB}", &format!("{:.0}", total_mb / 1024.0));
    match agent.map_or(Background::Unknown, Agent::background) {
        Background::Setting(name) => text = text.replace("run_in_background", name),
        Background::Unknown => {
            if let (Some(from), Some(to)) = (text.find("- Submit: "), text.find("- `--mem` is")) {
                text.replace_range(from..to, SUBMIT_ANYWHERE);
            }
            text = text.replace("which wakes you when it starts", "which ends when it starts");
        }
    }
    if agent != Some(Agent::Claude) {
        // About the Claude desktop app's own simulator tool.
        if let (Some(from), Some(to)) = (text.find("  - This comes before the desktop app"), text.find("  - `heavy sim list` shows")) {
            text.replace_range(from..to, "");
        }
    }
    text
}

pub fn general_rules(cfg: &Config) -> Res<String> {
    Ok(rules_text(None, cfg.memory()?.total_mb))
}

fn with_rules(text: &str, rules: &str) -> Res<String> {
    let (rest, at) = without_rules(text)?;
    let (before, after) = rest.split_at(at.unwrap_or(rest.len()));
    let gap = if before.is_empty() || before.ends_with("\n\n") { "" } else if before.ends_with('\n') { "\n" } else { "\n\n" };
    let next = if after.is_empty() { "" } else { "\n" };
    Ok(format!("{before}{gap}{START}\n{rules}\n{END}\n{next}{after}"))
}

fn is_ours(hook: &Value) -> bool {
    hook["command"].as_str().is_some_and(|c| c.contains("/.local/bin/heavy\" hook") || c.contains("/heavy/hook.py"))
}

/// Take Heavy's check out of the settings, tidying up only what that leaves empty.
fn remove_check(settings: &mut Value, event: &str) -> bool {
    let Some(entries) = settings.get_mut("hooks").and_then(|h| h.get_mut(event)).and_then(Value::as_array_mut) else { return false };
    let mut found = false;
    entries.retain_mut(|g| {
        if is_ours(g) {
            found = true;
            return false;
        }
        let Some(list) = g.get_mut("hooks").and_then(Value::as_array_mut) else { return true };
        let before = list.len();
        list.retain(|h| !is_ours(h));
        found |= list.len() < before;
        !(list.is_empty() && before > 0)
    });
    if found && entries.is_empty() {
        if let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) {
            hooks.shift_remove(event);
            if hooks.is_empty() {
                settings.as_object_mut().map(|s| s.shift_remove("hooks"));
            }
        }
    }
    found
}

fn has_check(settings: &Value, event: &str, entry: &Value) -> bool {
    let entries = settings["hooks"][event].as_array();
    let ours: Vec<&Value> = entries.into_iter().flatten()
        .filter(|g| is_ours(g) || g["hooks"].as_array().is_some_and(|l| l.iter().any(is_ours))).collect();
    ours.len() == 1 && ours[0] == entry
}

fn add_check(settings: &mut Value, event: &str, entry: Value, file: &str) -> Res<()> {
    remove_check(settings, event);
    let odd = format!("{file} isn't laid out as expected, so I left it alone");
    let hooks = settings.as_object_mut().ok_or(odd.clone())?.entry("hooks").or_insert(json!({}));
    let entries = hooks.as_object_mut().ok_or(odd.clone())?.entry(event).or_insert(json!([]));
    entries.as_array_mut().ok_or(odd)?.push(entry);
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

/// A file to write, or to delete when there is nothing left to say.
struct Change {
    path: PathBuf,
    old: Option<String>,
    new: Option<String>,
}

fn apply(cfg: &Config, changes: &[Change]) -> Res<()> {
    for c in changes {
        match &c.new {
            Some(new) => {
                if let Some(folder) = c.path.parent() {
                    std::fs::create_dir_all(folder)?;
                }
                write(cfg, &c.path, c.old.as_deref(), new)?;
            }
            None => std::fs::remove_file(&c.path)?,
        }
    }
    Ok(())
}

/// What setting up one agent changes. Changes nothing itself.
fn plan(agent: Agent, folder: &Path, total_mb: f64) -> Res<Vec<Change>> {
    let mut changes = vec![];
    // Of several rules files, use the first that has text, or else make the last.
    let files = agent.rules();
    for (i, file) in files.iter().enumerate() {
        let path = folder.join(file);
        let old = read(&path)?;
        if i + 1 == files.len() || old.as_deref().is_some_and(|t| !t.trim().is_empty()) {
            let new = with_rules(old.as_deref().unwrap_or(""), &rules_text(Some(agent), total_mb))?;
            if old.as_deref() != Some(&new) {
                changes.push(Change { path, old, new: Some(new) });
            }
            break;
        }
    }
    match check_for(agent) {
        Check::File { file, text } => {
            let path = folder.join(file);
            let old = read(&path)?;
            if old.as_deref() != Some(&text) {
                changes.push(Change { path, old, new: Some(text) });
            }
        }
        Check::Entry { file, event, entry } => {
            let path = folder.join(file);
            let old = read(&path)?;
            let mut value = parse(&path, old.as_deref())?;
            if !has_check(&value, event, &entry) {
                if agent == Agent::Cursor && value.get("version").is_none() {
                    value.as_object_mut().map(|v| v.insert("version".into(), json!(1)));
                }
                add_check(&mut value, event, entry, file)?;
                changes.push(Change { path, old, new: Some(pretty(&value)?) });
            }
        }
    }
    Ok(changes)
}

/// Heavy's check needs version 2 of OpenCode, and in version 1 a rules file would hide the user's Claude rules.
fn opencode_problem(home: &Path) -> Option<&'static str> {
    let usual = ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from);
    let own = [".opencode/bin", ".local/bin", ".bun/bin", ".npm-global/bin"].map(|d| home.join(d));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let program = std::env::split_paths(&path).chain(usual).chain(own).map(|d| d.join("opencode")).find(|p| p.is_file());
    let Some(program) = program else { return Some("I can't find the opencode command to check its version") };
    let said = std::process::Command::new(program).arg("--version").output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let number = said.split_whitespace().last().unwrap_or("").trim_start_matches('v');
    let major = number.split('.').next().and_then(|n| n.parse::<u32>().ok()).unwrap_or(0);
    (major < 2).then_some("Heavy needs OpenCode 2 or later")
}

pub fn install(cfg: &Config) -> Res<i32> {
    let home = home()?;
    let target = program(&home);
    let total_mb = cfg.memory()?.total_mb;
    // Work everything out first, so a problem with one file leaves that agent untouched.
    let (mut ready, mut changes) = (vec![], vec![]);
    for agent in ALL {
        let folder = agent.folder(&home);
        if !folder.is_dir() {
            continue;
        }
        let problem = if agent == Agent::OpenCode { opencode_problem(&home) } else { None };
        match problem.map_or_else(|| plan(agent, &folder, total_mb), |p| Err(p.into())) {
            Ok(c) => {
                changes.extend(c);
                ready.push(agent);
            }
            Err(e) if agent == Agent::Claude => return Err(e),
            Err(e) => say(&format!("{} isn't set up: {e}", agent.name())),
        }
    }

    let me = std::env::current_exe()?.canonicalize()?;
    if target.canonicalize().ok().as_ref() != Some(&me) {
        let folder = target.parent().ok_or("no folder for the command")?;
        std::fs::create_dir_all(folder)?;
        let temp = folder.join(".heavy.new");
        // Only the contents: copied whole, a download's quarantine mark would come along.
        std::fs::write(&temp, std::fs::read(&me)?)?;
        std::fs::set_permissions(&temp, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        std::fs::rename(&temp, &target)?; // running jobs keep the old copy
    }
    apply(cfg, &changes)?;
    let version = env!("CARGO_PKG_VERSION");
    if ready.is_empty() {
        say(&format!("Heavy {version} is installed, but no coding agent is set up here yet. Run `heavy install` again once one is."));
        return Ok(0);
    }
    let names: Vec<&str> = ready.iter().map(|a| a.name()).collect();
    say(&format!("Heavy {version} is installed for {}. New sessions will use it; restart open ones to give them the rules.",
                 names.join(", ")));
    if ready.contains(&Agent::Codex) {
        say("Codex asks you to trust new hooks: type /hooks in Codex and approve Heavy's");
    }
    Ok(0)
}

pub fn uninstall(cfg: &Config, delete_data: bool) -> Res<i32> {
    let home = home()?;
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
    let mut changes = vec![];
    for agent in ALL {
        let folder = agent.folder(&home);
        for file in agent.rules() {
            let path = folder.join(file);
            let old = read(&path)?;
            let (rest, had) = without_rules(old.as_deref().unwrap_or(""))?;
            if had.is_some() {
                changes.push(Change { path, old, new: Some(rest).filter(|r| !r.trim().is_empty()) });
            }
        }
        match check_for(agent) {
            Check::File { file, .. } => {
                let path = folder.join(file);
                if let Some(old) = read(&path)? {
                    changes.push(Change { path, old: Some(old), new: None });
                }
            }
            Check::Entry { file, event, .. } => {
                let path = folder.join(file);
                let old = read(&path)?.filter(|t| t.contains("/heavy"));
                let mut value = parse(&path, old.as_deref())?;
                if remove_check(&mut value, event) {
                    let only_ours = file == "hooks.json" && value.as_object().is_some_and(|v| v.keys().all(|k| k == "version"));
                    let new = if only_ours { None } else { Some(pretty(&value)?) };
                    changes.push(Change { path, old, new });
                }
            }
        }
    }
    apply(cfg, &changes)?;
    let target = program(&home);
    if target.exists() {
        std::fs::remove_file(&target)?;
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
    say(&if delete_data { format!("its history is deleted. Copies of the files it changed are in {folder}/backups") }
         else { format!("its history is still in {folder}; delete that folder if you don't want it") });
    if sims_open {
        say("simulators it opened are still open; shut down any you don't need");
    }
    say("if you have Heavy.app, quit it and move it to the Trash");
    Ok(0)
}
