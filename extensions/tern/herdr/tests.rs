use std::cell::RefCell;
use std::path::Path;

use super::*;

const HOME: &str = "/Users/robin";

fn snapshot() -> String {
    serde_json::json!({
        "id": "cli:api:snapshot",
        "result": {
            "type": "session_snapshot",
            "snapshot": {
                "version": "0.9.3",
                "protocol": 22,
                "focused_workspace_id": "w1",
                "focused_tab_id": "w1:t1",
                "focused_pane_id": "w1:p2",
                "workspaces": [
                    { "workspace_id": "w1", "number": 1, "label": "harbor", "focused": true,
                      "pane_count": 3, "tab_count": 2, "active_tab_id": "w1:t1", "agent_status": "working" },
                    { "workspace_id": "w2", "number": 2, "label": "empty", "focused": false,
                      "pane_count": 0, "tab_count": 1, "active_tab_id": "w2:t1", "agent_status": "unknown" },
                    { "workspace_id": "-w3", "number": 3, "label": "flag", "focused": false,
                      "pane_count": 1, "tab_count": 1, "active_tab_id": "-w3:t1", "agent_status": "idle" },
                    { "workspace_id": "w4", "number": 4, "label": "notes", "focused": false,
                      "pane_count": 2, "tab_count": 1, "active_tab_id": "w4:t1", "agent_status": "idle" }
                ],
                "tabs": [
                    { "tab_id": "w1:t1", "workspace_id": "w1", "number": 1, "label": "1",
                      "focused": true, "pane_count": 2, "agent_status": "working" },
                    { "tab_id": "w2:t1", "workspace_id": "w2", "number": 1, "label": "1",
                      "focused": false, "pane_count": 0, "agent_status": "unknown" },
                    { "tab_id": "w1:t3", "workspace_id": "w1", "number": 3, "label": "Lighthouse rollout",
                      "focused": false, "pane_count": 1, "agent_status": "idle" },
                    { "tab_id": "-w3:t1", "workspace_id": "-w3", "number": 1, "label": "1",
                      "focused": false, "pane_count": 1, "agent_status": "idle" },
                    { "tab_id": "w4:t1", "workspace_id": "w4", "number": 1, "label": "1",
                      "focused": false, "pane_count": 2, "agent_status": "idle" }
                ],
                "panes": [
                    { "pane_id": "w1:p1", "terminal_id": "term_a1", "workspace_id": "w1", "tab_id": "w1:t1",
                      "focused": false, "cwd": "/Users/robin/code/harbor", "terminal_title": "zsh",
                      "agent_status": "unknown", "revision": 4 },
                    { "pane_id": "w1:p2", "terminal_id": "term_a2", "workspace_id": "w1", "tab_id": "w1:t1",
                      "focused": true, "cwd": "/Users/robin/code/harbor", "agent": "claude",
                      "terminal_title": "\u{2810} \u{f0358} Explain the tide tables",
                      "terminal_title_stripped": "\u{f0358} Explain the tide tables",
                      "agent_status": "working", "revision": 9 },
                    { "pane_id": "w1:p4", "terminal_id": "term_a4", "workspace_id": "w1", "tab_id": "w1:t3",
                      "focused": false, "cwd": "/Users/robin/code/harbor/.worktrees/lighthouse",
                      "agent": "omp", "title": "Plan the beacon", "agent_status": "idle", "revision": 2 },
                    { "pane_id": "-w3:p1", "terminal_id": "term_c1", "workspace_id": "-w3", "tab_id": "-w3:t1",
                      "focused": false, "cwd": "/tmp", "agent_status": "idle", "revision": 1 },
                    { "pane_id": "w4:p1", "terminal_id": "term_d1", "workspace_id": "w4", "tab_id": "w4:t1",
                      "focused": false, "foreground_cwd": "/private/tmp", "label": "Scratch",
                      "agent_status": "idle", "revision": 1 },
                    { "pane_id": "w4:p2", "terminal_id": "term_d2", "workspace_id": "w4", "tab_id": "w4:t1",
                      "focused": false, "cwd": "/private/tmp", "agent": "gemini",
                      "agent_status": "idle", "revision": 1 }
                ],
                "layouts": [
                    { "workspace_id": "w1", "tab_id": "w1:t1", "zoomed": false, "focused_pane_id": "w1:p2",
                      "area": { "x": 0, "y": 0, "width": 120, "height": 40 }, "panes": [], "splits": [] },
                    { "workspace_id": "w4", "tab_id": "w4:t1", "zoomed": false, "focused_pane_id": "w4:p1",
                      "area": { "x": 0, "y": 0, "width": 120, "height": 40 }, "panes": [], "splits": [] }
                ],
                "agents": []
            }
        }
    })
    .to_string()
}

