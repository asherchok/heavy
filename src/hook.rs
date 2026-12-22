//! What agents ask before running a command: sends known heavy shell commands through `heavy run`.
//!
//! Anything it can't understand is allowed, so a bug here can't stop ordinary work.
use crate::agents::{session_id, Agent, Background};
use crate::config::Config;
use crate::{rules, sims};
use std::io::{Read, Write};

const SKIP: &[&str] = &["env", "time", "nohup", "nice", "caffeinate", "command", "exec", "sudo", "arch",
                        "then", "do", "else", "if", "while", "until", "!", "{"];

fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Split a shell command into simple commands, leaving out comments and heredoc bodies.
/// None if a quote is never closed.
fn segments(command: &str) -> Option<Vec<Vec<String>>> {
    let c: Vec<char> = command.chars().collect();
    let (mut out, mut seg) = (Vec::new(), Vec::new());
    let mut word: Option<String> = None;
    let mut heredocs: Vec<String> = Vec::new();
    let mut i = 0;
    while i < c.len() {
        match c[i] {
            '\\' => {
                if c.get(i + 1) != Some(&'\n') {
                    word.get_or_insert_with(String::new).extend(c.get(i + 1));
                }
                i += 2;
            }
            '\'' => {
                let end = (i + 1..c.len()).find(|&k| c[k] == '\'')?;
                word.get_or_insert_with(String::new).extend(&c[i + 1..end]);
                i = end + 1;
            }
            '"' => {
                let w = word.get_or_insert_with(String::new);
                i += 1;
                while *c.get(i)? != '"' {
                    if c[i] == '\\' && matches!(c.get(i + 1), Some('"' | '\\' | '$' | '`' | '\n')) {
                        i += 1;
                    }
                    w.push(c[i]);
                    i += 1;
                }
                i += 1;
            }
            '#' if word.is_none() => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
            '<' if c.get(i + 1) == Some(&'<') => {
                if c.get(i + 2) == Some(&'<') {
                    i += 3;
                    continue;
                }
                let mut k = i + 2;
                while matches!(c.get(k), Some('-' | ' ' | '\t' | '\'' | '"' | '\\')) {
                    k += 1;
                }
                let start = k;
                while c.get(k).is_some_and(|x| x.is_alphanumeric() || *x == '_') {
                    k += 1;
                }
                if k > start && !c[start].is_ascii_digit() {
                    heredocs.push(c[start..k].iter().collect());
                }
                while matches!(c.get(k), Some('\'' | '"')) {
                    k += 1;
                }
                i = k;
            }
            ch @ (' ' | '\t' | '\r' | ';' | '&' | '|' | '(' | ')' | '\n') => {
                seg.extend(word.take());
                if !matches!(ch, ' ' | '\t' | '\r') && !seg.is_empty() {
                    out.push(std::mem::take(&mut seg));
                }
                i += 1;
                if ch == '\n' {
                    for end in heredocs.drain(..) {
                        while i < c.len() {
                            let stop = (i..c.len()).find(|&k| c[k] == '\n').unwrap_or(c.len());
                            let line: String = c[i..stop].iter().collect();
                            i = (stop + 1).min(c.len());
                            if line.trim() == end {
                                break;
                            }
                        }
                    }
                }
            }
            ch => {
                word.get_or_insert_with(String::new).push(ch);
                i += 1;
            }
        }
    }
    seg.extend(word);
    if !seg.is_empty() {
        out.push(seg);
    }
    Some(out)
}

