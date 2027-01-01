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
  Add `--background`: `heavy run --background --mem 8G -- <command>` returns at once with the job's id and where its
  output goes, and the job carries on even if your tool ends what a command leaves running (`nohup` and `&` don't
  always survive that). Then run `heavy wait <id>`: it ends when the job does, with the job's exit code. If the wait
  gets cut off, run it again.
- Heavy has to see the whole computer and write to its own folder, `~/.heavy`. If your commands run in a sandbox,
  ask the user to let `heavy` run outside it.
";
const CODEX_SANDBOX: &str = "  ask the user to let `heavy` run outside it: on every `heavy` command, from the first try, set
  `sandbox_permissions` to `require_escalated` and give a short `justification`. If you see
  \"Operation not permitted\", ask again that way instead of stopping.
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
    Entry { file: &'static str, root: &'static str, event: &'static str, entry: Value },
    /// A file of our own.
    File { file: &'static str, text: String },
}

fn check_for(agent: Agent) -> Check {
    let option = if agent == Agent::Claude { String::new() } else { format!(" --agent {}", agent.key()) };
    // Without the command, everything is allowed.
    let otherwise = if agent == Agent::Antigravity { r#"echo '{"decision":"allow"}'"# } else { "true" };
    let command = format!(r#"[ -x "$HOME/.local/bin/heavy" ] && "$HOME/.local/bin/heavy" hook{option} || {otherwise}"#);
    let grouped = |matcher: &str, timeout: i32| {
        json!({"matcher": matcher, "hooks": [{"type": "command", "command": command, "timeout": timeout}]})
    };
    match agent {
        Agent::Claude => Check::Entry { file: "settings.json", root: "hooks", event: "PreToolUse", entry: grouped(CLAUDE_MATCHER, 10) },
        Agent::Codex => Check::Entry { file: "hooks.json", root: "hooks", event: "PreToolUse", entry: grouped("Bash", 10) },
        // Its hooks are grouped under names of our choosing.
        Agent::Antigravity => Check::Entry { file: "hooks.json", root: "heavy", event: "PreToolUse", entry: grouped("^run_command$", 10) },
        // Milliseconds here, seconds everywhere else.
        Agent::Gemini => Check::Entry { file: "settings.json", root: "hooks", event: "BeforeTool", entry: grouped("run_shell_command", 10000) },
        Agent::Cursor => Check::Entry { file: "hooks.json", root: "hooks", event: "preToolUse",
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

/// What sessions on Linux need to know, since Apple's simulators don't exist there.
const ANDROID_ONLY: &str = "\
- Android emulators are shared through Heavy too. Don't start or close one yourself:
  - `heavy sim get` prints the serial of one to use, such as `emulator-5584`. Add `--device \"Pixel 9\"` or `--os 15` only if it
    matters. Use `adb -s <serial>`, and put `ANDROID_SERIAL=<serial>` before Gradle and other tools, which may otherwise use
    every open emulator. It has no window; take screenshots with adb.
  - Exit code 6 means none is free. Heavy says who has what, so choose: `--wait` (in the background), ask for a broader model,
    or do other work first.
  - As soon as you stop using it, `heavy sim done <serial>`. If you will return, add `--back 20m`; also add `--reserve` if your
    app must still be on screen when you return. Build first, then get one, and not from inside a `heavy run` job.
  - `heavy sim list` shows every open emulator. Leave the user's own ones alone.";

fn rules_for(mac: bool) -> String {
    if mac {
        return RULES.trim().to_string();
    }
    let (mut out, mut skip) = (vec![], false);
    for line in RULES.trim().lines() {
        if line.starts_with("- ") {
            skip = line.starts_with("- Simulators and emulators");
            if skip {
                out.push(ANDROID_ONLY);
            }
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
            text = text.replace("which wakes you when it starts", "which ends when it starts")
                .replace("First run `heavy resume <id>` in the background", "First run `heavy resume <id> --background`");
        }
    }
    if agent == Some(Agent::Codex) {
        text = text.replace("  ask the user to let `heavy` run outside it.\n", CODEX_SANDBOX);
    }
    if matches!(agent, Some(Agent::Gemini | Agent::Antigravity)) {
        text = text.replace("  ask the user to let `heavy` run outside it.\n", "  ask the user to let `heavy` run outside it. In \
            Antigravity, if\n  `run_command` has a `BypassSandbox` setting, set it to true on every `heavy` command, from the first try.\n  \
            If it has none, there is no sandbox, so leave it out.\n");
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
fn remove_check(settings: &mut Value, root: &str, event: &str) -> bool {
    let Some(entries) = settings.get_mut(root).and_then(|h| h.get_mut(event)).and_then(Value::as_array_mut) else { return false };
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
        if let Some(hooks) = settings.get_mut(root).and_then(Value::as_object_mut) {
            hooks.shift_remove(event);
            if hooks.is_empty() {
                settings.as_object_mut().map(|s| s.shift_remove(root));
            }
        }
    }
    found
}

fn has_check(settings: &Value, root: &str, event: &str, entry: &Value) -> bool {
    let entries = settings[root][event].as_array();
    let ours: Vec<&Value> = entries.into_iter().flatten()
        .filter(|g| is_ours(g) || g["hooks"].as_array().is_some_and(|l| l.iter().any(is_ours))).collect();
    ours.len() == 1 && ours[0] == entry
}

fn add_check(settings: &mut Value, root: &str, event: &str, entry: Value, file: &str) -> Res<()> {
    remove_check(settings, root, event);
    let odd = format!("{file} isn't laid out as expected, so I left it alone");
    let hooks = settings.as_object_mut().ok_or(odd.clone())?.entry(root).or_insert(json!({}));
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
    for (i, c) in changes.iter().enumerate() {
        if changes[..i].iter().any(|before| before.path == c.path) {
            continue; // the same change, for another agent that reads this file
        }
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
        let path = tidy(&folder.join(file));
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
        Check::Entry { file, root, event, entry } => {
            let path = folder.join(file);
            let old = read(&path)?;
            let mut value = parse(&path, old.as_deref())?;
            if !has_check(&value, root, event, &entry) {
                if agent == Agent::Cursor && value.get("version").is_none() {
                    value.as_object_mut().map(|v| v.insert("version".into(), json!(1)));
                }
                add_check(&mut value, root, event, entry, file)?;
                changes.push(Change { path, old, new: Some(pretty(&value)?) });
            }
        }
    }
    Ok(changes)
}

/// What taking Heavy out of one agent changes. Leaves alone what the agents in `keep` still use.
fn plan_removal(agent: Agent, home: &Path, keep: &[Agent]) -> Res<Vec<Change>> {
    let mut changes = vec![];
    let folder = agent.folder(home);
    for file in agent.rules() {
        let path = tidy(&folder.join(file));
        if keep.iter().any(|k| k.rules().iter().any(|f| tidy(&k.folder(home).join(f)) == path)) {
            continue;
        }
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
        Check::Entry { file, root, event, .. } => {
            let path = folder.join(file);
            let old = read(&path)?.filter(|t| t.contains("/heavy"));
            let mut value = parse(&path, old.as_deref())?;
            if remove_check(&mut value, root, event) {
                let only_ours = file == "hooks.json" && value.as_object().is_some_and(|v| v.keys().all(|k| k == "version"));
                let new = if only_ours { None } else { Some(pretty(&value)?) };
                changes.push(Change { path, old, new });
            }
        }
    }
    Ok(changes)
}

/// The path without `..`, so two agents' shared file counts as one.
fn tidy(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        if part == std::path::Component::ParentDir { out.pop(); } else { out.push(part); }
    }
    out
}

/// Find a command where agents usually put themselves; the app doesn't get the terminal's PATH.
fn find_program(home: &Path, name: &str) -> Option<PathBuf> {
    let usual = ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from);
    let own = [".opencode/bin", ".local/bin", ".bun/bin", ".npm-global/bin"].map(|d| home.join(d));
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).chain(usual).chain(own).map(|d| d.join(name)).find(|p| p.is_file())
}

fn is_found(agent: Agent, home: &Path) -> bool {
    // Antigravity keeps its files inside Gemini CLI's folder, so that folder alone proves nothing. Its app, terminal
    // version and editor each have their own folder there, and share `config`, which may not exist yet.
    let antigravity = || ["config", "antigravity", "antigravity-cli", "antigravity-ide"].iter()
        .any(|d| home.join(".gemini").join(d).is_dir()) || find_program(home, "agy").is_some();
    match agent {
        Agent::Antigravity => antigravity(),
        Agent::Gemini => agent.folder(home).is_dir() && (!antigravity() || find_program(home, "gemini").is_some()),
        _ => agent.folder(home).is_dir(),
    }
}

fn is_on(agent: Agent, home: &Path) -> bool {
    let folder = agent.folder(home);
    match check_for(agent) {
        Check::File { file, .. } => folder.join(file).is_file(),
        Check::Entry { file, root, event, .. } => {
            let path = folder.join(file);
            read(&path).and_then(|t| parse(&path, t.as_deref())).is_ok_and(|v| {
                v[root][event].as_array().into_iter().flatten()
                    .any(|g| is_ours(g) || g["hooks"].as_array().is_some_and(|l| l.iter().any(is_ours)))
            })
        }
    }
}

fn plan_setup(agent: Agent, home: &Path, total_mb: f64) -> Res<Vec<Change>> {
    if !is_found(agent, home) {
        return Err("it isn't on this computer".into());
    }
    if let Some(problem) = if agent == Agent::OpenCode { opencode_problem(home) } else { None } {
        return Err(problem.into());
    }
    plan(agent, &agent.folder(home), total_mb)
}

/// Agents the user said no to. Without the file, they haven't been asked.
fn declined(cfg: &Config) -> Option<Vec<Agent>> {
    let text = std::fs::read_to_string(cfg.home.join("agents-off")).ok()?;
    Some(ALL.into_iter().filter(|a| text.lines().any(|l| l == a.key())).collect())
}

fn decline(cfg: &Config, agents: &[Agent]) -> Res<()> {
    sys::private_dir(&cfg.home)?;
    Ok(std::fs::write(cfg.home.join("agents-off"), agents.iter().map(|a| format!("{}\n", a.key())).collect::<String>())?)
}

fn names(agents: &[Agent]) -> String {
    agents.iter().map(|a| a.name()).collect::<Vec<_>>().join(", ")
}

fn keys(agents: &[Agent]) -> String {
    agents.iter().map(|a| a.key()).collect::<Vec<_>>().join(" ")
}

pub fn list_agents(cfg: &Config, as_json: bool) -> Res<i32> {
    let home = home()?;
    let total_mb = cfg.memory()?.total_mb;
    let no = declined(cfg).unwrap_or_default();
    let shown = ALL.into_iter().filter(|a| is_found(*a, &home) || is_on(*a, &home));
    let rows: Vec<(Agent, bool, String)> = shown.map(|a| {
        let on = is_on(a, &home);
        let problem = if on { None } else { plan_setup(a, &home, total_mb).err() };
        (a, on, problem.map_or(String::new(), |e| e.to_string()))
    }).collect();
    let mut out = String::new();
    if as_json {
        out = Value::from(rows.iter().map(|(a, on, problem)| json!({"key": a.key(), "name": a.name(), "on": on,
            "declined": no.contains(a), "tried": a.tried(), "note": a.note(), "problem": problem})).collect::<Vec<_>>()).to_string() + "\n";
    } else {
        for (a, on, problem) in &rows {
            let more = [if a.tried() { "" } else { "Not fully tested yet." }, a.note(), problem].into_iter()
                .filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ");
            out += format!("{:<4}{:<12} {:<12} {more}", if *on { "on" } else { "off" }, a.key(), a.name()).trim_end();
            out += "\n";
        }
        out += if rows.is_empty() { "No coding agents found\n" } else { "Change this with `heavy agents on <name>` or `heavy agents off <name>`\n" };
    }
    let _ = std::io::Write::write_all(&mut std::io::stdout(), out.as_bytes());
    Ok(0)
}

/// Turn Heavy on or off for some agents, and remember it.
pub fn set_agents(cfg: &Config, agents: &[Agent], on: bool) -> Res<i32> {
    let home = home()?;
    if on && !program(&home).exists() {
        say("the heavy command isn't installed yet; run `heavy install`");
        return Ok(EX_USAGE);
    }
    let total_mb = cfg.memory()?.total_mb;
    let keep: Vec<Agent> = ALL.into_iter().filter(|a| !agents.contains(a) && is_on(*a, &home)).collect();
    let (mut done, mut failed) = (vec![], false);
    for &agent in agents {
        let result = if on { plan_setup(agent, &home, total_mb) } else { plan_removal(agent, &home, &keep) };
        match result.and_then(|c| apply(cfg, &c)) {
            Ok(()) => done.push(agent),
            Err(e) => {
                failed = true;
                say(&format!("{} is unchanged: {e}", agent.name()));
            }
        }
    }
    let mut no = declined(cfg).unwrap_or_default();
    no.retain(|a| !done.contains(a));
    if !on {
        no.extend(&done);
    }
    decline(cfg, &no)?;
    if !done.is_empty() {
        say(&if on { format!("Heavy is on for {}. Restart open sessions so they know about it.", names(&done)) }
             else { format!("Heavy is off for {}: its big jobs no longer wait for memory. Open sessions may remember Heavy until \
                             restarted.", names(&done)) });
        if on && done.contains(&Agent::Codex) {
            say(Agent::Codex.note());
        }
    }
    Ok(failed as i32)
}

/// Heavy's check needs version 2 of OpenCode, and in version 1 a rules file would hide the user's Claude rules.
fn opencode_problem(home: &Path) -> Option<&'static str> {
    let Some(program) = find_program(home, "opencode") else { return Some("I can't find the opencode command to check its version") };
    let said = std::process::Command::new(program).arg("--version").output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let number = said.split_whitespace().last().unwrap_or("").trim_start_matches('v');
    let major = number.split('.').next().and_then(|n| n.parse::<u32>().ok()).unwrap_or(0);
    (major < 2).then_some("Heavy needs OpenCode 2 or later")
}

/// Without a choice, a first install covers every agent found. Later ones only refresh those that are on, so an update
/// never adds Heavy to an agent the user wasn't asked about.
pub fn install(cfg: &Config, choice: Option<Vec<Agent>>) -> Res<i32> {
    let home = home()?;
    let target = program(&home);
    let total_mb = cfg.memory()?.total_mb;
    let found: Vec<Agent> = ALL.into_iter().filter(|a| is_found(*a, &home)).collect();
    let on: Vec<Agent> = ALL.into_iter().filter(|a| is_on(*a, &home)).collect();
    let no = declined(cfg);
    let wanted = match &choice {
        Some(c) => c.clone(),
        None if on.is_empty() && no.is_none() => found.clone(),
        None => on.clone(),
    };
    // Work everything out first, so a problem with one file leaves that agent untouched.
    let (mut ready, mut changes) = (vec![], vec![]);
    for &agent in &wanted {
        match plan_setup(agent, &home, total_mb) {
            Ok(c) => {
                changes.extend(c);
                ready.push(agent);
            }
            Err(e) if agent == Agent::Claude => return Err(e),
            Err(e) => say(&format!("{} isn't set up: {e}", agent.name())),
        }
    }
    for &agent in on.iter().filter(|a| !wanted.contains(a)) {
        changes.extend(plan_removal(agent, &home, &wanted)?);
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
    let left: Vec<Agent> = found.into_iter().filter(|a| !wanted.contains(a)).collect();
    if choice.is_some() {
        decline(cfg, &left)?;
    }
    let version = env!("CARGO_PKG_VERSION");
    if ready.is_empty() {
        say(&format!("Heavy {version} is installed, but no coding agent is set up here. See `heavy agents`."));
        return Ok(0);
    }
    say(&format!("Heavy {version} is installed for {}. New sessions will use it; restart open ones to give them the rules.", names(&ready)));
    if ready.contains(&Agent::Codex) && !on.contains(&Agent::Codex) {
        say(Agent::Codex.note());
    }
    let new: Vec<Agent> = left.into_iter().filter(|a| choice.is_none() && !no.iter().flatten().any(|n| n == a)).collect();
    if !new.is_empty() {
        say(&format!("Also found: {}. To use Heavy there too: `heavy agents on {}`", names(&new), keys(&new)));
    }
    if on.is_empty() {
        say("To choose which agents use Heavy: `heavy agents`");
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
        changes.extend(plan_removal(agent, &home, &[])?);
    }
    apply(cfg, &changes)?;
    let target = program(&home);
    // The choice of agents goes too, or installing again would set up none.
    for file in [&target, &cfg.home.join("agents-off")] {
        if file.exists() {
            std::fs::remove_file(file)?;
        }
    }
    if delete_data {
        for name in ["queue.db", "queue.db-journal", "queue.db-wal", "queue.db-shm", "history.db", "history.db-journal",
                     "history.db-wal", "history.db-shm", "off", "together", "reserve", "commands.txt", "tidy.lock"] {
            match std::fs::remove_file(cfg.home.join(name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        for log in std::fs::read_dir(cfg.home.join("logs")).into_iter().flatten().flatten() {
            std::fs::remove_file(log.path())?;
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
