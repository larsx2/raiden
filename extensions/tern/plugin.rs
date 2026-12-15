use std::collections::HashMap;
use std::io::Read as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::thread::{JoinHandle, sleep};
use std::time::{Duration, Instant};

use super::sessions::{self, Agent, Group, SessionsView, State, Tab};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{AppHandle, Manager, Runtime};

const TERN_LIMIT: Duration = Duration::from_secs(3);
const OPEN_LIMIT: Duration = Duration::from_secs(5);
const DRAIN_LIMIT: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(10);
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const AT_ONCE: usize = 8;
const OPEN: &str = "/usr/bin/open";
const APP: &str = "Tern.app";
const PROGRAM: &str = "Contents/MacOS/tern";
const NO_ANSWER: &str = "Tern did not answer. Raiden will try again.";

pub struct Needs<R: Runtime> {
    pub note: fn(&AppHandle<R>, &str, String, usize),
}

pub struct Row {
    pub name: String,
    pub path: String,
    pub under: String,
    pub accessory: String,
}

#[derive(Default)]
struct Known(Mutex<HashMap<String, (Agent, String)>>);

pub fn init<R: Runtime>(needs: Needs<R>) -> TauriPlugin<R> {
    Builder::new("tern")
        .invoke_handler(commands!(tauri::generate_handler))
        .setup(move |app, _api| {
            app.manage(needs);
            app.manage(Known::default());
            Ok(())
        })
        .build()
}

pub fn row<R: Runtime>(_app: &AppHandle<R>) -> Option<Row> {
    tern().map(|_| Row {
        name: sessions::VIEW_TITLE.to_owned(),
        path: sessions::VIEW_ID.to_owned(),
        under: sessions::UNDER.to_owned(),
        accessory: String::new(),
    })
}

struct Tern {
    app: PathBuf,
    program: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Unstarted,
    Exited,
    TimedOut,
    TooLong,
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn tern() -> Option<Tern> {
    [PathBuf::from("/Applications"), home().join("Applications")]
        .into_iter()
        .map(|folder| folder.join(APP))
        .find(|app| app.join(PROGRAM).is_file())
        .map(|app| Tern {
            program: app.join(PROGRAM),
            app,
        })
}

async fn background<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| format!("Raiden could not reach Tern: {error}"))
}

#[tauri::command]
async fn view<R: Runtime>(
    app: AppHandle<R>,
    query: Option<String>,
    row: Option<usize>,
) -> Result<SessionsView, String> {
    if let (Some(query), Some(row)) = (query, row) {
        (app.state::<Needs<R>>().note)(&app, sessions::VIEW_ID, query, row);
    }
    background(move || read_all(&app.state::<Known>())).await?
}

#[tauri::command]
async fn screen(id: String, window: String) -> Result<Vec<String>, String> {
    checked(&id, &window)?;
    background(move || {
        let Some(tern) = tern() else {
            return Vec::new();
        };
        run(&tern.program, &capture_arguments(&id, &window), TERN_LIMIT)
            .map(|capture| sessions::screen_lines(&capture))
            .unwrap_or_default()
    })
    .await
}

#[tauri::command]
async fn focus(id: String, window: String) -> Result<(), String> {
    checked(&id, &window)?;
    background(move || {
        let tern = tern().ok_or_else(missing)?;
        run(&tern.program, &focus_arguments(&id, &window), TERN_LIMIT)
            .map_err(|_| "Tern could not show that tab. It may have closed.".to_owned())?;
        bring_forward(&tern)
    })
    .await?
}

#[tauri::command]
async fn open_tab(id: String, window: String) -> Result<(), String> {
    checked(&id, &window)?;
    background(move || {
        let tern = tern().ok_or_else(missing)?;
        let (group, tab) = find(&tern, &id, &window)?;
        let opened = run(&tern.program, &new_tab_arguments(&group, &tab), TERN_LIMIT)
            .map_err(|_| "Tern could not open a new tab.".to_owned())?;
        if let Some(block) = sessions::new_block(&opened) {
            let _ = run(&tern.program, &focus_arguments(&block, &tab.window), TERN_LIMIT);
        }
        bring_forward(&tern)
    })
    .await?
}

#[tauri::command]
async fn reveal(id: String, window: String) -> Result<(), String> {
    checked(&id, &window)?;
    background(move || {
        let tern = tern().ok_or_else(missing)?;
        let (_, tab) = find(&tern, &id, &window)?;
        run(Path::new(OPEN), &reveal_arguments(&tab), OPEN_LIMIT)
            .map(drop)
            .map_err(|_| "Finder could not show that folder.".to_owned())
    })
    .await?
}

#[tauri::command]
async fn launch() -> Result<(), String> {
    background(|| bring_forward(&tern().ok_or_else(missing)?)).await?
}

fn missing() -> String {
    "Raiden could not find Tern in Applications.".to_owned()
}

fn checked(id: &str, window: &str) -> Result<(), String> {
    if sessions::is_id(id) && sessions::is_window(window) {
        Ok(())
    } else {
        Err("That is not a Tern tab.".to_owned())
    }
}

