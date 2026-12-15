use std::cell::RefCell;
use std::path::Path;

use super::*;

const HOME: &str = "/Users/robin";
const HARBOR: &str = "session:0a1b2c3d-0000-4000-8000-00000000aa01";
const DUNES: &str = "session:0a1b2c3d-0000-4000-8000-00000000bb01";
const GONE: &str = "session:0a1b2c3d-0000-4000-8000-00000000cc01";
const TIDES_TAB: &str = "window:0a1b2c3d-0000-4000-8000-0000feed0001";
const NOTES_TAB: &str = "window:0a1b2c3d-0000-4000-8000-0000feed0002";
const EMPTY_TAB: &str = "window:0a1b2c3d-0000-4000-8000-0000feed0003";
const DUNES_TAB: &str = "window:0a1b2c3d-0000-4000-8000-0000feed0004";
const TIDES: &str = "block:0a1b2c3d-0000-4000-8000-0000beef0001";
const TIDES_SPLIT: &str = "block:0a1b2c3d-0000-4000-8000-0000beef0002";
const NOTES: &str = "block:0a1b2c3d-0000-4000-8000-0000beef0003";
const VIEWER: &str = "block:0a1b2c3d-0000-4000-8000-0000beef0004";
const DUNES_SHELL: &str = "block:0a1b2c3d-0000-4000-8000-0000beef0005";

fn listing() -> String {
    serde_json::json!({ "sessions": [
        { "session_id": HARBOR, "label": "harbor" },
        { "session_id": "session:not-a-uuid", "label": "skipped" },
        { "session_id": GONE, "label": "closed meanwhile" },
        { "session_id": DUNES, "label": "dunes" }
    ]})
    .to_string()
}

fn terminal(id: &str) -> Value {
    serde_json::json!({
        "block_id": id, "label": "shell", "creator_name": "com.superlogical.terminal",
        "flavor": "com.superlogical.terminal.shell", "host_id": "local"
    })
}

fn harbor() -> String {
    serde_json::json!({
        "session_id": HARBOR, "label": "harbor", "active_window_id": NOTES_TAB,
        "windows": [
            { "window_id": TIDES_TAB, "label": "Window feed0001", "focused_block_id": TIDES_SPLIT,
              "layers": [{ "kind": "tiled", "blocks": [terminal(TIDES), terminal(TIDES_SPLIT)] }] },
            { "window_id": NOTES_TAB, "label": "Field notes", "focused_block_id": VIEWER,
              "layers": [
                { "kind": "tiled", "blocks": [{ "block_id": VIEWER, "creator_name": "com.example.viewer" }] },
                { "kind": "floating", "blocks": [terminal(NOTES)] }
              ] },
            { "window_id": EMPTY_TAB, "label": "Window feed0003", "layers": [] }
        ],
        "clients": [{ "client_id": "client:x", "info": { "kind": "app" } }]
    })
    .to_string()
}

fn dunes() -> String {
    serde_json::json!({
        "session_id": DUNES, "label": "dunes",
        "windows": [{ "window_id": DUNES_TAB, "label": "Window feed0004",
            "layers": [{ "kind": "tiled", "blocks": [terminal(DUNES_SHELL)] }] }]
    })
    .to_string()
}

fn process(argv0: &str, name: &str, script: Option<&str>, cwd: &str) -> String {
    let mut front = serde_json::json!({ "pid": 7, "name": name, "argv0": argv0, "cwd": cwd });
    if let Some(script) = script {
        front["script"] = script.into();
    }
    serde_json::json!({ "last_exit": null, "foreground": front, "home": HOME }).to_string()
}

