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

/// Which shell a command line is written for.
#[derive(Clone, Copy, PartialEq)]
enum Shell { Sh, PowerShell, Cmd }

/// Split a command line into simple commands. None if it can't be understood.
fn split(shell: Shell, command: &str) -> Option<Vec<Vec<String>>> {
    let mut out = if shell == Shell::Sh { segments(command)? } else { windows_segments(shell, command)? };
    if shell != Shell::Sh || cfg!(windows) {
        out.iter_mut().for_each(|seg| windows_names(seg));
    }
    if shell != Shell::Sh {
        for i in 0..out.len() {
            out[i] = plain_command(&out[i], if i > 0 { &out[i - 1] } else { &[] });
        }
        out.retain(|seg| !seg.is_empty());
    }
    Some(out)
}

/// `C:\x\gradlew.bat` becomes `gradlew`, also after `heavy run --`.
fn windows_names(seg: &mut [String]) {
    let at = seg.len() - strip_prefix(seg).len();
    let Some(prog) = seg.get_mut(at) else { return };
    *prog = rules::windows_name(prog);
    if *prog == "heavy" {
        if let Some(dashes) = seg.iter().position(|a| a == "--") {
            windows_names(&mut seg[dashes + 1..]);
        }
    }
}

/// Rewrites `Start-Process x -ArgumentList y` as `x y`, and gives Stop-Process the names piped into it.
fn plain_command(seg: &[String], before: &[String]) -> Vec<String> {
    let words = strip_prefix(seg);
    match words.first().map_or("", String::as_str) {
        "start-process" | "saps" | "start" => {
            let (mut prog, mut args, mut i) = (None, vec![], 1);
            while let Some(word) = words.get(i) {
                i += 1;
                let w = word.to_lowercase();
                let is = |names: &[&str]| w.len() > 2 && names.iter().any(|n| n.starts_with(&w));
                if w.is_empty() || ["/b", "/wait", "/min", "/max"].contains(&w.as_str())
                    || is(&["-filepath", "-argumentlist", "-args", "-wait", "-nonewwindow", "-passthru", "-loaduserprofile", "-usenewenvironment"]) {
                    continue;
                }
                if is(&["-workingdirectory", "-windowstyle", "-verb", "-credential", "-redirectstandardoutput", "-redirectstandarderror",
                        "-redirectstandardinput"]) {
                    i += 1;
                } else if prog.is_none() {
                    prog = Some(rules::windows_name(word));
                } else {
                    args.extend(word.replace('"', " ").split_whitespace().map(String::from)); // one text can hold several
                }
            }
            prog.into_iter().chain(args).collect()
        }
        "stop-process" | "spps" | "kill" => {
            let piped = ["get-process", "gps", "ps"].contains(&before.first().map_or("", String::as_str));
            let names = if piped { &before[1..] } else { &[] };
            std::iter::once("stop-process".to_string()).chain(words[1..].iter().chain(names).cloned()).collect()
        }
        _ => seg.to_vec(),
    }
}