fn is_assignment(t: &str) -> bool {
    t.split_once('=').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn strip_prefix(seg: &[String]) -> &[String] {
    let (mut i, mut prefixed) = (0, false);
    while let Some(t) = seg.get(i) {
        if SKIP.contains(&base(t)) {
            prefixed = true;
        } else if !is_assignment(t)
            && !(prefixed && (t.starts_with('-') || t.chars().all(|c| c.is_ascii_digit())))
        {
            break;
        }
        i += 1;
    }
    &seg[i..]
}

fn is_ml_script(script: &str) -> bool {
    let s = script.to_lowercase();
    let squashed: String = s.chars().filter(|c| !matches!(c, '-' | '_' | '.' | ' ')).collect();
    ["trellis", "comfyui", "batch3d", "diffusers"].iter().any(|w| s.contains(w))
        || squashed.contains("stablediffusion")
        || (base(&s).starts_with("train") && s.ends_with(".py"))
}

fn is_heavy(cfg: &Config, seg: &[String]) -> bool {
    let prog = base(&seg[0]);
    if let Some(answer) = rules::users(cfg, prog, &seg[1..]) {
        return answer;
    }
    if rules::built_in(prog, &seg[1..]) {
        return true;
    }
    let args: Vec<&str> = seg[1..].iter().map(String::as_str).collect();
    let any = |list: &[&str]| args.iter().any(|a| list.contains(a));
    match prog {
        "xcodebuild" => {
            !args.is_empty()
                && !any(&["-version", "-list", "-showsdks", "-showBuildSettings", "-showdestinations", "-help"])
        }
        "gradle" | "gradlew" => !any(&["--version", "-v", "--stop", "--status", "--help", "tasks"]),
        "emulator" => args.iter().any(|a| *a == "-avd" || a.starts_with('@')),
        "Unity" => true,
        "docker" | "docker-compose" => args.iter().filter(|a| !a.starts_with('-')).take(2).any(|a| *a == "build"),
        "ollama" => args.first() == Some(&"run"),
        _ if prog.starts_with("qemu-system-") => !any(&["--version"]),
        _ if prog.eq_ignore_ascii_case("blender") => any(&["-b", "--background"]),
        _ if prog.strip_prefix("python").is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.')) => {
            !args.iter().take(2).any(|a| *a == "-c")
                && !any(&["--help", "-h"])
                && args.iter().find(|a| !a.starts_with('-')).is_some_and(|s| is_ml_script(s))
        }
        _ => false,
    }
}

const GET_SIM: &str = "run `heavy sim get`, adding --device \"iPhone 17 Pro\" or --os 27.2 only if it matters. It \
    reuses a free simulator or opens one without a window, and prints the UDID to use";

/// Simulator commands that would open, close or wipe one behind Heavy's back.
fn sim_problem(seg: &[String]) -> Option<String> {
    let mut words = seg.iter().map(String::as_str).peekable();
    let prog = base(words.next()?);
    if prog == "open" {
        let sim = seg.iter().any(|a| a == "Simulator" || a.ends_with("/Simulator.app") || a == "com.apple.iphonesimulator");
        return (sim && !seg.iter().any(|a| a == "-CurrentDeviceUDID")).then(|| format!(
            "Heavy, the resource manager, stopped this: it opens a window on the user's screen and may start an extra \
             simulator. You don't need the window to build, test or take screenshots: {GET_SIM}. If the user asked to \
             see it: open -a Simulator --args -CurrentDeviceUDID <udid>."));
    }
    if prog == "xcrun" {
        while words.peek().is_some_and(|w| w.starts_with('-')) {
            words.next();
        }
        words.next().filter(|w| *w == "simctl")?;
    } else if prog != "simctl" {
        return None;
    }
    let rest: Vec<&str> = words.collect();
    match *rest.first()? {
        "boot" => Some(format!("Heavy, the resource manager, shares simulators between sessions, so don't boot one \
                                yourself. Instead {GET_SIM}.")),
        "shutdown" => Some("Another session may be using that simulator. Tell Heavy, the resource manager, instead: \
                            `heavy sim done <udid>` when you are finished, with --back 20m if you will return, or \
                            --close to close it now.".into()),
        "erase" | "delete" if rest.contains(&"all") => Some("This wipes every simulator on this computer, including \
            other sessions' and the user's own. Name one UDID that Heavy gave you, or ask the user.".into()),
        _ => None,
    }
}

fn not_yours(c: &sims::Claim) -> String {
    format!("Heavy, the resource manager, has given {} to another session, so don't touch it. Get your own: {GET_SIM}. \
             `heavy sim list` shows who has what.", c.name)
}

/// The command names a simulator that belongs to another session.
fn other_sessions_sim(cfg: &Config, command: &str, session: &str) -> Option<String> {
    let segs = segments(command)?;
    let words: Vec<String> = segs.iter().filter(|s| !(base(&s[0]) == "heavy" && s.get(1).is_some_and(|a| a == "sim")))
        .flatten().map(|w| w.to_uppercase()).collect();
    let vague = segs.iter().any(|s| s.iter().any(|w| w == "simctl") && s.iter().any(|w| w == "booted"));
    let named = |w: &String| w.as_bytes().windows(9).any(|x| x[8] == b'-' && x[..8].iter().all(u8::is_ascii_hexdigit));
    if !vague && !words.iter().any(named) {
        return None; // the usual case: skip reading the database
    }
    let others = sims::claimed_by_other(cfg, session).ok()?;
    if let Some(c) = others.iter().find(|c| words.iter().any(|w| w.contains(&c.udid.to_uppercase()))) {
        return Some(not_yours(c));
    }
    (vague && !others.is_empty()).then(|| "\"booted\" could pick another session's simulator. Use the UDID that \
        `heavy sim get` printed for you.".to_string())
}