fn owned(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

fn capture_arguments(id: &str, window: &str) -> Vec<String> {
    owned(&["capture", id, "--surfaces", "--window", window])
}

fn focus_arguments(id: &str, window: &str) -> Vec<String> {
    owned(&["focus", id, "--window", window])
}

fn process_arguments(tab: &Tab) -> Vec<String> {
    owned(&["process", &tab.id, "--json", "--window", &tab.window])
}

fn new_tab_arguments(group: &Group, tab: &Tab) -> Vec<String> {
    owned(&[
        "new",
        "tab",
        &group.id,
        "--cwd",
        &tab.folder,
        "--window",
        &tab.window,
        "--json",
    ])
}

fn reveal_arguments(tab: &Tab) -> Vec<String> {
    owned(&["-R", &tab.folder])
}

fn bring_forward(tern: &Tern) -> Result<(), String> {
    let app = tern.app.to_string_lossy();
    run(Path::new(OPEN), &owned(&["-a", &app]), OPEN_LIMIT)
        .map(drop)
        .map_err(|_| "Raiden could not bring Tern forward.".to_owned())
}

fn read_all(known: &Known) -> Result<SessionsView, String> {
    let Some(tern) = tern() else {
        return Ok(SessionsView::empty(State::Missing));
    };
    let keys = match run(&tern.program, &owned(&["inspect", "--json"]), TERN_LIMIT) {
        Ok(found) => sessions::windows(&found),
        Err(Failure::Exited | Failure::Unstarted) => Vec::new(),
        Err(Failure::TimedOut | Failure::TooLong) => return Err(NO_ANSWER.to_owned()),
    };
    if keys.is_empty() {
        return Ok(SessionsView::empty(State::Closed));
    }
    let mut groups = Vec::new();
    for key in keys.iter().filter(|key| sessions::is_window(key)) {
        groups.extend(listed(&tern, key).ok_or_else(|| NO_ANSWER.to_owned())?);
    }
    name_programs(&tern, known, &mut groups);
    Ok(SessionsView {
        state: State::Open,
        groups,
    })
}

fn name_programs(tern: &Tern, known: &Known, groups: &mut [Group]) {
    let mut before = known.0.lock().unwrap_or_else(PoisonError::into_inner);
    let mut named = HashMap::new();
    let mut tabs: Vec<&mut Tab> = groups
        .iter_mut()
        .flat_map(|group| group.tabs.iter_mut())
        .collect();
    for chunk in tabs.chunks_mut(AT_ONCE) {
        let answers: Vec<Option<String>> = std::thread::scope(|scope| {
            let asked: Vec<_> = chunk
                .iter()
                .map(|tab| {
                    let arguments = process_arguments(tab);
                    scope.spawn(move || run(&tern.program, &arguments, TERN_LIMIT).ok())
                })
                .collect();
            asked
                .into_iter()
                .map(|answer| answer.join().ok().flatten())
                .collect()
        });
        for (tab, answer) in chunk.iter_mut().zip(answers) {
            let key = format!("{}/{}", tab.window, tab.id);
            let program = match answer {
                Some(process) => Some(sessions::agent_of(&process)),
                None => before.get(&key).cloned(),
            };
            if let Some((agent, name)) = program {
                tab.agent = agent;
                tab.program.clone_from(&name);
                named.insert(key, (agent, name));
            }
        }
    }
    *before = named;
}

fn listed(tern: &Tern, window: &str) -> Option<Vec<Group>> {
    let home = home();
    run(
        &tern.program,
        &owned(&["ls", "--json", "--window", window]),
        TERN_LIMIT,
    )
    .ok()
    .and_then(|listing| sessions::groups(&listing, window, &home, real_folder).ok())
}

fn find(tern: &Tern, id: &str, window: &str) -> Result<(Group, Tab), String> {
    let groups = listed(tern, window).ok_or_else(|| NO_ANSWER.to_owned())?;
    let (group, tab) = groups
        .into_iter()
        .find_map(|group| {
            let tab = group.tabs.iter().find(|tab| tab.id == id)?.clone();
            Some((group, tab))
        })
        .ok_or_else(|| "That tab is no longer open in Tern.".to_owned())?;
    if tab.folder.starts_with('/') {
        Ok((group, tab))
    } else {
        Err("Tern did not say which folder that tab is in.".to_owned())
    }
}

fn real_folder(folder: &str) -> String {
    let home = home();
    if home.as_os_str().is_empty() || !Path::new(folder).starts_with(&home) {
        return folder.to_owned();
    }
    std::fs::canonicalize(folder)
        .map(|real| real.to_string_lossy().into_owned())
        .unwrap_or_else(|_| folder.to_owned())
}

fn run(program: &Path, arguments: &[String], limit: Duration) -> Result<String, Failure> {
    let deadline = Instant::now() + limit;
    let mut child = Command::new(program)
        .args(arguments)
        .env_clear()
        .env("HOME", home())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|_| Failure::Unstarted)?;
    let output = capped(child.stdout.take());
    let (code, timed_out) = finish(&mut child, deadline);
    if !drained(&output, deadline.max(Instant::now() + DRAIN_LIMIT)) {
        stop_group(&child);
        return Err(Failure::TimedOut);
    }
    let bytes = output.join().map_err(|_| Failure::Exited)?;
    if timed_out {
        Err(Failure::TimedOut)
    } else if bytes.len() as u64 > MAX_BYTES {
        Err(Failure::TooLong)
    } else if code != Some(0) {
        Err(Failure::Exited)
    } else {
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

fn capped(stream: Option<std::process::ChildStdout>) -> JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(stream) = stream {
            let _ = stream.take(MAX_BYTES + 1).read_to_end(&mut bytes);
        }
        bytes
    })
}

