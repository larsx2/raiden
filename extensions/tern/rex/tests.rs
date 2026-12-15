use std::cell::RefCell;

use super::*;

const HARBOR: &str = "session:0a1b2c3d-0000-4000-8000-00000000aa01";
const LIGHTHOUSE: &str = "session:0a1b2c3d-0000-4000-8000-00000000aa02";
const DUNES: &str = "session:0a1b2c3d-0000-4000-8000-00000000bb01";

fn listing() -> String {
    [
        "open".to_owned(),
        format!("current\t{LIGHTHOUSE}"),
        format!("session\t{HARBOR}\tharbor\tRobin's Mac\tfalse"),
        format!("session\t{DUNES}\t\u{f0358} dunes\tdune-box\ttrue"),
        format!("session\t{LIGHTHOUSE}\tLighthouse rollout\tRobin's Mac\tfalse"),
        "session\t-e do shell script\tsneaky\tRobin's Mac\tfalse".to_owned(),
        "session\tsession:short\tmissing its flag\tRobin's Mac".to_owned(),
        "something new\tignored".to_owned(),
        String::new(),
    ]
    .join("\n")
}

fn recording<'a>(
    calls: &'a RefCell<Vec<Vec<String>>>,
    answer: &'a str,
) -> impl Fn(&[String]) -> Option<String> + 'a {
    move |arguments: &[String]| {
        calls.borrow_mut().push(arguments.to_vec());
        Some(answer.to_owned())
    }
}

#[test]
fn groups_sessions_by_host_in_rex_order_and_marks_the_shown_one() {
    let found = view(&listing()).expect("read");
    assert_eq!(found.state, State::Open);
    let hosts: Vec<&str> = found.groups.iter().map(|group| group.name.as_str()).collect();
    assert_eq!(hosts, ["Robin's Mac", "dune-box"]);
    let mac = &found.groups[0];
    assert!(mac.on_screen);
    assert!(!found.groups[1].on_screen);
    let ids: Vec<&str> = mac.tabs.iter().map(|tab| tab.id.as_str()).collect();
    assert_eq!(ids, [HARBOR, LIGHTHOUSE]);
    let numbers: Vec<u64> = mac.tabs.iter().map(|tab| tab.number).collect();
    assert_eq!(numbers, [1, 2]);
    assert_eq!(mac.tabs[1].title, "Lighthouse rollout");
    assert_eq!(found.groups[1].tabs[0].title, "dunes");
}

#[test]
fn leaves_what_rex_does_not_say_empty() {
    let found = view(&listing()).expect("read");
    let tab = &found.groups[0].tabs[0];
    assert_eq!(tab.folder, "");
    assert_eq!(tab.shown, "");
    assert_eq!(tab.window, "");
    assert_eq!(tab.agent, Agent::Other);
    assert_eq!(tab.program, "");
}

#[test]
fn names_a_host_rex_left_blank() {
    let found = view(&format!("open\nsession\t{HARBOR}\tharbor\t\tfalse\n")).expect("read");
    assert_eq!(found.groups[0].name, "Rex");
    assert!(!found.groups[0].on_screen);
}

#[test]
fn says_when_rex_is_closed_or_refuses() {
    assert_eq!(view("closed\n"), Ok(SessionsView::empty(State::Closed)));
    assert_eq!(view("open\n"), Ok(SessionsView::empty(State::Open)));
    assert_eq!(view("error\t-1743\n"), Err(NOT_ALLOWED.to_owned()));
    assert_eq!(view("error\t-600\n"), Err(NO_ANSWER.to_owned()));
    assert_eq!(view(""), Err(NO_ANSWER.to_owned()));
    assert_eq!(view("{\"sessions\": []}"), Err(NO_ANSWER.to_owned()));
}

#[test]
fn reads_through_the_runner_with_the_fixed_script() {
    let calls = RefCell::new(Vec::new());
    let listing = listing();
    let found = read(recording(&calls, &listing)).expect("read");
    assert_eq!(found.groups.len(), 2);
    assert_eq!(*calls.borrow(), [owned(&["-e", LIST])]);
    assert_eq!(read(|_: &[String]| None), Err(NO_ANSWER.to_owned()));
}

