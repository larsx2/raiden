use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const VIEW_ID: &str = "raiden:tern-sessions";
pub const VIEW_TITLE: &str = "Sessions";
pub const UNDER: &str = "Terminals";
pub const SCREEN_LINES: usize = 40;
const FAR_RIGHT: usize = 24;
pub(super) const SHELLS: [&str; 7] = ["zsh", "bash", "fish", "sh", "dash", "nu", "login"];

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Terminal {
    Tern,
    Rex,
    Herdr,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TerminalView {
    pub terminal: Terminal,
    pub state: State,
    pub groups: Vec<Group>,
    pub problem: Option<String>,
}

impl TerminalView {
    pub fn of(terminal: Terminal, read: Result<SessionsView, String>) -> Self {
        match read {
            Ok(view) => Self {
                terminal,
                state: view.state,
                groups: view.groups,
                problem: None,
            },
            Err(problem) => Self {
                terminal,
                state: State::Open,
                groups: Vec::new(),
                problem: Some(problem),
            },
        }
    }
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    Claude,
    Omp,
    Codex,
    Opencode,
    Shell,
    Other,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Tab {
    pub id: String,
    pub window: String,
    pub title: String,
    pub folder: String,
    pub shown: String,
    pub number: u64,
    pub agent: Agent,
    pub program: String,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: String,
    pub name: String,
    pub on_screen: bool,
    pub tabs: Vec<Tab>,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Open,
    Closed,
    Missing,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct SessionsView {
    pub state: State,
    pub groups: Vec<Group>,
}

impl SessionsView {
    pub fn empty(state: State) -> Self {
        Self {
            state,
            groups: Vec::new(),
        }
    }
}

pub fn windows(inspect: &str) -> Vec<String> {
    let Ok(found) = serde_json::from_str::<Value>(inspect) else {
        return Vec::new();
    };
    let mut keys: Vec<String> = Vec::new();
    for client in found["clients"].as_array().into_iter().flatten() {
        if client["kind"] != "window" {
            continue;
        }
        if let Some(key) = client["window"].as_str()
            && !keys.iter().any(|known| known == key)
        {
            keys.push(key.to_owned());
        }
    }
    keys
}

pub fn groups(
    listing: &str,
    window: &str,
    home: &Path,
    real: impl Fn(&str) -> String,
) -> Result<Vec<Group>, String> {
    let found: Value = serde_json::from_str(listing)
        .map_err(|error| format!("Raiden could not read Tern's sessions ({error})"))?;
    let mut groups = Vec::new();
    for session in found["sessions"].as_array().into_iter().flatten() {
        let mut tabs = Vec::new();
        for tab in session["tabs"].as_array().into_iter().flatten() {
            let live: Vec<&Value> = tab["blocks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|block| block["live"] == true)
                .collect();
            let Some(block) = live
                .iter()
                .find(|block| block["focused"] == true)
                .or_else(|| live.first())
            else {
                continue;
            };
            let Some(id) = id_of(&block["id"]) else {
                continue;
            };
            let folder = real(block["cwd"].as_str().unwrap_or_default());
            tabs.push(Tab {
                id,
                window: window.to_owned(),
                title: clean_title(
                    tab["name"]
                        .as_str()
                        .filter(|name| !name.trim().is_empty())
                        .or_else(|| block["title"].as_str())
                        .unwrap_or_default(),
                ),
                shown: shown_folder(&folder, home),
                folder,
                number: tab["number"].as_u64().unwrap_or_default(),
                agent: Agent::Shell,
                program: String::new(),
            });
        }
        let Some(session_id) = id_of(&session["id"]) else {
            continue;
        };
        if tabs.is_empty() {
            continue;
        }
        groups.push(Group {
            id: session_id,
            name: session["name"].as_str().unwrap_or_default().to_owned(),
            on_screen: session["shown"] == true,
            tabs,
        });
    }
    Ok(groups)
}

fn id_of(value: &Value) -> Option<String> {
    value
        .as_u64()
        .map(|id| id.to_string())
        .or_else(|| value.as_str().filter(|id| is_id(id)).map(str::to_owned))
}

pub fn new_block(answer: &str) -> Option<String> {
    let found: Value = serde_json::from_str(answer).ok()?;
    id_of(&found["block"])
}

pub fn is_id(text: &str) -> bool {
    !text.is_empty() && text.len() <= 20 && text.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn is_window(text: &str) -> bool {
    text.len() <= 64
        && !text.starts_with('-')
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

pub fn clean_title(title: &str) -> String {
    title
        .chars()
        .filter(|letter| !is_private_use(*letter) && !letter.is_control())
        .collect::<String>()
        .trim()
        .to_owned()
}

fn is_private_use(letter: char) -> bool {
    matches!(letter, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}')
}

pub fn shown_folder(folder: &str, home: &Path) -> String {
    let home = home.to_string_lossy();
    if home.is_empty() || home == "/" {
        return folder.to_owned();
    }
    match folder.strip_prefix(home.as_ref()) {
        Some("") => "~".to_owned(),
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => folder.to_owned(),
    }
}

pub fn foreground_arguments(process: &str) -> Option<String> {
    let found: Value = serde_json::from_str(process).ok()?;
    let words: Vec<&str> = found["foreground"]["argv"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

pub fn agent_of(process: &str) -> (Agent, String) {
    let Ok(found) = serde_json::from_str::<Value>(process) else {
        return (Agent::Shell, String::new());
    };
    let front = &found["foreground"];
    let first = front["argv"][0]
        .as_str()
        .or_else(|| front["name"].as_str())
        .unwrap_or_default();
    let name = base_name(first.trim_start_matches('-'));
    let agent = match name.as_str() {
        "" => Agent::Shell,
        shell if SHELLS.contains(&shell) => Agent::Shell,
        "node" | "bun" | "deno" => front["argv"][1]
            .as_str()
            .and_then(agent_in_script)
            .unwrap_or(Agent::Other),
        named => agent_named(named).unwrap_or(Agent::Other),
    };
    let program = if agent == Agent::Other {
        name
    } else {
        String::new()
    };
    (agent, program)
}

pub(super) fn base_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub(super) fn agent_named(name: &str) -> Option<Agent> {
    match name {
        "claude" => Some(Agent::Claude),
        "omp" => Some(Agent::Omp),
        "codex" => Some(Agent::Codex),
        "opencode" => Some(Agent::Opencode),
        _ => None,
    }
}

pub(super) fn agent_in_script(script: &str) -> Option<Agent> {
    let script = script.to_lowercase();
    let stem = base_name(&script);
    let stem = stem.split('.').next().unwrap_or_default();
    agent_named(stem).or_else(|| {
        [
            ("claude-code", Agent::Claude),
            ("oh-my-pi", Agent::Omp),
            ("/codex", Agent::Codex),
            ("opencode", Agent::Opencode),
        ]
        .into_iter()
        .find(|(part, _)| script.contains(part))
        .map(|(_, agent)| agent)
    })
}

pub fn screen_lines(capture: &str) -> Vec<String> {
    let mut lines: Vec<String> = capture
        .lines()
        .map(|line| {
            let line = line.trim_end();
            let indent = line.len() - line.trim_start().len();
            if indent >= FAR_RIGHT { line.trim_start() } else { line }.to_owned()
        })
        .collect();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    let rules: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| is_rule(line))
        .map(|(at, _)| at)
        .collect();
    if let [.., before, _] = rules[..]
        && lines.len() - before <= 8
    {
        lines.truncate(before);
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
    }
    let mut kept: Vec<String> = Vec::new();
    for line in lines {
        if line.is_empty() && kept.last().is_none_or(String::is_empty) {
            continue;
        }
        kept.push(line);
    }
    let skip = kept.len().saturating_sub(SCREEN_LINES);
    kept.split_off(skip)
}

fn is_rule(line: &str) -> bool {
    let line = line.trim();
    line.chars().count() >= 12 && line.chars().all(|letter| matches!(letter, '─' | '━'))
}

#[cfg(test)]
mod tests;