fn fake_rex(arguments: &[String]) -> Option<String> {
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    assert_eq!(words.last(), Some(&"--autostart=false"), "{words:?}");
    match words[..] {
        ["ls", "--json", _] => Some(listing()),
        ["session", "inspect", HARBOR, "--json", _] => Some(harbor()),
        ["session", "inspect", DUNES, "--json", _] => Some(dunes()),
        ["session", "inspect", _, "--json", _] => None,
        ["block", "call", "-b", TIDES_SPLIT, "process", _] => Some(process(
            "node",
            "node",
            Some("/Users/robin/.local/lib/claude-code/cli.js"),
            "/Users/robin/Code/harbor",
        )),
        ["block", "call", "-b", TIDES_SPLIT, "title", _] => Some(
            serde_json::json!({ "title": "\u{f0358} TIDE: Explain the tide tables" }).to_string(),
        ),
        ["block", "call", "-b", NOTES, "process", _] => {
            Some(process("htop", "htop", None, "/Users/robin/Notes"))
        }
        ["block", "call", "-b", NOTES, "title", _] => panic!("asked the title of a named tab"),
        ["block", "call", "-b", DUNES_SHELL, "process", _] => {
            Some(process("-zsh", "zsh", None, "/private/tmp"))
        }
        _ => panic!("ran {words:?}"),
    }
}

#[test]
fn reads_each_tab_by_its_focused_terminal_with_its_program_and_folder() {
    let found = read(fake_rex, Path::new(HOME)).expect("read");
    assert_eq!(found.state, State::Open);
    let names: Vec<&str> = found.groups.iter().map(|group| group.name.as_str()).collect();
    assert_eq!(names, ["harbor", "dunes"]);
    let harbor = &found.groups[0];
    assert_eq!(harbor.id, HARBOR);
    assert!(!harbor.on_screen);
    let ids: Vec<&str> = harbor.tabs.iter().map(|tab| tab.id.as_str()).collect();
    assert_eq!(ids, [TIDES_SPLIT, NOTES]);

    let tides = &harbor.tabs[0];
    assert_eq!(tides.window, HARBOR);
    assert_eq!(tides.number, 1);
    assert_eq!(tides.agent, Agent::Claude);
    assert_eq!(tides.title, "TIDE: Explain the tide tables");
    assert_eq!(tides.folder, "/Users/robin/Code/harbor");
    assert_eq!(tides.shown, "~/Code/harbor");

    let notes = &harbor.tabs[1];
    assert_eq!(notes.number, 2);
    assert_eq!(notes.title, "Field notes");
    assert_eq!(notes.agent, Agent::Other);
    assert_eq!(notes.program, "htop");

    let shell = &found.groups[1].tabs[0];
    assert_eq!(shell.agent, Agent::Shell);
    assert_eq!(shell.title, "");
    assert_eq!(shell.shown, "/private/tmp");
}

#[test]
fn says_rex_is_closed_when_its_server_does_not_answer() {
    assert_eq!(
        read(|_: &[String]| None, Path::new(HOME)),
        Ok(SessionsView::empty(State::Closed))
    );
    assert_eq!(
        read(|_: &[String]| Some("not json".to_owned()), Path::new(HOME)),
        Err(NO_ANSWER.to_owned())
    );
}

#[test]
fn keeps_a_tab_whose_program_rex_could_not_name() {
    let rex = |arguments: &[String]| match arguments[0].as_str() {
        "block" => None,
        _ => fake_rex(arguments),
    };
    let found = read(rex, Path::new(HOME)).expect("read");
    let tab = &found.groups[0].tabs[0];
    assert_eq!(tab.agent, Agent::Shell);
    assert_eq!(tab.folder, "");
}

