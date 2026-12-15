use super::sessions::{Agent, Group, SessionsView, State, Tab, clean_title};

pub const OSASCRIPT: &str = "/usr/bin/osascript";
pub const UNDER: &str = "Rex";
pub const NO_ANSWER: &str = "Rex did not answer. Raiden will try again.";
pub const NOT_ALLOWED: &str = "Raiden needs your permission to control Rex. Turn it on in System Settings, under Privacy & Security, Automation.";
const NOT_ALLOWED_CODE: &str = "-1743";
const GONE_CODE: &str = "-1728";
const MAX_ID: usize = 128;
const MAX_FOLDER: usize = 4096;

pub const LIST: &str = r#"on run argv
	if application id "com.superlogical.rex" is not running then return "closed"
	try
		tell application id "com.superlogical.rex"
			set found to "open" & linefeed
			try
				set found to found & "current" & tab & my clean(id of current session) & linefeed
			end try
			repeat with listed in (get every session)
				try
					tell listed to set found to found & "session" & tab & my clean(id) & tab & my clean(name) & tab & my clean(host name) & tab & (remote as text) & linefeed
				end try
			end repeat
			return found
		end tell
	on error number code
		return "error" & tab & code
	end try
end run

on clean(value)
	set AppleScript's text item delimiters to {tab, linefeed, return}
	set parts to text items of (value as text)
	set AppleScript's text item delimiters to " "
	set joined to parts as text
	set AppleScript's text item delimiters to ""
	return joined
end clean"#;

pub const SHOW: &str = r#"on run argv
	set wanted to item 1 of argv
	if application id "com.superlogical.rex" is not running then return "closed"
	try
		tell application id "com.superlogical.rex" to show (session id wanted)
		return "shown"
	on error number code
		return "error" & tab & code
	end try
end run"#;

pub const NEW_SESSION: &str = r#"on run argv
	set place to item 1 of argv
	try
		tell application id "com.superlogical.rex"
			set made to new session at place
			activate
			return "made" & tab & (id of made)
		end tell
	on error number code
		return "error" & tab & code
	end try
end run"#;

fn owned(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

pub fn list_arguments() -> Vec<String> {
    owned(&["-e", LIST])
}

pub fn show_arguments(id: &str) -> Vec<String> {
    owned(&["-e", SHOW, "--", id])
}

pub fn new_session_arguments(folder: &str) -> Vec<String> {
    owned(&["-e", NEW_SESSION, "--", folder])
}

pub fn is_session_id(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_ID
        && !text.starts_with('-')
        && text.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'-' | b'_' | b'.' | b'/')
        })
}

pub fn is_folder(text: &str) -> bool {
    text.starts_with('/') && text.len() <= MAX_FOLDER && !text.chars().any(char::is_control)
}

fn failure(code: &str) -> String {
    if code.trim() == NOT_ALLOWED_CODE {
        NOT_ALLOWED.to_owned()
    } else {
        NO_ANSWER.to_owned()
    }
}

fn answer_lines(answer: &str) -> Vec<&str> {
    answer
        .strip_suffix('\n')
        .unwrap_or(answer)
        .split('\n')
        .collect()
}

pub fn view(answer: &str) -> Result<SessionsView, String> {
    let lines = answer_lines(answer);
    match lines.first().map(|first| first.split('\t').collect::<Vec<_>>()) {
        Some(head) if head == ["closed"] => return Ok(SessionsView::empty(State::Closed)),
        Some(head) if head.len() == 2 && head[0] == "error" => return Err(failure(head[1])),
        Some(head) if head == ["open"] => {}
        _ => return Err(NO_ANSWER.to_owned()),
    }
    let mut current = None;
    let mut groups: Vec<Group> = Vec::new();
    for line in &lines[1..] {
        match line.split('\t').collect::<Vec<_>>()[..] {
            ["current", id] if is_session_id(id) => current = Some(id.to_owned()),
            ["session", id, name, host, "true" | "false"] if is_session_id(id) => {
                let host = clean_title(host);
                let at = match groups.iter().position(|group| group.id == host) {
                    Some(at) => at,
                    None => {
                        groups.push(Group {
                            id: host.clone(),
                            name: if host.is_empty() {
                                UNDER.to_owned()
                            } else {
                                host.clone()
                            },
                            on_screen: false,
                            tabs: Vec::new(),
                        });
                        groups.len() - 1
                    }
                };
                let group = &mut groups[at];
                group.tabs.push(Tab {
                    id: id.to_owned(),
                    window: String::new(),
                    title: clean_title(name),
                    folder: String::new(),
                    shown: String::new(),
                    number: group.tabs.len() as u64 + 1,
                    agent: Agent::Other,
                    program: String::new(),
                });
            }
            _ => {}
        }
    }
    if let Some(current) = current {
        for group in &mut groups {
            group.on_screen = group.tabs.iter().any(|tab| tab.id == current);
        }
    }
    Ok(SessionsView {
        state: State::Open,
        groups,
    })
}

pub fn read(run: impl Fn(&[String]) -> Option<String>) -> Result<SessionsView, String> {
    let answer = run(&list_arguments()).ok_or_else(|| NO_ANSWER.to_owned())?;
    view(&answer)
}

pub fn show(run: impl Fn(&[String]) -> Option<String>, id: &str) -> Result<(), String> {
    if !is_session_id(id) {
        return Err("That is not a Rex session.".to_owned());
    }
    let answer = run(&show_arguments(id)).ok_or_else(|| NO_ANSWER.to_owned())?;
    match answer_lines(&answer)[..] {
        ["shown"] => Ok(()),
        ["closed"] => Err("Rex is not open.".to_owned()),
        [line] => match line.split_once('\t') {
            Some(("error", code)) if code.trim() == GONE_CODE => {
                Err("That session is no longer open in Rex.".to_owned())
            }
            Some(("error", code)) => Err(failure(code)),
            _ => Err(NO_ANSWER.to_owned()),
        },
        _ => Err(NO_ANSWER.to_owned()),
    }
}

pub fn new_session(
    run: impl Fn(&[String]) -> Option<String>,
    folder: &str,
) -> Result<String, String> {
    if !is_folder(folder) {
        return Err("Rex needs a full path to open a session in.".to_owned());
    }
    let answer = run(&new_session_arguments(folder))
        .ok_or_else(|| "Rex could not open a new session.".to_owned())?;
    match answer_lines(&answer)[..] {
        [line] => match line.split_once('\t') {
            Some(("made", id)) if is_session_id(id) => Ok(id.to_owned()),
            Some(("error", code)) if code.trim() == NOT_ALLOWED_CODE => {
                Err(NOT_ALLOWED.to_owned())
            }
            _ => Err("Rex could not open a new session.".to_owned()),
        },
        _ => Err("Rex could not open a new session.".to_owned()),
    }
}

#[cfg(test)]
mod tests;