fn sessions_listing() -> String {
    serde_json::json!({
        "sessions": [
            { "default": true, "name": "default", "running": true,
              "session_dir": "/Users/robin/.config/herdr", "socket_path": "/Users/robin/.config/herdr/herdr.sock" },
            { "default": false, "name": "tidewater", "running": false,
              "session_dir": "/Users/robin/.config/herdr/sessions/tidewater",
              "socket_path": "/Users/robin/.config/herdr/sessions/tidewater/herdr.sock" },
            { "default": false, "name": "-lantern", "running": true,
              "session_dir": "/Users/robin/.config/herdr/sessions/-lantern",
              "socket_path": "/Users/robin/.config/herdr/sessions/-lantern/herdr.sock" },
            { "default": false, "name": "reef.2", "running": true,
              "session_dir": "/Users/robin/.config/herdr/sessions/reef.2",
              "socket_path": "/Users/robin/.config/herdr/sessions/reef.2/herdr.sock" }
        ]
    })
    .to_string()
}

fn real(folder: &str) -> String {
    folder.replace("/code/", "/Code/")
}

fn read_default() -> Vec<Group> {
    groups(&snapshot(), "default", Path::new(HOME), real).expect("read")
}

#[test]
fn reads_each_tab_by_its_focused_pane_and_skips_workspaces_with_none() {
    let found = read_default();
    let names: Vec<&str> = found.iter().map(|group| group.name.as_str()).collect();
    assert_eq!(names, ["harbor", "notes"]);
    let harbor = &found[0];
    assert_eq!(harbor.id, "w1");
    assert!(harbor.on_screen);
    assert!(!found[1].on_screen);
    let ids: Vec<&str> = harbor.tabs.iter().map(|tab| tab.id.as_str()).collect();
    assert_eq!(ids, ["w1:p2", "w1:p4"]);
    assert_eq!(harbor.tabs[0].number, 1);
    assert_eq!(harbor.tabs[1].number, 2);
    assert_eq!(harbor.tabs[1].window, "default");
    assert_eq!(found[1].tabs[0].id, "w4:p1");
}

#[test]
fn names_a_tab_by_its_own_label_or_else_its_pane() {
    let found = read_default();
    assert_eq!(found[0].tabs[0].title, "Explain the tide tables");
    assert_eq!(found[0].tabs[1].title, "Lighthouse rollout");
    assert_eq!(found[1].tabs[0].title, "Scratch");
}

#[test]
fn shows_folders_from_home_with_their_real_names() {
    let found = read_default();
    let tab = &found[0].tabs[1];
    assert_eq!(tab.folder, "/Users/robin/Code/harbor/.worktrees/lighthouse");
    assert_eq!(tab.shown, "~/Code/harbor/.worktrees/lighthouse");
    assert_eq!(found[1].tabs[0].folder, "/private/tmp");
    assert_eq!(found[1].tabs[0].shown, "/private/tmp");
}

#[test]
fn takes_the_agent_herdr_names() {
    let found = read_default();
    assert_eq!(found[0].tabs[0].agent, Agent::Claude);
    assert_eq!(found[0].tabs[1].agent, Agent::Omp);
    assert_eq!(found[1].tabs[0].agent, Agent::Shell);
    assert_eq!(agent_named(Some("codex")), (Agent::Codex, String::new()));
    assert_eq!(agent_named(Some("opencode")), (Agent::Opencode, String::new()));
    assert_eq!(agent_named(Some("gemini")), (Agent::Other, "gemini".to_owned()));
    assert_eq!(agent_named(None), (Agent::Shell, String::new()));
}