#[test]
fn names_programs_the_way_rex_labels_them() {
    let named = |argv0, name, script| {
        let (agent, program, _) = program_of(&process(argv0, name, script, "/")).expect("read");
        (agent, program)
    };
    assert_eq!(named("-zsh", "zsh", None), (Agent::Shell, String::new()));
    assert_eq!(named("claude", "2.9.0", None), (Agent::Claude, String::new()));
    assert_eq!(named("", "codex", None), (Agent::Codex, String::new()));
    assert_eq!(
        named("bun", "bun", Some("/opt/oh-my-pi/bin/omp.js")),
        (Agent::Omp, String::new())
    );
    assert_eq!(
        named("python3", "python3", Some("/Users/robin/tide.py")),
        (Agent::Other, "python3".to_owned())
    );
    assert_eq!(named("nvim", "nvim", None), (Agent::Other, "nvim".to_owned()));
    assert_eq!(
        program_of(r#"{"foreground": null}"#),
        Some((Agent::Shell, String::new(), String::new()))
    );
    assert_eq!(program_of("nope"), None);
}

#[test]
fn reads_the_ids_rex_returns_for_new_tabs_and_sessions() {
    let tab = serde_json::json!({ "window_id": TIDES_TAB, "block_ids": [TIDES] }).to_string();
    assert_eq!(created_block(&tab), Some(TIDES.to_owned()));
    let session = serde_json::json!({
        "session_id": DUNES,
        "initial_windows": [{ "window_id": DUNES_TAB, "block_ids": [DUNES_SHELL] }]
    })
    .to_string();
    assert_eq!(created_session(&session), Some(DUNES.to_owned()));
    assert_eq!(created_block(&session), Some(DUNES_SHELL.to_owned()));
    assert_eq!(created_block(r#"{"block_ids": ["-e"]}"#), None);
    assert_eq!(created_session(r#"{"session_id": "session:--help"}"#), None);
}

#[test]
fn builds_each_value_as_its_own_argument_and_never_starts_the_server() {
    let cases = [
        (list_arguments(), owned(&["ls", "--json"])),
        (inspect_arguments(HARBOR), owned(&["session", "inspect", HARBOR, "--json"])),
        (process_arguments(TIDES), owned(&["block", "call", "-b", TIDES, "process"])),
        (title_arguments(TIDES), owned(&["block", "call", "-b", TIDES, "title"])),
        (capture_arguments(TIDES), owned(&["capture", "-b", TIDES, "--trim"])),
        (focus_arguments(HARBOR, TIDES), owned(&["focus", TIDES, "-s", HARBOR])),
        (
            new_tab_arguments(HARBOR, "/Users/robin/My Code"),
            owned(&["window", "new", "-s", HARBOR, "--cwd", "/Users/robin/My Code", "--json"]),
        ),
        (
            new_session_arguments("/Users/robin/My Code"),
            owned(&["new", "--cwd", "/Users/robin/My Code", "--json"]),
        ),
    ];
    for (built, mut wanted) in cases {
        wanted.push("--autostart=false".to_owned());
        assert_eq!(built, wanted);
    }
    assert_eq!(show_arguments(HARBOR), owned(&["-e", SHOW, "--", HARBOR]));
}

#[test]
fn takes_only_full_rex_ids() {
    assert!(is_session_id(HARBOR));
    assert!(is_block_id(TIDES));
    assert!(is_window_id(TIDES_TAB));
    assert!(!is_session_id(TIDES));
    assert!(!is_block_id(HARBOR));
    for hostile in [
        "",
        "-e",
        "--help",
        "session:",
        "session:0a1b2c3d",
        "session:0a1b2c3d-0000-4000-8000-00000000aa0",
        "session:0a1b2c3d-0000-4000-8000-00000000aa011",
        "session:0a1b2c3d_0000-4000-8000-00000000aa01",
        "session:0a1b2c3d-0000-4000-8000-00000000aa0g",
        "session:0a1b2c3d-0000-4000-8000-00000000aa0\n",
        " session:0a1b2c3d-0000-4000-8000-00000000aa01",
        "-session:0a1b2c3d-0000-4000-8000-00000000aa01",
        "session:0a1b2c3d-0000-4000-8000-00000000aa01\"",
    ] {
        assert!(!is_session_id(hostile), "{hostile:?} passed");
    }
}

#[test]
fn takes_only_full_paths_for_folders() {
    assert!(is_folder("/Users/robin/My Code/tide \"tables\""));
    for hostile in ["", "~/Code", "Code", "-c", "/Users/robin\nCode", "/tmp/\u{1b}[2J"] {
        assert!(!is_folder(hostile), "{hostile:?} passed");
    }
}

fn recording<'a>(
    calls: &'a RefCell<Vec<Vec<String>>>,
    answer: Option<&'a str>,
) -> impl Fn(&[String]) -> Option<String> + 'a {
    move |arguments: &[String]| {
        calls.borrow_mut().push(arguments.to_vec());
        answer.map(str::to_owned)
    }
}

#[test]
fn never_runs_anything_for_a_hostile_value() {
    let calls = RefCell::new(Vec::new());
    let hostile = "\" & (do shell script \"touch /tmp/owned\") & \"";
    assert!(show(recording(&calls, Some("shown")), hostile).is_err());
    assert!(go(recording(&calls, Some("")), recording(&calls, Some("shown")), HARBOR, "-e").is_err());
    assert!(go(recording(&calls, Some("")), recording(&calls, Some("shown")), hostile, TIDES).is_err());
    assert!(
        open_tab(recording(&calls, Some("")), recording(&calls, Some("shown")), HARBOR, "Code")
            .is_err()
    );
    assert!(
        open_session(recording(&calls, Some("")), recording(&calls, Some("shown")), "-c").is_err()
    );
    assert!(calls.borrow().is_empty());
    assert!(!SHOW.contains("do shell script"));
}

#[test]
fn goes_to_a_tab_by_focusing_it_then_showing_its_session() {
    let rex = RefCell::new(Vec::new());
    let apple = RefCell::new(Vec::new());
    assert_eq!(
        go(recording(&rex, Some("")), recording(&apple, Some("shown\n")), HARBOR, TIDES),
        Ok(())
    );
    assert_eq!(*rex.borrow(), [focus_arguments(HARBOR, TIDES)]);
    assert_eq!(*apple.borrow(), [show_arguments(HARBOR)]);
    assert_eq!(
        go(recording(&rex, None), recording(&apple, Some("shown")), HARBOR, TIDES),
        Err("That tab is no longer open in Rex.".to_owned())
    );
}

#[test]
fn explains_why_rex_could_not_show_a_session() {
    let calls = RefCell::new(Vec::new());
    let cases = [
        (Some("error\t-1728\n"), "That session is no longer open in Rex."),
        (Some("error\t-1743\n"), NOT_ALLOWED),
        (Some("error\t-1712\n"), NO_ANSWER),
        (Some("shown\nshown\n"), NO_ANSWER),
        (None, NO_ANSWER),
    ];
    for (answer, said) in cases {
        assert_eq!(show(recording(&calls, answer), HARBOR), Err(said.to_owned()));
    }
}

#[test]
fn opens_a_tab_or_a_session_in_a_folder_and_shows_it() {
    let rex = RefCell::new(Vec::new());
    let apple = RefCell::new(Vec::new());
    let tab = serde_json::json!({ "window_id": TIDES_TAB, "block_ids": [TIDES] }).to_string();
    assert_eq!(
        open_tab(
            recording(&rex, Some(&tab)),
            recording(&apple, Some("shown")),
            HARBOR,
            "/Users/robin/Code/harbor"
        ),
        Ok(TIDES.to_owned())
    );
    let session = serde_json::json!({ "session_id": DUNES }).to_string();
    assert_eq!(
        open_session(
            recording(&rex, Some(&session)),
            recording(&apple, Some("shown")),
            "/Users/robin/Code/dunes"
        ),
        Ok(DUNES.to_owned())
    );
    assert_eq!(
        *rex.borrow(),
        [
            new_tab_arguments(HARBOR, "/Users/robin/Code/harbor"),
            new_session_arguments("/Users/robin/Code/dunes")
        ]
    );
    assert_eq!(*apple.borrow(), [show_arguments(HARBOR), show_arguments(DUNES)]);
    assert_eq!(
        open_session(recording(&rex, Some("{}")), recording(&apple, Some("shown")), "/tmp"),
        Err("Rex could not open a new session.".to_owned())
    );
}
