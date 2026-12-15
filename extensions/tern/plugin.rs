use std::collections::HashMap;
use std::io::Read as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::thread::{JoinHandle, sleep};
use std::time::{Duration, Instant};

use super::sessions::{self, Agent, Group, SessionsView, State, Tab, Terminal, TerminalView};
use super::{herdr, rex};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{AppHandle, Manager, Runtime};

const TERN_LIMIT: Duration = Duration::from_secs(3);
const OPEN_LIMIT: Duration = Duration::from_secs(5);
const SCRIPT_LIMIT: Duration = Duration::from_secs(10);
const TAIL_BYTES: usize = 1024 * 1024;
const HERDR_CLOSED: &str = "Start Herdr in a terminal to see its sessions here.";
const DRAIN_LIMIT: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(10);
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const AT_ONCE: usize = 8;
const OPEN: &str = "/usr/bin/open";
const PS: &str = "/bin/ps";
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
    (!installed().is_empty()).then(|| Row {
        name: sessions::VIEW_TITLE.to_owned(),
        path: sessions::VIEW_ID.to_owned(),
        under: sessions::UNDER.to_owned(),
        accessory: String::new(),
    })
}

struct App {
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

fn tern() -> Option<App> {
    found(APP, PROGRAM)
}

fn rex_app() -> Option<App> {
    found(rex::APP, rex::PROGRAM)
}

fn herdr_program() -> Option<PathBuf> {
    herdr::locations(&home())
        .into_iter()
        .find(|program| program.is_file())
}

fn found(name: &str, program: &str) -> Option<App> {
    [PathBuf::from("/Applications"), home().join("Applications")]
        .into_iter()
        .map(|folder| folder.join(name))
        .find(|app| app.join(program).is_file())
        .map(|app| App {
            program: app.join(program),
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
    only: Option<Terminal>,
) -> Result<Vec<TerminalView>, String> {
    if let (Some(query), Some(row)) = (query, row) {
        (app.state::<Needs<R>>().note)(&app, sessions::VIEW_ID, query, row);
    }
    background(move || {
        let known = app.state::<Known>();
        let known: &Known = &known;
        let wanted: Vec<Terminal> = installed()
            .into_iter()
            .filter(|terminal| only.is_none_or(|only| only == *terminal))
            .collect();
        std::thread::scope(|scope| {
            let asked: Vec<_> = wanted
                .iter()
                .map(|&terminal| {
                    scope.spawn(move || TerminalView::of(terminal, read(terminal, known)))
                })
                .collect();
            asked
                .into_iter()
                .filter_map(|answer| answer.join().ok())
                .collect()
        })
    })
    .await
}

#[tauri::command]
async fn screen(terminal: Terminal, id: String, window: String) -> Result<Vec<String>, String> {
    background(move || match terminal {
        Terminal::Tern => {
            let Some(tern) = tern().filter(|_| checked(&id, &window).is_ok()) else {
                return Vec::new();
            };
            run(&tern.program, &capture_arguments(&id, &window), TERN_LIMIT)
                .map(|capture| sessions::screen_lines(&capture))
                .unwrap_or_default()
        }
        Terminal::Rex => {
            let Some(rex) = rex_app().filter(|_| rex::is_block_id(&id)) else {
                return Vec::new();
            };
            run_tail(&rex.program, &rex::capture_arguments(&id), TERN_LIMIT)
                .map(|capture| sessions::screen_lines(&capture))
                .unwrap_or_default()
        }
        Terminal::Herdr => herdr_program()
            .map(|program| herdr::screen(runner(program, TERN_LIMIT), &window, &id))
            .unwrap_or_default(),
    })
    .await
}

#[tauri::command]
async fn focus(terminal: Terminal, id: String, window: String) -> Result<(), String> {
    background(move || match terminal {
        Terminal::Tern => {
            checked(&id, &window)?;
            let tern = tern().ok_or_else(missing)?;
            run(&tern.program, &focus_arguments(&id, &window), TERN_LIMIT)
                .map_err(|_| "Tern could not show that tab. It may have closed.".to_owned())?;
            bring_forward(&tern)
        }
        Terminal::Rex => {
            let rex = rex_app().ok_or_else(missing)?;
            go_rex(&rex, &window, &id)
        }
        Terminal::Herdr => {
            let program = herdr_program().ok_or_else(missing)?;
            herdr::focus(runner(program.clone(), TERN_LIMIT), &window, &id)?;
            show_herdr(&program, &window, &id)
        }
    })
    .await?
}

fn go_rex(rex: &App, session: &str, block: &str) -> Result<(), String> {
    let shown = rex::go(
        runner(rex.program.clone(), TERN_LIMIT),
        runner(PathBuf::from(rex::OSASCRIPT), SCRIPT_LIMIT),
        session,
        block,
    );
    if shown.is_ok() {
        return Ok(());
    }
    bring_forward(rex)?;
    shown
}

fn herdr_tab<'a>(
    view: &'a SessionsView,
    program: &Path,
    session: &str,
    arguments_of: impl Fn(&Tab) -> Option<String>,
) -> Option<&'a Tab> {
    view.groups
        .iter()
        .flat_map(|group| group.tabs.iter())
        .filter(|tab| tab.agent == Agent::Other && tab.program == "herdr")
        .find(|tab| {
            arguments_of(tab)
                .is_some_and(|args| herdr::attached_session(&args, program) == Some(session))
        })
}

fn show_herdr(program: &Path, session: &str, pane: &str) -> Result<(), String> {
    let processes = run(
        Path::new(PS),
        &owned(&["-axo", "pid=,ppid=,uid=,args="]),
        TERN_LIMIT,
    )
    .unwrap_or_default();
    if let Some(tern) = tern() {
        let view = read_all(&Known::default()).unwrap_or_else(|_| SessionsView::empty(State::Closed));
        let arguments_of = |tab: &Tab| {
            let found = run(&tern.program, &process_arguments(tab), TERN_LIMIT).ok()?;
            sessions::foreground_arguments(&found)
        };
        if let Some(tab) = herdr_tab(&view, program, session, arguments_of) {
            run(&tern.program, &focus_arguments(&tab.id, &tab.window), TERN_LIMIT)
                .map_err(|_| "Tern could not show Herdr's tab.".to_owned())?;
            return bring_forward(&tern);
        }
    }
    if let Some(rex) = rex_app() {
        let view = rex::read(runner(rex.program.clone(), TERN_LIMIT), &home())
            .unwrap_or_else(|_| SessionsView::empty(State::Closed));
        let arguments_of = |tab: &Tab| {
            let found = run(&rex.program, &rex::process_arguments(&tab.id), TERN_LIMIT).ok()?;
            let pid = rex::foreground_pid(&found)?;
            herdr::arguments_of(&processes, pid).map(str::to_owned)
        };
        if let Some(tab) = herdr_tab(&view, program, session, arguments_of) {
            return go_rex(&rex, &tab.window, &tab.id);
        }
    }
    if let Some(app) = herdr_host(&processes, program, session) {
        return run(Path::new(OPEN), &owned(&["-a", &app]), OPEN_LIMIT)
            .map(drop)
            .map_err(|_| "Raiden could not bring Herdr's terminal forward.".to_owned());
    }
    open_herdr_in_tern(program, session, pane)
}

fn herdr_host(processes: &str, program: &Path, session: &str) -> Option<String> {
    let uid = unsafe { libc::getuid() };
    let applications = [
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
        home().join("Applications"),
    ];
    let installed = |bundle: &str| {
        let bundle = Path::new(bundle);
        bundle.is_dir()
            && bundle
                .components()
                .all(|part| matches!(part, std::path::Component::RootDir | std::path::Component::Normal(_)))
            && applications.iter().any(|allowed| bundle.starts_with(allowed))
    };
    herdr::host_app(processes, program, session, uid, installed)
}

fn open_herdr_in_tern(program: &Path, session: &str, pane: &str) -> Result<(), String> {
    let tern = tern().ok_or_else(|| HERDR_CLOSED.to_owned())?;
    let folder = folder_of(Terminal::Herdr, pane, session).unwrap_or_else(|_| {
        home().to_string_lossy().into_owned()
    });
    let window = tern_window(&tern).ok_or_else(|| HERDR_CLOSED.to_owned())?;
    let mut arguments = owned(&["new", "tab", "--window", &window, "--cwd", &folder, "--"]);
    arguments.extend(herdr::attach_command(program, session));
    run(&tern.program, &arguments, TERN_LIMIT)
        .map_err(|_| "Tern could not open Herdr.".to_owned())?;
    bring_forward(&tern)
}

fn tern_window(tern: &App) -> Option<String> {
    run(&tern.program, &owned(&["inspect", "--json"]), TERN_LIMIT)
        .ok()
        .and_then(|found| sessions::windows(&found).into_iter().find(|key| sessions::is_window(key)))
}

#[tauri::command]
async fn open_tab(terminal: Terminal, id: String, window: String) -> Result<(), String> {
    background(move || match terminal {
        Terminal::Tern => {
            checked(&id, &window)?;
            let tern = tern().ok_or_else(missing)?;
            let (group, tab) = find(&tern, &id, &window)?;
            let opened = run(&tern.program, &new_tab_arguments(&group, &tab), TERN_LIMIT)
                .map_err(|_| "Tern could not open a new tab.".to_owned())?;
            if let Some(block) = sessions::new_block(&opened) {
                let _ = run(&tern.program, &focus_arguments(&block, &tab.window), TERN_LIMIT);
            }
            bring_forward(&tern)
        }
        Terminal::Rex => {
            let folder = folder_of(terminal, &id, &window)?;
            let rex = rex_app().ok_or_else(missing)?;
            rex::open_tab(
                runner(rex.program, TERN_LIMIT),
                runner(PathBuf::from(rex::OSASCRIPT), SCRIPT_LIMIT),
                &window,
                &folder,
            )
            .map(drop)
        }
        Terminal::Herdr => {
            let program = herdr_program().ok_or_else(missing)?;
            herdr::open_tab(runner(program, TERN_LIMIT), &window, &id)
        }
    })
    .await?
}

#[tauri::command]
async fn reveal(terminal: Terminal, id: String, window: String) -> Result<(), String> {
    background(move || {
        let folder = folder_of(terminal, &id, &window)?;
        run(Path::new(OPEN), &owned(&["-R", &folder]), OPEN_LIMIT)
            .map(drop)
            .map_err(|_| "Finder could not show that folder.".to_owned())
    })
    .await?
}

#[tauri::command]
async fn launch(terminal: Terminal) -> Result<(), String> {
    background(move || match terminal {
        Terminal::Tern => bring_forward(&tern().ok_or_else(missing)?),
        Terminal::Rex => bring_forward(&rex_app().ok_or_else(missing)?),
        Terminal::Herdr => Err(HERDR_CLOSED.to_owned()),
    })
    .await?
}

fn installed() -> Vec<Terminal> {
    [Terminal::Tern, Terminal::Rex, Terminal::Herdr]
        .into_iter()
        .filter(|terminal| match terminal {
            Terminal::Tern => tern().is_some(),
            Terminal::Rex => rex_app().is_some(),
            Terminal::Herdr => herdr_program().is_some(),
        })
        .collect()
}

fn read(terminal: Terminal, known: &Known) -> Result<SessionsView, String> {
    match terminal {
        Terminal::Tern => read_all(known),
        Terminal::Rex => match rex_app() {
            Some(rex) => rex::read(runner(rex.program, TERN_LIMIT), &home()),
            None => Ok(SessionsView::empty(State::Missing)),
        },
        Terminal::Herdr => {
            let Some(program) = herdr_program() else {
                return Ok(SessionsView::empty(State::Missing));
            };
            let run = runner(program, TERN_LIMIT);
            match herdr::read(&run, &home(), real_folder) {
                Some(mut groups) if !groups.is_empty() => {
                    for tab in groups.iter_mut().flat_map(|group| group.tabs.iter_mut()) {
                        herdr::name_program(&run, tab);
                    }
                    Ok(SessionsView {
                        state: State::Open,
                        groups,
                    })
                }
                _ => Ok(SessionsView::empty(State::Closed)),
            }
        }
    }
}

fn folder_of(terminal: Terminal, id: &str, window: &str) -> Result<String, String> {
    let folder = match terminal {
        Terminal::Tern => {
            checked(id, window)?;
            find(&tern().ok_or_else(missing)?, id, window)?.1.folder
        }
        Terminal::Rex => {
            let rex = rex_app().ok_or_else(missing)?;
            if !rex::is_block_id(id) {
                return Err("That is not a Rex tab.".to_owned());
            }
            run(&rex.program, &rex::process_arguments(id), TERN_LIMIT)
                .ok()
                .and_then(|found| rex::program_of(&found))
                .map(|(_, _, folder)| folder)
                .ok_or_else(|| "That tab is no longer open in Rex.".to_owned())?
        }
        Terminal::Herdr => {
            let program = herdr_program().ok_or_else(missing)?;
            if !herdr::is_session(window) || !herdr::is_id(id) {
                return Err("That is not a Herdr tab.".to_owned());
            }
            run(&program, &herdr::snapshot_arguments(window), TERN_LIMIT)
                .ok()
                .and_then(|found| herdr::place(&found, id))
                .map(|place| place.folder)
                .ok_or_else(|| "That tab is no longer open in Herdr.".to_owned())?
        }
    };
    if folder.starts_with('/') {
        Ok(folder)
    } else {
        Err("The terminal did not say which folder that tab is in.".to_owned())
    }
}

fn runner(program: PathBuf, limit: Duration) -> impl Fn(&[String]) -> Option<String> {
    move |arguments| run(&program, arguments, limit).ok()
}

fn missing() -> String {
    "Raiden could not find that terminal.".to_owned()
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


fn bring_forward(found: &App) -> Result<(), String> {
    let app = found.app.to_string_lossy();
    let name = found
        .app
        .file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    run(Path::new(OPEN), &owned(&["-a", &app]), OPEN_LIMIT)
        .map(drop)
        .map_err(|_| format!("Raiden could not bring {name} forward."))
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

fn name_programs(tern: &App, known: &Known, groups: &mut [Group]) {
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

fn listed(tern: &App, window: &str) -> Option<Vec<Group>> {
    let home = home();
    run(
        &tern.program,
        &owned(&["ls", "--json", "--window", window]),
        TERN_LIMIT,
    )
    .ok()
    .and_then(|listing| sessions::groups(&listing, window, &home, real_folder).ok())
}

fn find(tern: &App, id: &str, window: &str) -> Result<(Group, Tab), String> {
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
    run_with(program, arguments, limit, false)
}

fn run_tail(program: &Path, arguments: &[String], limit: Duration) -> Result<String, Failure> {
    run_with(program, arguments, limit, true)
}

fn run_with(
    program: &Path,
    arguments: &[String],
    limit: Duration,
    tail: bool,
) -> Result<String, Failure> {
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
    let output = capped(child.stdout.take(), tail);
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

fn capped(stream: Option<std::process::ChildStdout>, tail: bool) -> JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let Some(mut stream) = stream else {
            return bytes;
        };
        if !tail {
            let _ = stream.take(MAX_BYTES + 1).read_to_end(&mut bytes);
            return bytes;
        }
        let mut chunk = [0u8; 64 * 1024];
        while let Ok(read) = stream.read(&mut chunk) {
            if read == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..read]);
            if bytes.len() > TAIL_BYTES * 2 {
                bytes.drain(..bytes.len() - TAIL_BYTES);
            }
        }
        if bytes.len() > TAIL_BYTES {
            bytes.drain(..bytes.len() - TAIL_BYTES);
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
    }
}