#[test]
fn says_why_when_the_snapshot_is_not_one() {
    let error = groups("not json", "default", Path::new(HOME), real).expect_err("refused");
    assert!(error.contains("Herdr"));
    let wrong = serde_json::json!({ "id": "x", "error": { "code": "server_not_running" } });
    assert!(groups(&wrong.to_string(), "default", Path::new(HOME), real).is_err());
}

#[test]
fn lists_only_running_sessions_with_safe_names() {
    assert_eq!(running_sessions(&sessions_listing()), ["default", "reef.2"]);
    assert!(running_sessions("not json").is_empty());
}

fn process(leader: u64, processes: serde_json::Value) -> String {
    serde_json::json!({
        "id": "cli:pane:process_info",
        "result": {
            "type": "pane_process_info",
            "process_info": {
                "pane_id": "w4:p1",
                "shell_pid": 700,
                "tty": "/dev/ttys009",
                "foreground_process_group_id": leader,
                "foreground_processes": processes
            }
        }
    })
    .to_string()
}

#[test]
fn names_the_program_in_front_of_a_pane() {
    let editor = process(
        812,
        serde_json::json!([
            { "pid": 813, "name": "helper", "argv": ["helper"] },
            { "pid": 812, "name": "nvim", "argv": ["/opt/homebrew/bin/nvim", "notes.md"] }
        ]),
    );
    assert_eq!(program_of(&editor), (Agent::Other, "nvim".to_owned()));
    let shell = process(700, serde_json::json!([{ "pid": 700, "name": "zsh", "argv": ["-zsh"] }]));
    assert_eq!(program_of(&shell), (Agent::Shell, String::new()));
    let wrapped = process(
        900,
        serde_json::json!([
            { "pid": 900, "name": "node", "argv": ["node", "/usr/local/lib/node_modules/@openai/codex/bin/codex.js"] }
        ]),
    );
    assert_eq!(program_of(&wrapped), (Agent::Codex, String::new()));
    assert_eq!(program_of("nope"), (Agent::Shell, String::new()));
}

#[test]
fn finds_where_a_pane_lives() {
    assert_eq!(
        place(&snapshot(), "w1:p4"),
        Some(Place {
            workspace: "w1".to_owned(),
            tab: "w1:t3".to_owned(),
            folder: "/Users/robin/code/harbor/.worktrees/lighthouse".to_owned(),
        })
    );
    assert_eq!(place(&snapshot(), "w9:p9"), None);
}

#[test]
fn keeps_only_safe_ids_and_session_names() {
    assert!(is_id("w1"));
    assert!(is_id("w1:t3"));
    assert!(is_id("w12:p40"));
    assert!(!is_id(""));
    assert!(!is_id("-w1"));
    assert!(!is_id("--focus"));
    assert!(!is_id("w1 p1"));
    assert!(!is_id("w1/p1"));
    assert!(!is_id(&"w".repeat(65)));
    assert!(is_session("default"));
    assert!(is_session("reef.2"));
    assert!(!is_session("-lantern"));
    assert!(!is_session(".."));
    assert!(!is_session("reef/2"));
    assert!(!is_session(""));
}

#[test]
fn keeps_the_last_screen_as_tern_does() {
    let read = "Explain the tide tables\n\nHigh water at noon.\n\n\n";
    assert_eq!(
        screen(|_| Some(read.to_owned()), "default", "w1:p1"),
        ["Explain the tide tables", "", "High water at noon."]
    );
}

#[test]
fn asks_herdr_for_exactly_the_session_pane_tab_and_folder() {
    assert_eq!(sessions_arguments(), owned(&["session", "list", "--json"]));
    assert_eq!(
        snapshot_arguments("reef.2"),
        owned(&["--session", "reef.2", "api", "snapshot"])
    );
    assert_eq!(
        screen_arguments("default", "w1:p2"),
        owned(&["--session", "default", "pane", "read", "w1:p2", "--source", "visible"])
    );
    assert_eq!(
        process_arguments("default", "w4:p1"),
        owned(&["--session", "default", "pane", "process-info", "--pane", "w4:p1"])
    );
    assert_eq!(
        focus_arguments("default", "w1:t3"),
        owned(&["--session", "default", "tab", "focus", "w1:t3"])
    );
    let place = Place {
        workspace: "w1".to_owned(),
        tab: "w1:t3".to_owned(),
        folder: "/Users/robin/Code/harbor".to_owned(),
    };
    assert_eq!(
        new_tab_arguments("default", &place),
        owned(&[
            "--session",
            "default",
            "tab",
            "create",
            "--workspace",
            "w1",
            "--cwd",
            "/Users/robin/Code/harbor",
            "--focus"
        ])
    );
}

