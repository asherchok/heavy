//! Which commands count as heavy: a built-in list, plus the user's own in ~/.heavy/commands.txt.
//! Rules guide agents working for the user; they are not a security barrier.
use crate::config::Config;
use crate::{say, Res};
use std::io::Write;

/// The first matching line wins, so the "light" exceptions come first.
const BUILT_IN: &str = "
light ffmpeg -frames:v
light ffmpeg -vframes
heavy ffmpeg *libx26*
heavy ffmpeg *videotoolbox*
heavy ffmpeg *prores*
heavy ffmpeg *libvpx*
heavy ffmpeg *libaom*
heavy ffmpeg *svtav1*
heavy ffmpeg -filter_complex
heavy godot* --export*
heavy godot* --import
heavy UnrealBuildTool*
heavy UnrealEditor*
heavy RunUAT*
heavy pytest -n*
heavy pytest --numprocesses*
heavy python* pytest -n*
heavy python* pytest --numprocesses*
heavy cargo build --release
heavy cargo test --release
heavy cargo bench
heavy cargo install
heavy swift build release
heavy swift test release
";

const TEMPLATE: &str = "\
# Your own rules for which commands go through Heavy, the resource manager.
#
#   heavy <program> [words...]    send it to Heavy
#   light <program> [words...]    never stop it
#
# Every word must appear somewhere in the command. * stands for anything. Capitals don't matter.
# The first matching line wins, and these lines beat Heavy's own. Changes apply straight away.
# `heavy commands` shows this file followed by the built-in list.
#
# Examples (remove the # to use one):
# heavy npm run build
# heavy npx playwright test
# heavy python* run_all_tests.py
# light cargo build --release
";

/// `*` matches any run of characters.
fn glob(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = text.strip_prefix(first) else { return false };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else { return rest.is_empty() };
    for p in parts {
        match rest.find(p) {
            Some(i) => rest = &rest[i + p.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

fn find(rules: &str, prog: &str, args: &[String]) -> Option<bool> {
    let (prog, args) = (prog.to_lowercase(), args.iter().map(|a| a.to_lowercase()).collect::<Vec<_>>());
    rules.lines().map(str::trim).filter(|l| !l.starts_with('#')).find_map(|line| {
        let line = line.to_lowercase();
        let mut words = line.split_whitespace();
        let heavy = match words.next()? {
            "heavy" => true,
            "light" => false,
            _ => return None,
        };
        (glob(words.next()?, &prog) && words.all(|w| args.iter().any(|a| glob(w, a)))).then_some(heavy)
    })
}

/// What the user's list says about a command, if anything.
pub fn users(cfg: &Config, prog: &str, args: &[String]) -> Option<bool> {
    find(&std::fs::read_to_string(cfg.home.join("commands.txt")).ok()?, prog, args)
}

pub fn built_in(prog: &str, args: &[String]) -> bool {
    find(BUILT_IN, prog, args).unwrap_or(false)
}

/// Programs that stay open until someone closes them, so they must not keep the slot.
pub fn stays_open(argv: &[String]) -> bool {
    let prog = argv[0].rsplit('/').next().unwrap_or("");
    prog == "emulator" || prog.starts_with("qemu-system-") || (prog == "ollama" && argv.get(1).is_some_and(|a| a == "serve"))
}

/// Show the lists, creating the user's file the first time.
pub fn show(cfg: &Config) -> Res<i32> {
    crate::sys::private_dir(&cfg.home)?;
    let path = cfg.home.join("commands.txt");
    if !path.exists() {
        std::fs::write(&path, TEMPLATE)?;
    }
    say(&format!("your list is {}", path.display()));
    let _ = write!(std::io::stdout(), "{}\n# Built in, after yours. Also built in: xcodebuild, gradle, emulator, Unity, blender -b,\n\
        # docker build, ollama run, qemu, and Python scripts for training or image generation.{BUILT_IN}", std::fs::read_to_string(&path)?);
    Ok(0)
}