/// Claude's own simulator tool picks or boots a simulator by itself unless it is told which.
fn sim_tool(cfg: &Config, input: &serde_json::Value, session: &str) -> Option<String> {
    let device = input["device"].as_str().or(input["udid"].as_str());
    if let Some(d) = device {
        let others = sims::claimed_by_other(cfg, session).ok()?;
        if let Some(c) = others.iter().find(|c| d.eq_ignore_ascii_case(&c.udid) || d == c.name) {
            return Some(not_yours(c));
        }
    }
    if !matches!(input["action"].as_str(), Some("attach" | "launch")) {
        return None;
    }
    if sims::has_claim(cfg, session, device).ok()? && device.is_some() {
        return None;
    }
    // One the user opened is fine when named.
    let open = device.is_some_and(|d| sims::devices(cfg).is_ok_and(|l| l.iter().any(|x| x.booted && (x.udid.eq_ignore_ascii_case(d) || x.name == d))));
    (!open).then(|| format!("Heavy, the resource manager, shares simulators between sessions. First {GET_SIM}. Then \
                             call this again with that UDID as `device`."))
}

/// A stopped command: what the agent is told, and what the log keeps.
struct Block {
    why: String,
    program: String,
    detail: &'static str,
}

fn block(program: &str, detail: &'static str, why: String) -> Option<Block> {
    Some(Block { why, program: program.into(), detail })
}

/// The command inside `bash -c '...'`.
fn inner(seg: &[String]) -> Option<&String> {
    if !["sh", "bash", "zsh"].contains(&base(seg.first()?)) {
        return None;
    }
    let flag = seg.iter().skip(1).position(|t| {
        t.strip_prefix('-').is_some_and(|f| f.ends_with('c') && f.chars().all(|c| c.is_ascii_lowercase()))
    })?;
    seg.get(flag + 2)
}

/// The program a job is really for: a heavy one if there is any, else the first that isn't just setting up.
pub fn main_program(cfg: &Config, argv: &[String]) -> Option<String> {
    fn all(seg: &[String], depth: usize, out: &mut Vec<Vec<String>>) {
        let seg = strip_prefix(seg);
        match inner(seg).filter(|_| depth < 3).and_then(|c| segments(c)) {
            Some(parts) => parts.iter().for_each(|p| all(p, depth + 1, out)),
            None if !seg.is_empty() => out.push(seg.to_vec()),
            None => {}
        }
    }
    let mut parts = Vec::new();
    all(argv, 0, &mut parts);
    let setup = ["cd", "export", "set", "source", ".", "echo", "mkdir", "ulimit", "sleep"];
    parts.iter().find(|p| is_heavy(cfg, p))
        .or_else(|| parts.iter().find(|p| !setup.contains(&base(&p[0]))))
        .or(parts.first())
        .map(|p| base(&p[0]).to_string())
}