struct Fake {
    asked: RefCell<Vec<Vec<String>>>,
}

impl Fake {
    fn new() -> Self {
        Self {
            asked: RefCell::new(Vec::new()),
        }
    }

    fn answer(&self, arguments: &[String]) -> Option<String> {
        self.asked.borrow_mut().push(arguments.to_vec());
        let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
        match words[..] {
            ["session", "list", "--json"] => Some(sessions_listing()),
            ["--session", "default", "api", "snapshot"] => Some(snapshot()),
            ["--session", "reef.2", "api", "snapshot"] => None,
            ["--session", "default", "pane", "read", "w1:p2", ..] => {
                Some("High water at noon.\n\n".to_owned())
            }
            ["--session", "default", "pane", "process-info", ..] => Some(process(
                812,
                serde_json::json!([{ "pid": 812, "name": "nvim", "argv": ["nvim"] }]),
            )),
            ["--session", "default", "tab", "focus", "w1:t3"] => Some("{}".to_owned()),
            ["--session", "default", "tab", "create", ..] => Some("{}".to_owned()),
            _ => None,
        }
    }

    fn asked(&self) -> Vec<Vec<String>> {
        self.asked.borrow().clone()
    }
}

#[test]
fn reads_every_running_session_and_skips_one_that_does_not_answer() {
    let fake = Fake::new();
    let found = read(|words| fake.answer(words), Path::new(HOME), real).expect("read");
    assert_eq!(found.len(), 2);
    assert_eq!(
        fake.asked(),
        [
            sessions_arguments(),
            snapshot_arguments("default"),
            snapshot_arguments("reef.2")
        ]
    );
    assert_eq!(read(|_| None, Path::new(HOME), real), None);
}

#[test]
fn asks_for_the_program_only_where_herdr_named_no_agent() {
    let fake = Fake::new();
    let mut found = read_default();
    for tab in found.iter_mut().flat_map(|group| group.tabs.iter_mut()) {
        name_program(|words| fake.answer(words), tab);
    }
    assert_eq!(found[1].tabs[0].agent, Agent::Other);
    assert_eq!(found[1].tabs[0].program, "nvim");
    assert_eq!(found[0].tabs[0].agent, Agent::Claude);
    assert_eq!(fake.asked(), [process_arguments("default", "w4:p1")]);
}

#[test]
fn reads_the_screen_and_refuses_ids_that_could_be_flags() {
    let fake = Fake::new();
    assert_eq!(
        screen(|words| fake.answer(words), "default", "w1:p2"),
        ["High water at noon."]
    );
    assert!(screen(|words| fake.answer(words), "default", "--raw").is_empty());
    assert!(screen(|words| fake.answer(words), "-x", "w1:p2").is_empty());
    assert_eq!(fake.asked().len(), 1);
}

#[test]
fn goes_to_the_tab_that_holds_the_pane() {
    let fake = Fake::new();
    assert_eq!(focus(|words| fake.answer(words), "default", "w1:p4"), Ok(()));
    assert_eq!(
        fake.asked(),
        [
            snapshot_arguments("default"),
            focus_arguments("default", "w1:t3")
        ]
    );
    assert!(focus(|words| fake.answer(words), "default", "w9:p9").is_err());
    assert!(focus(|words| fake.answer(words), "default", "-w1").is_err());
}

#[test]
fn opens_a_new_tab_in_the_pane_folder_and_workspace() {
    let fake = Fake::new();
    assert_eq!(open_tab(|words| fake.answer(words), "default", "w1:p4"), Ok(()));
    let place = place(&snapshot(), "w1:p4").expect("found");
    assert_eq!(
        fake.asked(),
        [
            snapshot_arguments("default"),
            new_tab_arguments("default", &place)
        ]
    );
}

