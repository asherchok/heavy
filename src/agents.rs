//! The coding agents Heavy can set itself up in, and what differs between them.
use crate::snapshot::outer_agent;
use crate::sys;
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Debug, clap::ValueEnum)]
pub enum Agent { Claude, Codex, Copilot, Cursor, Gemini, Antigravity, OpenCode }

pub const ALL: [Agent; 7] = [Agent::Claude, Agent::Codex, Agent::Copilot, Agent::Cursor, Agent::Gemini, Agent::Antigravity,
                            Agent::OpenCode];

/// How an agent runs a slow command without waiting for it.
pub enum Background {
    /// This setting on the command, and the agent is woken when it ends.
    Setting(&'static str),
    /// Nothing we can count on.
    Unknown,
}

impl Agent {
    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "Claude Code",
            Agent::Codex => "Codex",
            Agent::Copilot => "Copilot CLI",
            Agent::Cursor => "Cursor",
            Agent::Gemini => "Gemini CLI",
            Agent::Antigravity => "Antigravity",
            Agent::OpenCode => "OpenCode",
        }
    }

    /// Its name after `heavy hook --agent`.
    pub fn key(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::Copilot => "copilot",
            Agent::Cursor => "cursor",
            Agent::Gemini => "gemini",
            Agent::Antigravity => "antigravity",
            Agent::OpenCode => "open-code",
        }
    }

    /// The user's settings folder for it.
    pub fn folder(self, home: &Path) -> PathBuf {
        let (var, usual) = match self {
            Agent::Claude => ("CLAUDE_CONFIG_DIR", ".claude"),
            Agent::Codex => ("CODEX_HOME", ".codex"),
            Agent::Copilot => ("COPILOT_HOME", ".copilot"),
            Agent::Cursor => ("", ".cursor"),
            Agent::Gemini => ("", ".gemini"),
            Agent::Antigravity => ("", ".gemini/config"),
            Agent::OpenCode => ("OPENCODE_CONFIG_DIR", ".config/opencode"),
        };
        std::env::var_os(var).filter(|d| !var.is_empty() && !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(usual))
    }

    /// Files it reads in every session, the one it prefers first. Cursor has none.
    pub fn rules(self) -> &'static [&'static str] {
        match self {
            Agent::Claude => &["CLAUDE.md"],
            Agent::Codex => &["AGENTS.override.md", "AGENTS.md"], // it reads only the first that has text
            Agent::Copilot => &["copilot-instructions.md"],
            Agent::Cursor => &[],
            Agent::Antigravity => &["../GEMINI.md"], // the same file as Gemini CLI's
            Agent::Gemini => &["GEMINI.md"],
            Agent::OpenCode => &["AGENTS.md"],
        }
    }

    /// Someone has used Heavy with the real agent and a real model, from asking to getting the result.
    pub fn tried(self) -> bool {
        matches!(self, Agent::Claude | Agent::Codex | Agent::Antigravity)
    }

    /// What the user should know about this one.
    pub fn note(self) -> &'static str {
        match self {
            Agent::Codex => "Codex asks you to approve Heavy's check: type /hooks in Codex.",
            Agent::Cursor => "It hears of Heavy only when it tries to start a big job itself.",
            Agent::OpenCode => "Tried with the real tool, but only with a pretend AI model.",
            _ => "",
        }
    }

    pub fn background(self) -> Background {
        match self {
            Agent::Claude => Background::Setting("run_in_background"),
            Agent::OpenCode => Background::Setting("background"),
            _ => Background::Unknown,
        }
    }

    /// The reply that stops a command and tells the agent why.
    pub fn refusal(self, why: &str) -> Value {
        match self {
            Agent::Claude | Agent::Codex => serde_json::json!({"hookSpecificOutput": {
                "hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": why}}),
            Agent::Copilot => serde_json::json!({"permissionDecision": "deny", "permissionDecisionReason": why}),
            Agent::Cursor => serde_json::json!({"permission": "deny", "agent_message": why,
                "user_message": "Heavy asked the agent to submit this job to it first."}),
            Agent::Gemini | Agent::Antigravity | Agent::OpenCode => serde_json::json!({"decision": "deny", "reason": why}),
        }
    }
}

/// Set by the agent in every command it runs.
const SESSION_VARS: &[&str] = &["CLAUDE_CODE_SESSION_ID", "CLAUDE_SESSION_ID", "OPENCODE_SESSION_ID", "ANTIGRAVITY_CONVERSATION_ID",
                               "HEAVY_SESSION"];

/// Who is asking. Agents that don't say are known by their own process, which stays the same between commands.
pub fn session_id() -> String {
    if let Some(id) = SESSION_VARS.iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty())) {
        return id;
    }
    let parent = sys::parent_pid();
    let Ok(procs) = sys::processes() else { return format!("pid-{parent}") };
    if let Some(pid) = outer_agent(&procs) {
        return format!("pid-{pid}");
    }
    // An agent we don't know: skip the shells it starts for each command.
    let shells = ["sh", "bash", "zsh", "dash", "fish", "nohup", "env", "timeout", "cmd", "powershell", "pwsh"];
    let mut at = parent;
    for _ in 0..16 {
        match procs.get(&at) {
            Some(p) if p.ppid > 1 && shells.contains(&p.command.rsplit('/').next().unwrap_or("").trim_start_matches('-')) => {
                at = p.ppid;
            }
            _ => break,
        }
    }
    format!("pid-{at}")
}

/// An agent is running this command, rather than a person in a terminal.
pub fn is_agent() -> bool {
    SESSION_VARS[..4].iter().any(|k| std::env::var_os(k).is_some())
        || (std::env::var_os("HEAVY_HOME").is_none() && sys::processes().is_ok_and(|p| outer_agent(&p).is_some()))
}
