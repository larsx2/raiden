use std::path::{Path, PathBuf};

use serde_json::Value;

use super::sessions::{self, Agent, Group, Tab};

const MAX_ID: usize = 64;

pub fn locations(home: &Path) -> [PathBuf; 3] {
    [
        PathBuf::from("/opt/homebrew/bin/herdr"),
        PathBuf::from("/usr/local/bin/herdr"),
        home.join(".local/bin/herdr"),
    ]
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub workspace: String,
    pub tab: String,
    pub folder: String,
}

pub fn running_sessions(listing: &str) -> Vec<String> {
    let Ok(found) = serde_json::from_str::<Value>(listing) else {
        return Vec::new();
    };
    let mut names: Vec<String> = Vec::new();
    for session in found["sessions"].as_array().into_iter().flatten() {
        if session["running"] != true {
            continue;
        }
        if let Some(name) = session["name"].as_str().filter(|name| is_session(name))
            && !names.iter().any(|known| known == name)
        {
            names.push(name.to_owned());
        }
    }
    names
}

fn snapshot_of(answer: &str) -> Result<Value, String> {
    let found: Value = serde_json::from_str(answer)
        .map_err(|error| format!("Raiden could not read Herdr's workspaces ({error})"))?;
    let snapshot = &found["result"]["snapshot"];
    if snapshot.is_object() {
        Ok(snapshot.clone())
    } else {
        Err("Raiden could not read Herdr's workspaces.".to_owned())
    }
}

fn list<'a>(snapshot: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    snapshot[key].as_array().into_iter().flatten()
}

fn shown_pane<'a>(snapshot: &'a Value, tab_id: &str) -> Option<&'a Value> {
    let panes: Vec<&Value> = list(snapshot, "panes")
        .filter(|pane| pane["tab_id"] == tab_id)
        .collect();
    let chosen = list(snapshot, "layouts")
        .find(|layout| layout["tab_id"] == tab_id)
        .and_then(|layout| layout["focused_pane_id"].as_str())
        .and_then(|id| panes.iter().find(|pane| pane["pane_id"] == id));
    chosen
        .or_else(|| panes.iter().find(|pane| pane["focused"] == true))
        .or_else(|| panes.first())
        .copied()
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key].as_str().filter(|text| !text.trim().is_empty())
}

fn folder_of(pane: &Value) -> &str {
    text(pane, "cwd")
        .or_else(|| text(pane, "foreground_cwd"))
        .unwrap_or_default()
}

fn title_of(tab: &Value, pane: &Value) -> String {
    let named = text(tab, "label").filter(|label| !label.bytes().all(|byte| byte.is_ascii_digit()));
    sessions::clean_title(
        named
            .or_else(|| text(pane, "label"))
            .or_else(|| text(pane, "title"))
            .or_else(|| text(pane, "terminal_title_stripped"))
            .or_else(|| text(pane, "terminal_title"))
            .unwrap_or_default(),
    )
}

pub fn agent_named(label: Option<&str>) -> (Agent, String) {
    let label = label.map(str::trim).unwrap_or_default();
    if label.is_empty() {
        return (Agent::Shell, String::new());
    }
    match sessions::agent_named(label) {
        Some(agent) => (agent, String::new()),
        None => (Agent::Other, label.to_owned()),
    }
}