#[test]
fn finds_the_app_a_herdr_window_of_yours_runs_in() {
    let herdr = Path::new("/opt/homebrew/bin/herdr");
    let installed = |bundle: &str| bundle.starts_with("/Applications/");
    let processes = "  101     1   501 /opt/homebrew/bin/herdr server\n  200     1   501 /Applications/Ghostling.app/Contents/MacOS/ghostling\n  201   200     0 /usr/bin/login -flp robin\n  202   201   501 -zsh\n  203   202   501 /opt/homebrew/bin/herdr --session harbor\n";
    assert_eq!(
        host_app(processes, herdr, "harbor", 501, installed),
        Some("/Applications/Ghostling.app".to_owned())
    );
    assert_eq!(host_app(processes, herdr, "harbor", 502, installed), None);
    assert_eq!(
        host_app("  101     1   501 /opt/homebrew/bin/herdr server\n", herdr, "default", 501, installed),
        None
    );
    let typed = "  300     1   501 /Applications/Tern.app/Contents/MacOS/tern\n  301   300   501 -zsh\n  302   301   501 herdr\n";
    assert_eq!(
        host_app(typed, herdr, "default", 501, installed),
        Some("/Applications/Tern.app".to_owned())
    );
    let posing = "  400     1   501 /tmp/x --pretend /Applications/Evil.app/Contents/MacOS/evil\n  401   400   501 herdr\n";
    assert_eq!(host_app(posing, herdr, "default", 501, installed), None);
    let elsewhere = "  500     1   501 /tmp/Evil.app/Contents/MacOS/evil\n  501   500   501 herdr\n";
    assert_eq!(host_app(elsewhere, herdr, "default", 501, installed), None);
    let busy = "  600     1   501 /Applications/Tern.app/Contents/MacOS/tern\n  601   600   501 -zsh\n  602   601   501 herdr pane list\n  700     1   501 /Applications/Night Owl.app/Contents/MacOS/Night Owl\n  701   700   501 -zsh\n  702   701   501 /opt/homebrew/bin/herdr\n";
    assert_eq!(
        host_app(busy, herdr, "default", 501, installed),
        Some("/Applications/Night Owl.app".to_owned())
    );
    assert_eq!(host_app(busy, herdr, "harbor", 501, installed), None);
    let helper = "  950     1   501 /Applications/Ghostling.app/Contents/Frameworks/Ghostling Helper.app/Contents/MacOS/Ghostling Helper --type=pty\n  951   950   501 -zsh\n  952   951   501 herdr\n";
    assert_eq!(
        host_app(helper, herdr, "default", 501, installed),
        Some("/Applications/Ghostling.app".to_owned())
    );
    let nested = "  900     1   501 /Applications/Ghostling.app/Contents/MacOS/ghostling\n  901   900   501 /tmp/Helper.app/Contents/MacOS/helper\n  902   901   501 herdr\n";
    assert_eq!(
        host_app(nested, herdr, "default", 501, installed),
        Some("/Applications/Ghostling.app".to_owned())
    );
}

#[test]
fn reads_which_session_a_herdr_window_shows() {
    let herdr = Path::new("/opt/homebrew/bin/herdr");
    assert_eq!(attached_session("/opt/homebrew/bin/herdr", herdr), Some("default"));
    assert_eq!(attached_session("herdr --session harbor", herdr), Some("harbor"));
    assert_eq!(attached_session("herdr pane list", herdr), None);
    assert_eq!(attached_session("/opt/homebrew/bin/herdr server", herdr), None);
    assert_eq!(attached_session("/tmp/herdr", herdr), None);
    let processes = "  10     1   501 -zsh\n  11    10   501 herdr --session harbor\n";
    assert_eq!(arguments_of(processes, 11), Some("herdr --session harbor"));
    assert_eq!(arguments_of(processes, 12), None);
}

#[test]
fn attaches_to_the_session_it_was_asked_for() {
    let herdr = Path::new("/opt/homebrew/bin/herdr");
    assert_eq!(attach_command(herdr, "default"), vec!["/opt/homebrew/bin/herdr"]);
    assert_eq!(
        attach_command(herdr, "harbor"),
        vec!["/opt/homebrew/bin/herdr", "--session", "harbor"]
    );
}
