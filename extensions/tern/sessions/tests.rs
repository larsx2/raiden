use std::path::Path;

use super::*;

const HOME: &str = "/Users/robin";

fn listing() -> String {
    serde_json::json!({
        "sessions": [
            {
                "id": 11, "name": "harbor", "shown": true,
                "tabs": [
                    { "id": 12, "number": 1, "blocks": [
                        { "id": 14, "title": "", "cwd": "/Users/robin/code/harbor", "live": false },
                        { "id": 17, "title": "a split beside it", "cwd": "/Users/robin/code/harbor", "live": true, "focused": false },
                        { "id": 13, "title": "\u{f0358} TIDE: Explain the tide tables", "cwd": "/Users/robin/code/harbor", "live": true, "focused": true }
                    ]},
                    { "id": 15, "number": 2, "name": "Lighthouse rollout, renamed", "blocks": [
                        { "id": 16, "title": "Lighthouse rollout", "cwd": "/Users/robin/code/harbor/.worktrees/lighthouse", "live": true },
                        { "id": 18, "title": "a second pane", "cwd": "/Users/robin/code/harbor", "live": true }
                    ]}
                ]
            },
            {
                "id": 21, "name": "empty", "shown": false,
                "tabs": [ { "id": 22, "number": 1, "blocks": [
                    { "id": 23, "title": "gone", "cwd": "/tmp", "live": false }
                ]}]
            },
            {
                "name": "no id", "shown": false,
                "tabs": [ { "id": 42, "number": 1, "blocks": [
                    { "id": 43, "title": "skipped", "cwd": "/tmp", "live": true }
                ]}]
            },
            {
                "id": 31, "name": "notes", "shown": false,
                "tabs": [ { "id": 32, "number": 1, "blocks": [
                    { "id": 33, "title": "Notes", "cwd": "/private/tmp", "live": true }
                ]}]
            }
        ],
        "detached": []
    })
    .to_string()
}

fn read(listing: &str) -> Vec<Group> {
    groups(listing, "3", Path::new(HOME), |folder| folder.replace("/code/", "/Code/")).expect("read")
}

#[test]
fn reads_each_tab_once_by_its_focused_pane_and_skips_sessions_with_none() {
    let found = read(&listing());
    let names: Vec<&str> = found.iter().map(|group| group.name.as_str()).collect();
    assert_eq!(names, ["harbor", "notes"]);
    let harbor = &found[0];
    assert_eq!(harbor.id, "11");
    assert!(harbor.on_screen);
    assert!(!found[1].on_screen);
    let ids: Vec<&str> = harbor.tabs.iter().map(|tab| tab.id.as_str()).collect();
    assert_eq!(ids, ["13", "16"]);
    assert_eq!(harbor.tabs[1].number, 2);
    assert_eq!(harbor.tabs[1].window, "3");
    assert_eq!(harbor.tabs[1].title, "Lighthouse rollout, renamed");
    assert_eq!(harbor.tabs[0].title, "TIDE: Explain the tide tables");
}

#[test]
fn shows_folders_from_home_with_their_real_names() {
    let found = read(&listing());
    let tab = &found[0].tabs[1];
    assert_eq!(tab.folder, "/Users/robin/Code/harbor/.worktrees/lighthouse");
    assert_eq!(tab.shown, "~/Code/harbor/.worktrees/lighthouse");
    assert_eq!(found[1].tabs[0].shown, "/private/tmp");
}

#[test]
fn leaves_icon_glyphs_out_of_titles() {
    assert_eq!(read(&listing())[0].tabs[0].title, "TIDE: Explain the tide tables");
    assert_eq!(clean_title("\u{e0b0} Build\u{7} logs "), "Build logs");
}

#[test]
fn says_why_when_the_listing_is_not_json() {
    let error = groups("tern: no daemon", "", Path::new(HOME), str::to_owned).unwrap_err();
    assert!(error.starts_with("Raiden could not read Tern's sessions"), "{error}");
}

