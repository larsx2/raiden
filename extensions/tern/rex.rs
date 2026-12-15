use std::path::Path;

use serde_json::Value;

use super::sessions::{
    Agent, Group, SHELLS, SessionsView, State, Tab, agent_in_script, agent_named, base_name,
    clean_title, shown_folder,
};

pub const APP: &str = "Rex.app";
pub const PROGRAM: &str = "Contents/Helpers/Rex Server.rex/Contents/MacOS/rex";
pub const OSASCRIPT: &str = "/usr/bin/osascript";
pub const UNDER: &str = "Rex";
pub const NO_ANSWER: &str = "Rex did not answer. Raiden will try again.";
pub const NOT_ALLOWED: &str = "Raiden needs your permission to control Rex. Turn it on in System Settings, under Privacy & Security, Automation.";
const NO_AUTOSTART: &str = "--autostart=false";
const TERMINAL: &str = "com.superlogical.terminal";
const NOT_ALLOWED_CODE: &str = "-1743";
const GONE_CODE: &str = "-1728";

pub const SHOW: &str = r#"on run argv
	set wanted to item 1 of argv
	try
		tell application id "com.superlogical.rex" to show (session id wanted)
		return "shown"
	on error number code
		return "error" & tab & code
	end try
end run"#;

fn owned(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

pub fn list_arguments() -> Vec<String> {
    owned(&["ls", "--json", NO_AUTOSTART])
}

pub fn inspect_arguments(session: &str) -> Vec<String> {
    owned(&["session", "inspect", session, "--json", NO_AUTOSTART])
}

pub fn process_arguments(block: &str) -> Vec<String> {
    owned(&["block", "call", "-b", block, "process", NO_AUTOSTART])
}

pub fn title_arguments(block: &str) -> Vec<String> {
    owned(&["block", "call", "-b", block, "title", NO_AUTOSTART])
}

pub fn capture_arguments(block: &str) -> Vec<String> {
    owned(&["capture", "-b", block, "--trim", NO_AUTOSTART])
}

pub fn focus_arguments(session: &str, block: &str) -> Vec<String> {
    owned(&["focus", block, "-s", session, NO_AUTOSTART])
}

pub fn new_tab_arguments(session: &str, folder: &str) -> Vec<String> {
    owned(&[
        "window",
        "new",
        "-s",
        session,
        "--cwd",
        folder,
        "--json",
        NO_AUTOSTART,
    ])
}

pub fn new_session_arguments(folder: &str) -> Vec<String> {
    owned(&["new", "--cwd", folder, "--json", NO_AUTOSTART])
}

pub fn show_arguments(session: &str) -> Vec<String> {
    owned(&["-e", SHOW, "--", session])
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

fn is_kind(text: &str, kind: &str) -> bool {
    text.strip_prefix(kind)
        .and_then(|rest| rest.strip_prefix(':'))
        .is_some_and(is_uuid)
}

pub fn is_session_id(text: &str) -> bool {
    is_kind(text, "session")
}

pub fn is_block_id(text: &str) -> bool {
    is_kind(text, "block")
}

pub fn is_window_id(text: &str) -> bool {
    is_kind(text, "window")
}

pub fn is_folder(text: &str) -> bool {
    text.starts_with('/') && text.len() <= 4096 && !text.chars().any(char::is_control)
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

pub fn sessions(listing: &str) -> Option<Vec<String>> {
    let found: Value = serde_json::from_str(listing).ok()?;
    Some(
        found["sessions"]
            .as_array()?
            .iter()
            .map(|session| text(session, "session_id"))
            .filter(|id| is_session_id(id))
            .map(str::to_owned)
            .collect(),
    )
}

fn default_window_label(window: &str) -> String {
    format!("Window {}", &window[window.len() - 8..])
}

pub fn group(inspect: &str) -> Option<Group> {
    let found: Value = serde_json::from_str(inspect).ok()?;
    let session = text(&found, "session_id");
    if !is_session_id(session) {
        return None;
    }
    let mut tabs = Vec::new();
    for (at, window) in found["windows"].as_array().into_iter().flatten().enumerate() {
        let window_id = text(window, "window_id");
        if !is_window_id(window_id) {
            continue;
        }
        let blocks: Vec<&str> = window["layers"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|layer| layer["blocks"].as_array().into_iter().flatten())
            .filter(|block| text(block, "creator_name") == TERMINAL)
            .map(|block| text(block, "block_id"))
            .filter(|id| is_block_id(id))
            .collect();
        let focused = text(window, "focused_block_id");
        let Some(block) = blocks
            .iter()
            .find(|id| **id == focused)
            .or_else(|| blocks.first())
        else {
            continue;
        };
        let label = clean_title(text(window, "label"));
        tabs.push(Tab {
            id: (*block).to_owned(),
            window: session.to_owned(),
            title: if label == default_window_label(window_id) {
                String::new()
            } else {
                label
            },
            folder: String::new(),
            shown: String::new(),
            number: at as u64 + 1,
            agent: Agent::Shell,
            program: String::new(),
        });
    }
    Some(Group {
        id: session.to_owned(),
        name: clean_title(text(&found, "label")),
        on_screen: false,
        tabs,
    })
}

pub fn program_of(process: &str) -> Option<(Agent, String, String)> {
    let found: Value = serde_json::from_str(process).ok()?;
    let front = &found["foreground"];
    let folder = text(front, "cwd").to_owned();
    let first = Some(text(front, "argv0"))
        .filter(|first| !first.is_empty())
        .unwrap_or_else(|| text(front, "name"));
    let name = base_name(first.trim_start_matches('-'));
    let script = text(front, "script");
    let agent = if name.is_empty() || SHELLS.contains(&name.as_str()) {
        Agent::Shell
    } else if !script.is_empty() {
        agent_in_script(script).unwrap_or(Agent::Other)
    } else {
        agent_named(&name).unwrap_or(Agent::Other)
    };
    let program = if agent == Agent::Other {
        name
    } else {
        String::new()
    };
    Some((agent, program, folder))
}

pub fn title_of(answer: &str) -> String {
    serde_json::from_str::<Value>(answer)
        .map(|found| clean_title(text(&found, "title")))
        .unwrap_or_default()
}

pub fn read(
    rex: impl Fn(&[String]) -> Option<String>,
    home: &Path,
) -> Result<SessionsView, String> {
    let Some(listing) = rex(&list_arguments()) else {
        return Ok(SessionsView::empty(State::Closed));
    };
    let ids = sessions(&listing).ok_or_else(|| NO_ANSWER.to_owned())?;
    let mut groups = Vec::new();
    for id in ids {
        let Some(mut group) = rex(&inspect_arguments(&id)).and_then(|found| group(&found)) else {
            continue;
        };
        for tab in &mut group.tabs {
            let Some((agent, program, folder)) =
                rex(&process_arguments(&tab.id)).and_then(|found| program_of(&found))
            else {
                continue;
            };
            tab.agent = agent;
            tab.program = program;
            tab.shown = shown_folder(&folder, home);
            tab.folder = folder;
            if tab.title.is_empty() && agent != Agent::Shell {
                tab.title = rex(&title_arguments(&tab.id))
                    .map(|found| title_of(&found))
                    .unwrap_or_default();
            }
        }
        if !group.tabs.is_empty() {
            groups.push(group);
        }
    }
    Ok(SessionsView {
        state: State::Open,
        groups,
    })
}

pub fn created_block(answer: &str) -> Option<String> {
    let found: Value = serde_json::from_str(answer).ok()?;
    [
        &found["block_ids"][0],
        &found["initial_windows"][0]["block_ids"][0],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .find(|id| is_block_id(id))
    .map(str::to_owned)
}

pub fn created_session(answer: &str) -> Option<String> {
    let found: Value = serde_json::from_str(answer).ok()?;
    Some(text(&found, "session_id"))
        .filter(|id| is_session_id(id))
        .map(str::to_owned)
}

pub fn show(osascript: impl Fn(&[String]) -> Option<String>, session: &str) -> Result<(), String> {
    if !is_session_id(session) {
        return Err("That is not a Rex session.".to_owned());
    }
    let answer = osascript(&show_arguments(session)).ok_or_else(|| NO_ANSWER.to_owned())?;
    match answer.strip_suffix('\n').unwrap_or(&answer).split_once('\t') {
        None if answer.trim_end() == "shown" => Ok(()),
        Some(("error", code)) if code == GONE_CODE => {
            Err("That session is no longer open in Rex.".to_owned())
        }
        Some(("error", code)) if code == NOT_ALLOWED_CODE => Err(NOT_ALLOWED.to_owned()),
        _ => Err(NO_ANSWER.to_owned()),
    }
}

pub fn go(
    rex: impl Fn(&[String]) -> Option<String>,
    osascript: impl Fn(&[String]) -> Option<String>,
    session: &str,
    block: &str,
) -> Result<(), String> {
    if !is_session_id(session) || !is_block_id(block) {
        return Err("That is not a Rex tab.".to_owned());
    }
    rex(&focus_arguments(session, block))
        .ok_or_else(|| "That tab is no longer open in Rex.".to_owned())?;
    show(osascript, session)
}

pub fn open_tab(
    rex: impl Fn(&[String]) -> Option<String>,
    osascript: impl Fn(&[String]) -> Option<String>,
    session: &str,
    folder: &str,
) -> Result<String, String> {
    if !is_session_id(session) {
        return Err("That is not a Rex session.".to_owned());
    }
    if !is_folder(folder) {
        return Err("Rex did not say which folder that tab is in.".to_owned());
    }
    let block = rex(&new_tab_arguments(session, folder))
        .and_then(|answer| created_block(&answer))
        .ok_or_else(|| "Rex could not open a new tab.".to_owned())?;
    show(osascript, session)?;
    Ok(block)
}

pub fn open_session(
    rex: impl Fn(&[String]) -> Option<String>,
    osascript: impl Fn(&[String]) -> Option<String>,
    folder: &str,
) -> Result<String, String> {
    if !is_folder(folder) {
        return Err("Rex needs a full path to open a session in.".to_owned());
    }
    let session = rex(&new_session_arguments(folder))
        .and_then(|answer| created_session(&answer))
        .ok_or_else(|| "Rex could not open a new session.".to_owned())?;
    show(osascript, &session)?;
    Ok(session)
}

#[cfg(test)]
mod tests;