/// `segments` for PowerShell and cmd. Text that PowerShell would only print or store is kept as `_=text`, so it isn't
/// taken for a command.
fn windows_segments(shell: Shell, command: &str) -> Option<Vec<Vec<String>>> {
    let ps = shell == Shell::PowerShell;
    let c: Vec<char> = command.chars().collect();
    let (mut out, mut seg): (Vec<Vec<String>>, Vec<String>) = (vec![], vec![]);
    let mut word: Option<String> = None;
    let (mut text, mut call) = (false, false); // starts with a quote; `&` or `.` came first, so a quoted name is run
    let mut i = 0;
    while i < c.len() {
        let next = c.get(i + 1).copied();
        let starting = seg.is_empty() && word.is_none();
        match c[i] {
            '`' | '^' if ps == (c[i] == '`') => {
                i += if next == Some('\r') && c.get(i + 2) == Some(&'\n') { 3 } else { 2 };
                if !matches!(next, Some('\n' | '\r')) {
                    word.get_or_insert_with(String::new).extend(next);
                }
            }
            '@' if ps && word.is_none() && matches!(next, Some('\'' | '"'))
                && c[i + 2..].iter().find(|x| !matches!(x, ' ' | '\t' | '\r')) == Some(&'\n') => {
                let start = i + 2;
                let end = (start..c.len()).find(|&k| c[k] == '\n' && c.get(k + 1) == next.as_ref() && c.get(k + 2) == Some(&'@'))?;
                text |= starting && !call;
                word = Some(c[start..end].iter().collect());
                i = end + 3;
            }
            q @ ('\'' | '"') if ps || q == '"' => {
                text |= ps && starting && !call;
                let w = word.get_or_insert_with(String::new);
                i += 1;
                loop {
                    match *c.get(i)? {
                        x if x == q && ps && c.get(i + 1) == Some(&q) => i += 1, // doubled: the quote itself
                        x if x == q => break,
                        '`' if ps && q == '"' => i += 1,
                        _ => {}
                    }
                    w.push(*c.get(i)?);
                    i += 1;
                }
                i += 1;
            }
            '#' if ps && word.is_none() => i = (i..c.len()).find(|&k| c[k] == '\n').unwrap_or(c.len()),
            '<' if ps && next == Some('#') => i = (i + 2..c.len()).find(|&k| c[k] == '#' && c.get(k + 1) == Some(&'>'))? + 2,
            '$' if ps && next == Some('{') => {
                let end = (i..c.len()).find(|&k| c[k] == '}')?;
                word.get_or_insert_with(String::new).extend(&c[i..=end]);
                i = end + 1;
            }
            // `$x = gradlew build` runs what follows.
            '=' if ps && ((seg.is_empty() && word.as_ref().is_some_and(|w| w.starts_with('$')))
                || (seg.len() == 1 && seg[0].starts_with('$') && word.as_ref().is_none_or(|w| w == "+"))) => {
                seg.clear();
                word = None;
                text = false;
                i += 1;
            }
            '&' if word.as_ref().is_some_and(|w| w.ends_with('>')) => { // 2>&1
                word.get_or_insert_with(String::new).push('&');
                i += 1;
            }
            '&' if ps && starting && next != Some('&') => {
                call = true;
                i += 1;
            }
            ' ' | '\t' | '\r' | ',' if ps || c[i] != ',' => {
                if ps && seg.is_empty() && !text && word.as_deref() == Some(".") {
                    word = None;
                    call = true;
                }
                seg.extend(word.take());
                i += 1;
            }
            ch if matches!(ch, '&' | '|' | '(' | ')' | '\n') || (ps && matches!(ch, ';' | '{' | '}')) => {
                seg.extend(word.take());
                end_segment(&mut out, &mut seg, text);
                (text, call) = (false, false);
                i += 1;
            }
            ch => {
                word.get_or_insert_with(String::new).push(ch);
                i += 1;
            }
        }
    }
    seg.extend(word);
    end_segment(&mut out, &mut seg, text);
    Some(out)
}

fn end_segment(out: &mut Vec<Vec<String>>, seg: &mut Vec<String>, text: bool) {
    let mut seg = std::mem::take(seg);
    if text || seg.get(1).is_some_and(|w| w == "=") { // the second is an entry in @{ name = value }
        seg.iter_mut().for_each(|w| w.insert_str(0, "_="));
    }
    if !seg.is_empty() {
        out.push(seg);
    }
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
        || (base(&s.replace('\\', "/")).starts_with("train") && s.ends_with(".py"))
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
        "emulator" => args.iter().any(|a| *a == "-avd" || a.starts_with('@')), // inside `heavy run`, this names the job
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

/// What adb is asked to do, after the options that come first. None if those name a device, or there is no request.
fn adb_request<'a>(args: &[&'a str]) -> Option<Vec<&'a str>> {
    let mut i = 0;
    while args.get(i)?.starts_with('-') {
        match args[i] {
            "-s" | "-d" | "-t" => return None,
            "-H" | "-P" | "-L" => i += 2,
            _ => i += 1,
        }
    }
    Some(args[i..].to_vec())
}