pub fn program_of(info: &str) -> (Agent, String) {
    let Ok(found) = serde_json::from_str::<Value>(info) else {
        return (Agent::Shell, String::new());
    };
    let info = &found["result"]["process_info"];
    let processes: Vec<&Value> = info["foreground_processes"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    let leader = processes
        .iter()
        .find(|process| {
            process["pid"].is_u64() && process["pid"] == info["foreground_process_group_id"]
        })
        .or_else(|| processes.first());
    let Some(leader) = leader else {
        return (Agent::Shell, String::new());
    };
    let front = serde_json::json!({
        "foreground": { "argv": leader["argv"], "name": leader["name"] }
    });
    sessions::agent_of(&front.to_string())
}

pub fn groups(
    answer: &str,
    session: &str,
    home: &Path,
    real: impl Fn(&str) -> String,
) -> Result<Vec<Group>, String> {
    let snapshot = snapshot_of(answer)?;
    let mut groups = Vec::new();
    for workspace in list(&snapshot, "workspaces") {
        let Some(workspace_id) = workspace["workspace_id"].as_str().filter(|id| is_id(id)) else {
            continue;
        };
        let mut tabs = Vec::new();
        let in_workspace = list(&snapshot, "tabs").filter(|tab| tab["workspace_id"] == workspace_id);
        for (position, tab) in (1..).zip(in_workspace) {
            let Some(tab_id) = tab["tab_id"].as_str() else {
                continue;
            };
            let Some(pane) = shown_pane(&snapshot, tab_id) else {
                continue;
            };
            let Some(pane_id) = pane["pane_id"].as_str().filter(|id| is_id(id)) else {
                continue;
            };
            let folder = real(folder_of(pane));
            let (agent, program) = agent_named(pane["agent"].as_str());
            tabs.push(Tab {
                id: pane_id.to_owned(),
                window: session.to_owned(),
                title: title_of(tab, pane),
                shown: sessions::shown_folder(&folder, home),
                folder,
                number: position,
                agent,
                program,
            });
        }
        if tabs.is_empty() {
            continue;
        }
        groups.push(Group {
            id: workspace_id.to_owned(),
            name: workspace["label"].as_str().unwrap_or_default().to_owned(),
            on_screen: workspace["focused"] == true,
            tabs,
        });
    }
    Ok(groups)
}

pub fn place(answer: &str, pane_id: &str) -> Option<Place> {
    let snapshot = snapshot_of(answer).ok()?;
    let pane = list(&snapshot, "panes").find(|pane| pane["pane_id"] == pane_id)?;
    let workspace = pane["workspace_id"].as_str().filter(|id| is_id(id))?;
    let tab = pane["tab_id"].as_str().filter(|id| is_id(id))?;
    Some(Place {
        workspace: workspace.to_owned(),
        tab: tab.to_owned(),
        folder: folder_of(pane).to_owned(),
    })
}

pub fn is_id(text: &str) -> bool {
    is_name(text, b':')
}

pub fn is_session(text: &str) -> bool {
    is_name(text, b'.')
}

fn is_name(text: &str, also: u8) -> bool {
    text.len() <= MAX_ID
        && text.bytes().next().is_some_and(|byte| byte.is_ascii_alphanumeric())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-') || byte == also)
}

fn owned(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

pub fn sessions_arguments() -> Vec<String> {
    owned(&["session", "list", "--json"])
}

pub fn snapshot_arguments(session: &str) -> Vec<String> {
    owned(&["--session", session, "api", "snapshot"])
}

pub fn screen_arguments(session: &str, pane: &str) -> Vec<String> {
    owned(&[
        "--session",
        session,
        "pane",
        "read",
        pane,
        "--source",
        "visible",
    ])
}

pub fn process_arguments(session: &str, pane: &str) -> Vec<String> {
    owned(&["--session", session, "pane", "process-info", "--pane", pane])
}

pub fn focus_arguments(session: &str, tab: &str) -> Vec<String> {
    owned(&["--session", session, "tab", "focus", tab])
}

pub fn new_tab_arguments(session: &str, place: &Place) -> Vec<String> {
    owned(&[
        "--session",
        session,
        "tab",
        "create",
        "--workspace",
        &place.workspace,
        "--cwd",
        &place.folder,
        "--focus",
    ])
}

fn checked(session: &str, pane: &str) -> Result<(), String> {
    if is_session(session) && is_id(pane) {
        Ok(())
    } else {
        Err("That is not a Herdr tab.".to_owned())
    }
}

pub fn read(
    run: impl Fn(&[String]) -> Option<String>,
    home: &Path,
    real: impl Fn(&str) -> String,
) -> Option<Vec<Group>> {
    let listing = run(&sessions_arguments())?;
    let mut found = Vec::new();
    for session in running_sessions(&listing) {
        if let Some(Ok(more)) = run(&snapshot_arguments(&session))
            .map(|answer| groups(&answer, &session, home, &real))
        {
            found.extend(more);
        }
    }
    Some(found)
}

pub fn name_program(run: impl Fn(&[String]) -> Option<String>, tab: &mut Tab) {
    if tab.agent != Agent::Shell || checked(&tab.window, &tab.id).is_err() {
        return;
    }
    if let Some(info) = run(&process_arguments(&tab.window, &tab.id)) {
        (tab.agent, tab.program) = program_of(&info);
    }
}

pub fn screen(run: impl Fn(&[String]) -> Option<String>, session: &str, pane: &str) -> Vec<String> {
    if checked(session, pane).is_err() {
        return Vec::new();
    }
    run(&screen_arguments(session, pane))
        .map(|read| sessions::screen_lines(&read))
        .unwrap_or_default()
}

fn located(
    run: &impl Fn(&[String]) -> Option<String>,
    session: &str,
    pane: &str,
) -> Result<Place, String> {
    checked(session, pane)?;
    let answer = run(&snapshot_arguments(session))
        .ok_or_else(|| "Herdr did not answer. Raiden will try again.".to_owned())?;
    place(&answer, pane).ok_or_else(|| "That tab is no longer open in Herdr.".to_owned())
}

pub fn focus(
    run: impl Fn(&[String]) -> Option<String>,
    session: &str,
    pane: &str,
) -> Result<(), String> {
    let place = located(&run, session, pane)?;
    run(&focus_arguments(session, &place.tab))
        .map(drop)
        .ok_or_else(|| "Herdr could not show that tab. It may have closed.".to_owned())
}

pub fn open_tab(
    run: impl Fn(&[String]) -> Option<String>,
    session: &str,
    pane: &str,
) -> Result<(), String> {
    let place = located(&run, session, pane)?;
    if !place.folder.starts_with('/') {
        return Err("Herdr did not say which folder that tab is in.".to_owned());
    }
    run(&new_tab_arguments(session, &place))
        .map(drop)
        .ok_or_else(|| "Herdr could not open a new tab.".to_owned())
}

pub fn host_app(
    processes: &str,
    server: &Path,
    session: &str,
    uid: u32,
    installed: impl Fn(&str) -> bool,
) -> Option<String> {
    let table: Vec<(u32, u32, u32, &str)> = processes.lines().filter_map(process_row).collect();
    table
        .iter()
        .filter(|(_, _, owner, args)| {
            *owner == uid && attached_session(args, server) == Some(session)
        })
        .find_map(|client| {
            let mut parent = client.1;
            for _ in 0..16 {
                let (_, next, _, args) = table.iter().find(|(pid, _, _, _)| *pid == parent)?;
                if let Some(at) = args.find(".app/").filter(|_| args.contains(".app/Contents/MacOS/")) {
                    let bundle = &args[..at + 4];
                    if bundle.starts_with('/') && installed(bundle) {
                        return Some(bundle.to_owned());
                    }
                }
                parent = *next;
            }
            None
        })
}

pub fn attached_session<'a>(args: &'a str, server: &Path) -> Option<&'a str> {
    let words: Vec<&str> = args.split_whitespace().collect();
    let (first, rest) = words.split_first()?;
    if *first != server.to_string_lossy() && *first != "herdr" {
        return None;
    }
    match rest {
        [] => Some("default"),
        ["--session", session] => Some(session),
        _ => None,
    }
}

pub fn arguments_of(processes: &str, wanted: u32) -> Option<&str> {
    processes
        .lines()
        .filter_map(process_row)
        .find(|(pid, _, _, _)| *pid == wanted)
        .map(|(_, _, _, args)| args)
}

fn process_row(line: &str) -> Option<(u32, u32, u32, &str)> {
    let (pid, rest) = next_field(line);
    let (parent, rest) = next_field(rest);
    let (owner, rest) = next_field(rest);
    Some((pid.parse().ok()?, parent.parse().ok()?, owner.parse().ok()?, rest.trim()))
}

fn next_field(text: &str) -> (&str, &str) {
    let text = text.trim_start();
    text.split_at(text.find(char::is_whitespace).unwrap_or(text.len()))
}

pub fn attach_command(program: &Path, session: &str) -> Vec<String> {
    let program = program.to_string_lossy().into_owned();
    if session == "default" {
        vec![program]
    } else {
        vec![program, "--session".to_owned(), session.to_owned()]
    }
}

#[cfg(test)]
mod tests;