fn finish(child: &mut Child, deadline: Instant) -> (Option<i32>, bool) {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return (status.code(), false),
            Ok(None) if Instant::now() < deadline => sleep(POLL),
            outcome => {
                stop_group(child);
                let _ = child.kill();
                let _ = child.wait();
                return (None, outcome.is_ok());
            }
        }
    }
}

fn stop_group(child: &Child) {
    if let Ok(group) = libc::pid_t::try_from(child.id()) {
        unsafe {
            libc::killpg(group, libc::SIGKILL);
        }
    }
}

fn drained<T>(reader: &JoinHandle<T>, until: Instant) -> bool {
    loop {
        if reader.is_finished() {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    static SCRIPTS: AtomicUsize = AtomicUsize::new(0);

    fn script(body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let path = std::env::temp_dir().join(format!(
            "raiden-tern-{}-{}",
            std::process::id(),
            SCRIPTS.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("written");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("made runnable");
        path
    }

    #[test]
    fn hands_each_value_as_one_argument_and_passes_only_home() {
        let program =
            script("printf '%s|%s|%s|%s' \"$1\" \"$HOME\" \"${USER-unset}\" \"${LOGNAME-unset}\"");
        let printed = run(&program, &owned(&["a b; ls"]), TERN_LIMIT).expect("ran");
        assert_eq!(printed, format!("a b; ls|{}|unset|unset", home().display()));
        let _ = std::fs::remove_file(program);
    }

    #[test]
    fn says_whether_a_program_failed_or_ran_too_long() {
        let failing = script("echo partial; exit 3");
        assert_eq!(run(&failing, &[], TERN_LIMIT), Err(Failure::Exited));
        let slow = script("sleep 5; echo late");
        let started = Instant::now();
        assert_eq!(
            run(&slow, &[], Duration::from_millis(200)),
            Err(Failure::TimedOut)
        );
        assert!(started.elapsed() < Duration::from_secs(3));
        assert_eq!(
            run(Path::new("/no/such/tern"), &[], TERN_LIMIT),
            Err(Failure::Unstarted)
        );
        let _ = std::fs::remove_file(failing);
        let _ = std::fs::remove_file(slow);
    }

    #[test]
    fn stops_reading_past_the_cap() {
        let long = script(&format!("head -c {} /dev/zero", MAX_BYTES + 10));
        assert_eq!(run(&long, &[], TERN_LIMIT), Err(Failure::TooLong));
        let _ = std::fs::remove_file(long);
    }

    #[test]
    fn stops_a_child_left_holding_the_output() {
        let holding = script("sleep 30 & echo started");
        let started = Instant::now();
        assert_eq!(
            run(&holding, &[], Duration::from_millis(300)),
            Err(Failure::TimedOut)
        );
        assert!(started.elapsed() < Duration::from_secs(3));
        let _ = std::fs::remove_file(holding);
    }

    #[test]
    fn refuses_tabs_that_are_not_tern_ids() {
        assert!(checked("123", "3").is_ok());
        assert!(checked("12 3", "3").is_err());
        assert!(checked("123", "-x").is_err());
    }

    fn harbor() -> (Group, Tab) {
        let tab = Tab {
            id: "13".to_owned(),
            window: "3".to_owned(),
            title: "Explain the tide tables".to_owned(),
            folder: "/Users/robin/Code/harbor".to_owned(),
            shown: "~/Code/harbor".to_owned(),
            number: 1,
            agent: Agent::Claude,
            program: String::new(),
        };
        let group = Group {
            id: "11".to_owned(),
            name: "harbor".to_owned(),
            on_screen: true,
            tabs: vec![tab.clone()],
        };
        (group, tab)
    }

    #[test]
    fn asks_tern_for_exactly_the_tab_its_window_and_its_folder() {
        let (group, tab) = harbor();
        assert_eq!(
            capture_arguments("13", "3"),
            owned(&["capture", "13", "--surfaces", "--window", "3"])
        );
        assert_eq!(
            focus_arguments("13", "3"),
            owned(&["focus", "13", "--window", "3"])
        );
        assert_eq!(
            process_arguments(&tab),
            owned(&["process", "13", "--json", "--window", "3"])
        );
        assert_eq!(
            new_tab_arguments(&group, &tab),
            owned(&[
                "new",
                "tab",
                "11",
                "--cwd",
                "/Users/robin/Code/harbor",
                "--window",
                "3",
                "--json"
            ])
        );
        assert_eq!(
            reveal_arguments(&tab),
            owned(&["-R", "/Users/robin/Code/harbor"])
        );
    }
}