/// Commands that would open or close an Android emulator behind Heavy's back.
fn emulator_problem(seg: &[String]) -> Option<String> {
    let args: Vec<&str> = seg[1..].iter().map(String::as_str).collect();
    let closes = || {
        let all = args.join(" ");
        args.first() != Some(&"-d") && (all.ends_with("emu kill") || all.contains("reboot -p"))
    };
    match base(&seg[0]) {
        "emulator" => {
            let name = args.iter().position(|a| *a == "-avd").and_then(|i| args.get(i + 1)).copied()
                .or_else(|| args.iter().find_map(|a| a.strip_prefix('@')))?;
            Some(format!("Heavy shares Android emulators between sessions, so don't open one yourself. Instead run \
                          `heavy sim get --device {name}`, or `--device android` if any phone will do. It reuses a free one or opens one \
                          without a window, and prints the serial to use with adb. Only if the user asked to see its window: \
                          heavy run --mem 4G --stays-open -- emulator -avd {name}"))
        }
        "adb" if args.contains(&"kill-server") => Some("This cuts every session off from its emulator or phone for a moment. If adb is \
            stuck, try `adb reconnect offline` first, and ask the user before stopping it.".into()),
        "flutter" if args.first() == Some(&"emulators") && args.contains(&"--launch") => Some("Heavy shares Android emulators between \
            sessions, so don't open one yourself. Instead run `heavy sim get --device android`, then give Flutter the serial it \
            prints: `flutter run -d <serial>`.".into()),
        "pkill" | "killall" if args.iter().any(|a| a.contains("qemu-system") || *a == "emulator") => Some("This closes every session's \
            emulator, and the user's own. Use `heavy sim done <serial> --close` for the one you have.".into()),
        "stop-process" | "taskkill" if args.iter().map(|a| a.to_lowercase()).any(|a| a.contains("qemu") || a.starts_with("emulator")) =>
            Some("This closes every session's emulator, and the user's own. Use `heavy sim done <serial> --close` for the one you have.".into()),
        "adb" if closes() => Some(
            "Another session may be using that emulator, and closing it like this can lose what was just changed. Tell Heavy instead: \
             `heavy sim done <serial>` when you are finished, with --back 20m if you will return, or --close to close it now. If you \
             started it with `heavy run`, use `heavy cancel <id>`.".into()),
        _ => None,
    }
}