#[test]
fn builds_each_value_as_its_own_argument_after_the_script() {
    assert_eq!(list_arguments(), owned(&["-e", LIST]));
    assert_eq!(show_arguments(HARBOR), owned(&["-e", SHOW, "--", HARBOR]));
    assert_eq!(
        new_session_arguments("/Users/robin/Code/harbor"),
        owned(&["-e", NEW_SESSION, "--", "/Users/robin/Code/harbor"])
    );
}

#[test]
fn keeps_a_hostile_value_out_of_the_script() {
    let hostile = "\" & (do shell script \"touch /tmp/owned\") & \"";
    let arguments = new_session_arguments(&format!("/Users/robin/{hostile}"));
    assert_eq!(arguments[1], NEW_SESSION);
    assert_eq!(arguments[2], "--");
    assert_eq!(arguments.len(), 4);
    for script in [LIST, SHOW, NEW_SESSION] {
        assert!(!script.contains("do shell script"));
        assert!(script.starts_with("on run argv"));
    }
    assert_eq!(show_arguments(hostile)[1], SHOW);
}

#[test]
fn refuses_ids_that_could_pass_for_flags_or_code() {
    assert!(is_session_id(HARBOR));
    assert!(is_session_id("host-1/session:0a1b"));
    for hostile in [
        "",
        "-e",
        "--",
        "-session:0a1b",
        "session:0a1b\nreturn",
        "session:0a1b\t1",
        "session 0a1b",
        "session:\"0a1b\"",
        "session:0a1b\u{0}",
        "séance:0a1b",
    ] {
        assert!(!is_session_id(hostile), "{hostile:?} passed");
    }
    assert!(!is_session_id(&"a".repeat(129)));
}

#[test]
fn refuses_folders_that_are_not_full_paths() {
    assert!(is_folder("/Users/robin/Code/harbor"));
    assert!(is_folder("/Users/robin/My Projects/tide \"tables\""));
    for hostile in ["", "~/Code", "Code/harbor", "-e", "/Users/robin\nCode", "/tmp/\u{1b}[2J"] {
        assert!(!is_folder(hostile), "{hostile:?} passed");
    }
}

#[test]
fn never_runs_anything_for_a_hostile_id() {
    let calls = RefCell::new(Vec::new());
    assert_eq!(
        show(recording(&calls, "shown\n"), "-e do shell script \"x\""),
        Err("That is not a Rex session.".to_owned())
    );
    assert_eq!(
        new_session(recording(&calls, "made\tsession:x\n"), "Code/harbor"),
        Err("Rex needs a full path to open a session in.".to_owned())
    );
    assert!(calls.borrow().is_empty());
}

#[test]
fn shows_a_session_and_explains_why_it_could_not() {
    let calls = RefCell::new(Vec::new());
    assert_eq!(show(recording(&calls, "shown\n"), HARBOR), Ok(()));
    assert_eq!(*calls.borrow(), [owned(&["-e", SHOW, "--", HARBOR])]);
    let cases = [
        ("closed\n", "Rex is not open."),
        ("error\t-1728\n", "That session is no longer open in Rex."),
        ("error\t-1743\n", NOT_ALLOWED),
        ("error\t-1712\n", NO_ANSWER),
        ("", NO_ANSWER),
        ("shown\nshown\n", NO_ANSWER),
    ];
    for (answer, said) in cases {
        assert_eq!(show(recording(&calls, answer), HARBOR), Err(said.to_owned()));
    }
    assert_eq!(show(|_: &[String]| None, HARBOR), Err(NO_ANSWER.to_owned()));
}

#[test]
fn opens_a_new_session_in_a_folder_and_returns_its_id() {
    let calls = RefCell::new(Vec::new());
    let answer = format!("made\t{DUNES}\n");
    assert_eq!(
        new_session(recording(&calls, &answer), "/Users/robin/Code/dunes"),
        Ok(DUNES.to_owned())
    );
    assert_eq!(
        *calls.borrow(),
        [owned(&["-e", NEW_SESSION, "--", "/Users/robin/Code/dunes"])]
    );
    assert_eq!(
        new_session(recording(&calls, "error\t-1743\n"), "/Users/robin"),
        Err(NOT_ALLOWED.to_owned())
    );
    for answer in ["made\t-e\n", "made\n", "error\t-10000\n", ""] {
        assert_eq!(
            new_session(recording(&calls, answer), "/Users/robin"),
            Err("Rex could not open a new session.".to_owned())
        );
    }
}