#[test]
fn finds_each_window_once_and_ignores_command_line_clients() {
    let inspect = serde_json::json!({
        "clients": [
            { "kind": "window", "window": "3" },
            { "kind": "cli", "window": "" },
            { "kind": "window", "window": "7" },
            { "kind": "window", "window": "3" }
        ]
    })
    .to_string();
    assert_eq!(windows(&inspect), ["3", "7"]);
    assert!(windows("not json").is_empty());
    assert!(windows(r#"{"clients":[]}"#).is_empty());
}

fn front(argv: &[&str], name: &str) -> String {
    serde_json::json!({ "foreground": { "argv": argv, "name": name } }).to_string()
}

#[test]
fn names_the_agent_in_front_of_each_tab() {
    assert_eq!(agent_of(&front(&["claude", "--resume"], "2.1.0")), (Agent::Claude, String::new()));
    assert_eq!(agent_of(&front(&["/usr/local/bin/omp"], "omp")), (Agent::Omp, String::new()));
    assert_eq!(agent_of(&front(&["codex"], "codex")), (Agent::Codex, String::new()));
    assert_eq!(agent_of(&front(&["opencode"], "opencode")), (Agent::Opencode, String::new()));
    assert_eq!(agent_of(&front(&["-zsh"], "zsh")), (Agent::Shell, String::new()));
    assert_eq!(agent_of(&front(&["/bin/bash", "-l"], "bash")), (Agent::Shell, String::new()));
    assert_eq!(agent_of(&front(&["nvim", "notes.md"], "nvim")), (Agent::Other, "nvim".to_owned()));
    assert_eq!(agent_of(&front(&[], "htop")), (Agent::Other, "htop".to_owned()));
    assert_eq!(
        agent_of(&front(&["node", "/Users/robin/Library/pnpm/global/5/node_modules/@openai/codex/bin/codex.js"], "node")),
        (Agent::Codex, String::new())
    );
    assert_eq!(
        agent_of(&front(&["node", "/opt/lib/node_modules/@anthropic-ai/claude-code/cli.js"], "node")),
        (Agent::Claude, String::new())
    );
    assert_eq!(agent_of(&front(&["bun", "opencode"], "bun")), (Agent::Opencode, String::new()));
    assert_eq!(agent_of(&front(&["node", "server.js"], "node")), (Agent::Other, "node".to_owned()));
    assert_eq!(agent_of(&front(&["node"], "node")), (Agent::Other, "node".to_owned()));
    assert_eq!(agent_of("{}"), (Agent::Shell, String::new()));
    assert_eq!(agent_of("no"), (Agent::Shell, String::new()));
}

#[test]
fn keeps_only_safe_ids_and_window_keys() {
    assert!(is_id("9001"));
    assert!(!is_id(""));
    assert!(!is_id("12; rm"));
    assert!(!is_id("123456789012345678901"));
    assert!(is_window(""));
    assert!(is_window("3"));
    assert!(is_window("main-2_b"));
    assert!(!is_window("3 --help"));
    assert!(!is_window("../x"));
    assert!(!is_window("-x"));
}

#[test]
fn shows_home_as_a_tilde_and_leaves_other_folders_alone() {
    let home = Path::new(HOME);
    assert_eq!(shown_folder("/Users/robin", home), "~");
    assert_eq!(shown_folder("/Users/robin/x", home), "~/x");
    assert_eq!(shown_folder("/Users/robinson/x", home), "/Users/robinson/x");
    assert_eq!(shown_folder("/tmp", Path::new("")), "/tmp");
}

#[test]
fn keeps_the_last_reply_and_leaves_out_the_input_box_below_it() {
    let rule = "─".repeat(40);
    let capture = format!(
        "old line\n\n\n⏺ The tide tables are ready.\n\n✻ Done in 12s\n\n{rule}\n❯ \n{rule}\n  -- INSERT --\n\n"
    );
    assert_eq!(
        screen_lines(&capture),
        ["old line", "", "⏺ The tide tables are ready.", "", "✻ Done in 12s"]
    );
}

#[test]
fn keeps_a_screen_with_no_input_box_as_it_is() {
    assert_eq!(screen_lines("$ ls\nharbor  notes\n$"), ["$ ls", "harbor  notes", "$"]);
    let rule = "─".repeat(40);
    let long_after = format!("{rule}\nkept\n{rule}\n1\n2\n3\n4\n5\n6\n7\n8\n9");
    assert_eq!(screen_lines(&long_after).len(), 12);
    assert!(screen_lines("").is_empty());
}

#[test]
fn keeps_at_most_the_last_lines_that_fit() {
    let capture: String = (0..100).map(|at| format!("line {at}\n")).collect();
    let lines = screen_lines(&capture);
    assert_eq!(lines.len(), SCREEN_LINES);
    assert_eq!(lines.last().map(String::as_str), Some("line 99"));
}

#[test]
fn brings_text_pushed_to_the_far_right_back_to_the_left() {
    let far = format!("{}new task? /clear", " ".repeat(60));
    assert_eq!(screen_lines(&format!("  indented\n{far}")), ["  indented", "new task? /clear"]);
}

#[test]
fn reads_the_new_tab_tern_opened() {
    assert_eq!(new_block(r#"{"session": 11, "tab": 51, "block": 52}"#), Some("52".to_owned()));
    assert_eq!(new_block(r#"{"block": "52; x"}"#), None);
    assert_eq!(new_block("opened"), None);
}

#[test]
fn reads_the_command_a_tab_runs() {
    let process = r#"{"foreground": {"argv": ["/opt/homebrew/bin/herdr", "--session", "harbor"]}}"#;
    assert_eq!(
        foreground_arguments(process),
        Some("/opt/homebrew/bin/herdr --session harbor".to_owned())
    );
    assert_eq!(foreground_arguments(r#"{"foreground": {"argv": []}}"#), None);
    assert_eq!(foreground_arguments("not json"), None);
}