/// Simulator commands that would open, close or wipe one behind Heavy's back.
fn sim_problem(seg: &[String]) -> Option<String> {
    let mut words = seg.iter().map(String::as_str).peekable();
    let prog = base(words.next()?);
    if prog == "open" {
        let sim = seg.iter().any(|a| a == "Simulator" || a.ends_with("/Simulator.app") || a == "com.apple.iphonesimulator");
        return (sim && !seg.iter().any(|a| a == "-CurrentDeviceUDID")).then(|| format!(
            "Heavy stopped this: it opens a window on the user's screen and may start an extra \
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
        "boot" => Some(format!("Heavy shares simulators between sessions, so don't boot one \
                                yourself. Instead {GET_SIM}.")),
        "shutdown" => Some("Another session may be using that simulator. Tell Heavy instead: \
                            `heavy sim done <udid>` when you are finished, with --back 20m if you will return, or \
                            --close to close it now.".into()),
        "erase" | "delete" if rest.contains(&"all") => Some("This wipes every simulator on this computer, including \
            other sessions' and the user's own. Name one UDID that Heavy gave you, or ask the user.".into()),
        _ => None,
    }
}

fn not_yours(c: &sims::Claim) -> String {
    if let Some(serial) = &c.serial {
        return format!("Heavy has given {serial} ({}) to another session, so don't touch it. Get your own: `heavy sim get --device \
                        android`. `heavy sim list` shows who has what.", c.name);
    }
    format!("Heavy has given {} to another session, so don't touch it. Get your own: {GET_SIM}. \
             `heavy sim list` shows who has what.", c.name)
}

/// The simple commands in a command line, including those handed to `bash -c` or `heavy run --`.
fn every_part(shell: Shell, command: &str, depth: usize) -> Vec<Vec<String>> {
    let mut out = vec![];
    for raw in split(shell, command).unwrap_or_default() {
        let mut seg = strip_prefix(&raw);
        if seg.first().is_some_and(|p| base(p) == "heavy") {
            let Some(at) = seg.iter().position(|a| a == "--") else { continue };
            seg = strip_prefix(&seg[at + 1..]);
        }
        match inner(shell, seg).filter(|_| depth < 3) {
            Some((shell, c)) => out.extend(every_part(shell, &c, depth + 1)),
            None if !seg.is_empty() => out.push(seg.to_vec()),
            None => {}
        }
    }
    out
}

/// Uses whichever Android device is there, or all of them, without saying which.
fn any_android(seg: &[String]) -> bool {
    let args: Vec<&str> = seg[1..].iter().map(String::as_str).collect();
    match base(&seg[0]) {
        "adb" => adb_request(&args).is_some_and(|r| {
            ["install", "install-multiple", "uninstall", "shell", "push", "pull", "exec-out", "logcat", "reboot", "root", "unroot",
             "forward", "reverse", "bugreport", "emu", "sync", "remount"].contains(&r[0])
        }),
        "gradle" | "gradlew" => args.iter().any(|a| {
            let task = a.rsplit(':').next().unwrap_or(a);
            ["connected", "install", "uninstall"].iter().any(|t| task.strip_prefix(t).is_some_and(|r| r.starts_with(|c: char| c.is_ascii_uppercase())))
        }),
        _ => false,
    }
}

/// The command uses an Android emulator that belongs to another session, or could.
fn other_sessions_emulator(cfg: &Config, shell: Shell, command: &str, session: &str) -> Option<String> {
    // Inside `heavy run` too, where opening one is fine but closing another session's isn't.
    if let Some(why) = every_part(shell, command, 0).iter().filter(|s| base(&s[0]) != "emulator").find_map(|s| emulator_problem(s)) {
        return Some(why);
    }
    let named = command.contains("emulator-55");
    let set = command.contains("ANDROID_SERIAL=")
        || (shell != Shell::Sh && command.to_lowercase().replace(' ', "").contains("android_serial="));
    let vague = !set && std::env::var_os("ANDROID_SERIAL").is_none()
        && every_part(shell, command, 0).iter().any(|s| any_android(s));
    if !named && !vague {
        return None; // the usual case: skip reading the database
    }
    let others: Vec<_> = sims::claimed_by_other(cfg, session).ok()?.into_iter().filter(|c| c.serial.is_some()).collect();
    if named {
        // `heavy sim done` itself says whose it is, and reading a log or a note about it does no harm.
        let harmless = |s: &[String]| {
            let prog = base(&s[0]);
            (prog == "heavy" && s.get(1).is_some_and(|a| a == "sim"))
                || ["cat", "less", "head", "tail", "grep", "rg", "ls", "echo", "git", "gh", "get-content", "select-string", "write-output",
                    "write-host", "get-childitem"].contains(&prog)
        };
        let words: Vec<String> = split(shell, command)?.into_iter().filter(|s| !harmless(s)).flatten().collect();
        let has = |serial: &str| words.iter().any(|w| w.match_indices(serial).any(|(i, _)| {
            !w[i + serial.len()..].starts_with(|c: char| c.is_ascii_digit())
        }));
        if let Some(c) = others.iter().find(|c| c.serial.as_deref().is_some_and(has)) {
            return Some(not_yours(c));
        }
    }
    let put = if shell == Shell::PowerShell { "$env:ANDROID_SERIAL='<serial>';" } else { "ANDROID_SERIAL=<serial>" };
    (vague && !others.is_empty()).then(|| format!("This doesn't say which Android device to use, so it could use another session's emulator. \
        Put {put} in front of it, or use `adb -s <serial>`, with the serial that `heavy sim get --device android` \
        printed for you. For a phone connected by cable: `adb -d`."))
}

/// The command names a simulator that belongs to another session.
fn other_sessions_sim(cfg: &Config, shell: Shell, command: &str, session: &str) -> Option<String> {
    let segs = split(shell, command)?;
    let words: Vec<String> = segs.iter().filter(|s| !(base(&s[0]) == "heavy" && s.get(1).is_some_and(|a| a == "sim")))
        .flatten().map(|w| w.to_uppercase()).collect();
    let vague = segs.iter().any(|s| s.iter().any(|w| w == "simctl") && s.iter().any(|w| w == "booted"));
    let named = |w: &String| w.as_bytes().windows(9).any(|x| x[8] == b'-' && x[..8].iter().all(u8::is_ascii_hexdigit));
    if !vague && !words.iter().any(named) {
        return None; // the usual case: skip reading the database
    }
    let others: Vec<_> = sims::claimed_by_other(cfg, session).ok()?.into_iter().filter(|c| !c.android()).collect();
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
    (!open).then(|| format!("Heavy shares simulators between sessions. First {GET_SIM}. Then \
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

/// The command inside `bash -c '...'`, `powershell -Command "..."` or `cmd /c ...`, and the shell it is for.
fn inner(shell: Shell, seg: &[String]) -> Option<(Shell, String)> {
    let prog = base(seg.first()?);
    if ["sh", "bash", "zsh"].contains(&prog) {
        let flag = seg.iter().skip(1).position(|t| {
            t.strip_prefix('-').is_some_and(|f| f.ends_with('c') && f.chars().all(|c| c.is_ascii_lowercase()))
        })?;
        return seg.get(flag + 2).map(|c| (Shell::Sh, c.clone()));
    }
    if shell == Shell::Sh && !cfg!(windows) {
        return None;
    }
    let rest = |i: usize| seg[i..].join(" ");
    match prog {
        "cmd" => {
            let at = seg.iter().position(|a| ["/c", "/k", "//c", "//k"].contains(&a.to_lowercase().as_str()))?;
            Some((Shell::Cmd, rest(at + 1)))
        }
        "invoke-expression" | "iex" => Some((Shell::PowerShell, rest(1))),
        "powershell" | "pwsh" => {
            let mut i = 1;
            loop {
                let w = seg.get(i)?.to_lowercase();
                let is = |names: &[&str]| w.len() > 1 && names.iter().any(|n| n.starts_with(&w)); // they can be shortened
                if !w.starts_with('-') {
                    return Some((Shell::PowerShell, rest(i)));
                } else if is(&["-command"]) {
                    return Some((Shell::PowerShell, rest(i + 1)));
                } else if is(&["-file", "-encodedcommand", "-ec"]) {
                    return None;
                }
                i += if is(&["-executionpolicy", "-ep", "-version", "-windowstyle", "-workingdirectory", "-wd", "-outputformat",
                            "-inputformat", "-configurationname"]) { 2 } else { 1 };
            }
        }
        _ => None,
    }
}

/// The program a job is really for: a heavy one if there is any, else the first that isn't just setting up.
pub fn main_program(cfg: &Config, argv: &[String]) -> Option<String> {
    fn all(shell: Shell, seg: &[String], depth: usize, out: &mut Vec<Vec<String>>) {
        let seg = strip_prefix(seg);
        match inner(shell, seg).filter(|_| depth < 3).and_then(|(shell, c)| Some((shell, split(shell, &c)?))) {
            Some((shell, parts)) => parts.iter().for_each(|p| all(shell, p, depth + 1, out)),
            None if !seg.is_empty() => out.push(seg.to_vec()),
            None => {}
        }
    }
    let mut parts = Vec::new();
    let mut argv = argv.to_vec();
    if cfg!(windows) {
        windows_names(&mut argv);
    }
    all(Shell::Sh, &argv, 0, &mut parts);
    let setup = ["cd", "export", "set", "source", ".", "echo", "mkdir", "ulimit", "sleep", "set-location", "start-sleep"];
    parts.iter().find(|p| is_heavy(cfg, p))
        .or_else(|| parts.iter().find(|p| !setup.contains(&base(&p[0]))))
        .or(parts.first())
        .map(|p| base(&p[0]).to_string())
}

/// Why to block the command, or None. `compound` is how the agent's shell hands Heavy several commands at once.
fn check(cfg: &Config, agent: Agent, shell: Shell, command: &str, background: bool, compound: &str, depth: usize) -> Option<Block> {
    // Only agents with such a setting are asked to use it.
    let (background, how) = match agent.background() {
        Background::Setting(name) => (background, format!(" with {name}: true")),
        Background::Unknown => (true, String::new()),
    };
    for raw in split(shell, command)? {
        let seg = strip_prefix(&raw);
        let Some(first) = seg.first() else { continue };
        let prog = base(first);
        if let Some(why) = sim_problem(seg) {
            return block(prog, "would open, close or wipe a simulator without Heavy", why);
        }
        if let Some(why) = emulator_problem(seg) {
            return block(prog, "would open or close an Android emulator without Heavy", why);
        }
        if prog == "heavy" {
            let sub = seg.get(1).map_or("", String::as_str);
            let help = seg.get(2).is_some_and(|a| a == "--help" || a == "-h");
            if sub == "sim" {
                if seg.iter().any(|a| a == "--wait") && !background {
                    return block(prog, "waiting for a simulator must run in the background",
                        format!("Waiting for a simulator can take a long time. Run it again{how}; \
                         Heavy wakes you when it's yours."));
                }
            } else if ["run", "resume", "wait"].contains(&sub) && !background && !help {
                return block(prog, "Heavy jobs must run in the background", format!(
                    "Heavy may keep `heavy {sub}` waiting a long time. Run it again{how}; \
                     you will be woken when it finishes, so don't poll."
                ));
            }
        } else if let Some((shell, command)) = inner(shell, seg).filter(|_| depth < 3) {
            if let Some(b) = check(cfg, agent, shell, &command, background, compound, depth + 1) {
                return Some(b);
            }
        } else if is_heavy(cfg, seg) {
            return block(prog, crate::report::NEEDS_HEAVY, format!(
                "Heavy, this computer's resource manager, stopped this: `{prog}` needs a lot of memory or \
                 CPU, and Heavy decides when there is room for it. Submit it to Heavy as: heavy run --mem <peak estimate, e.g. 8G> -- <command>{}. Add --exclusive for performance tests. For compound commands \
                 use: heavy run -- {compound}. `heavy status` shows what Heavy is running \
                 and who is waiting. Don't work around this; ask the user if Heavy is a problem. When you \
                 mention it, call it \"**Heavy**\", not \"the queue\".",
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
fn command_in(agent: Agent, tool: &str, input: &serde_json::Value) -> Option<(Shell, String)> {
    let powershell = ["PowerShell", "powershell", "pwsh"].contains(&tool);
    if !powershell && !["Bash", "bash", "Shell", "shell", "run_shell_command", "run_command"].contains(&tool) {
        return None;
    }
    // On Windows only Claude Code says which shell it is. The others mostly use PowerShell, which has no `<<`.
    let shell = |c: &str| if powershell || (cfg!(windows) && agent != Agent::Claude && !c.contains("<<")) { Shell::PowerShell } else { Shell::Sh };
    match if tool == "run_command" { &input["CommandLine"] } else { &input["command"] } {
        serde_json::Value::String(c) => Some((shell(c), c.clone())),
        serde_json::Value::Array(words) => {
            let mut words: Vec<String> = words.iter().filter_map(|w| w.as_str().map(String::from)).collect();
            if cfg!(windows) {
                windows_names(&mut words);
            }
            inner(Shell::Sh, &words).or_else(|| Some(words.join(" ")).map(|c| (shell(&c), c)))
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
    let Ok(mut data) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) else { return false };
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
        command_in(agent, tool, &input).and_then(|(shell, c)| {
            let compound = match shell {
                Shell::PowerShell if cfg!(windows) => "powershell -NoProfile -Command '...'",
                Shell::PowerShell => "pwsh -NoProfile -Command '...'",
                _ => "bash -c '...'",
            };
            check(cfg, agent, shell, &c, background, compound, 0).or_else(|| {
                block("simctl", "could touch another session's simulator", other_sessions_sim(cfg, shell, &c, &session)?)
            }).or_else(|| {
                block("adb", "could touch another session's emulator", other_sessions_emulator(cfg, shell, &c, &session)?)
            })
        })
    };
    let Some(b) = blocked else { return false };
    let _ = writeln!(std::io::stdout(), "{}", agent.refusal(&b.why));
    crate::report::note(cfg, &session, "blocked", &b.program, b.detail);
    true
}