/// Why to block the command, or None.
fn check(cfg: &Config, agent: Agent, command: &str, background: bool, depth: usize) -> Option<Block> {
    // Only agents with such a setting are asked to use it.
    let (background, how) = match agent.background() {
        Background::Setting(name) => (background, format!(" with {name}: true")),
        Background::Unknown => (true, String::new()),
    };
    for raw in segments(command)? {
        let seg = strip_prefix(&raw);
        let Some(first) = seg.first() else { continue };
        let prog = base(first);
        if let Some(why) = sim_problem(seg) {
            return block(prog, "would open, close or wipe a simulator without Heavy", why);
        }
        if prog == "heavy" {
            let sub = seg.get(1).map_or("", String::as_str);
            let help = seg.get(2).is_some_and(|a| a == "--help" || a == "-h");
            if sub == "sim" {
                if seg.iter().any(|a| a == "--wait") && !background {
                    return block(prog, "waiting for a simulator must run in the background",
                        format!("Waiting for a simulator can take a long time. Run it again{how}; \
                         Heavy, the resource manager, wakes you when it's yours."));
                }
            } else if ["run", "resume", "wait"].contains(&sub) && !background && !help {
                return block(prog, "Heavy jobs must run in the background", format!(
                    "Heavy, the resource manager, may keep `heavy {sub}` waiting a long time. Run it again{how}; \
                     you will be woken when it finishes, so don't poll."
                ));
            }
        } else if let Some(command) = inner(seg).filter(|_| depth < 3) {
            if let Some(b) = check(cfg, agent, command, background, depth + 1) {
                return Some(b);
            }
        } else if is_heavy(cfg, seg) {
            return block(prog, crate::report::NEEDS_HEAVY, format!(
                "Heavy, this computer's resource manager, stopped this: `{prog}` needs a lot of memory or \
                 CPU, and Heavy decides when there is room for it. Submit it to Heavy as: heavy run --mem <peak estimate, e.g. 8G> -- <command>{}. Add --exclusive for performance tests. For compound commands \
                 use: heavy run -- bash -c '...'. `heavy status` shows what Heavy is running \
                 and who is waiting. Don't work around this; ask the user if Heavy is a problem. When you \
                 mention it, say \"Heavy, the resource manager\", not \"the queue\".",
                match agent.background() {
                    Background::Setting(_) => format!(",{how}"),
                    Background::Unknown => ". It may wait a long time for room, so add --background after `heavy run`, and run it \
                        outside any sandbox, because Heavy has to see the whole computer. If it gets cut off, it tells \
                        you how to carry on".into(),
                }
            ));
        }
    }
    None
}

/// The shell command an agent is about to run. Agents name things differently, and some send the input as text.
fn command_in(tool: &str, input: &serde_json::Value) -> Option<String> {
    if !["Bash", "bash", "Shell", "shell", "run_shell_command", "run_command"].contains(&tool) {
        return None;
    }
    match if tool == "run_command" { &input["CommandLine"] } else { &input["command"] } {
        serde_json::Value::String(c) => Some(c.clone()),
        serde_json::Value::Array(words) => {
            let words: Vec<String> = words.iter().filter_map(|w| w.as_str().map(String::from)).collect();
            inner(&words).cloned().or_else(|| Some(words.join(" ")))
        }
        _ => None,
    }
}

pub fn main(cfg: &Config, agent: Agent) {
    if !objects(cfg, agent) && agent == Agent::Antigravity {
        // It refuses the command unless told otherwise, whatever its documentation says. This isn't its
        // "auto_approve": the user is still asked wherever they normally would be.
        let _ = writeln!(std::io::stdout(), r#"{{"decision":"allow"}}"#);
    }
}

/// Reads what the agent is about to do, and tells it if Heavy objects.
fn objects(cfg: &Config, agent: Agent) -> bool {
    let mut text = String::new();
    if cfg.is_off() || std::io::stdin().read_to_string(&mut text).is_err() {
        return false;
    }
    let Ok(mut data) = serde_json::from_str::<serde_json::Value>(&text) else { return false };
    if agent == Agent::Antigravity && data["toolCall"].is_object() {
        data["tool_name"] = data["toolCall"]["name"].take();
        data["tool_input"] = data["toolCall"]["args"].take();
        data["session_id"] = data["conversationId"].take();
    }
    let either = |a: &str, b: &str| if data[a].is_null() { data[b].clone() } else { data[a].clone() };
    let tool = either("tool_name", "toolName");
    let tool = tool.as_str().unwrap_or("");
    let mut input = either("tool_input", "toolArgs");
    if let Some(inside) = input.as_str().and_then(|t| serde_json::from_str(t).ok()) {
        input = inside;
    }
    // The commands an agent runs must give the same session as its hook does.
    let session = match agent {
        Agent::Claude | Agent::OpenCode | Agent::Antigravity => data["session_id"].as_str().unwrap_or("").to_string(),
        _ => session_id(),
    };
    let background = matches!(agent.background(), Background::Setting(name) if input[name] == true);
    let blocked = if tool == "mcp__Claude_Code_iOS_Simulator__control" {
        sim_tool(cfg, &input, &session)
            .and_then(|why| block("simulator tool", "that simulator isn't this session's to use", why))
    } else {
        command_in(tool, &input).and_then(|c| {
            check(cfg, agent, &c, background, 0).or_else(|| {
                block("simctl", "could touch another session's simulator", other_sessions_sim(cfg, &c, &session)?)
            })
        })
    };
    let Some(b) = blocked else { return false };
    let _ = writeln!(std::io::stdout(), "{}", agent.refusal(&b.why));
    crate::report::note(cfg, &session, "blocked", &b.program, b.detail);
    true
}
