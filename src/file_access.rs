use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use block2::RcBlock;
use objc2_app_kit::{NSWorkspace, NSWorkspaceDidActivateApplicationNotification};
use objc2_foundation::{NSNotification, NSOperationQueue, NSString, NSURL};
use raiden_core::protected::{self, Asking, Folder, Row};
use tauri::{AppHandle, Manager, State};
use tauri_nspanel::ManagerExt;

use crate::names::{self, Index};

const OFFERS: &str = "file-offers";
const PROMPTS: &str = "com.apple.UserNotificationCenter";

static ASKING: AtomicBool = AtomicBool::new(false);

pub struct FileAccess {
    index: Arc<Index>,
    home: String,
    offers: PathBuf,
    folder_icon: String,
    full_disk: bool,
    run: Arc<Mutex<Asking>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Choice {
    NotAsked,
    NotNow,
    Chosen,
    FullDisk,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    choice: Choice,
    folders: Vec<Row>,
    asking: bool,
    answered: usize,
    offer: bool,
    folder_icon: String,
    problem: Option<String>,
}

pub fn asking() -> bool {
    ASKING.load(Ordering::SeqCst)
}

pub fn hides_when_app_comes_forward(asking: bool, bundle: Option<&str>, ours: bool) -> bool {
    asking && !ours && bundle != Some(PROMPTS)
}

pub fn withheld_at_launch(home: &str, allowed: Option<&[Folder]>) -> (Vec<PathBuf>, bool) {
    let home = names::real_home(home);
    let full_disk = protected::full_disk_access(std::path::Path::new(&home));
    (protected::withheld(&home, allowed, full_disk), full_disk)
}

fn readable(index: Option<bool>, answered: Option<bool>) -> bool {
    match (index, answered) {
        (Some(true), _) | (None, None) => true,
        (Some(false), Some(answer)) | (None, Some(answer)) => answer,
        (Some(false), None) => false,
    }
}

fn choice_of(allowed: Option<&[Folder]>, full_disk: bool) -> Choice {
    match allowed {
        _ if full_disk => Choice::FullDisk,
        None => Choice::NotAsked,
        Some([]) => Choice::NotNow,
        Some(_) => Choice::Chosen,
    }
}

impl FileAccess {
    pub fn new(index: Arc<Index>, home: &str, state: &std::path::Path, full_disk: bool) -> Self {
        Self {
            index,
            home: names::real_home(home),
            offers: state.join(OFFERS),
            folder_icon: state.to_string_lossy().into_owned(),
            full_disk,
            run: Arc::new(Mutex::new(Asking::new("", &[], None, false, |_| false))),
        }
    }

    pub fn withheld(&self) -> Vec<PathBuf> {
        if self.full_disk {
            return Vec::new();
        }
        self.index.with(|_| ()).map_or_else(
            || {
                Folder::ALL
                    .iter()
                    .flat_map(|folder| folder.paths(&self.home))
                    .collect()
            },
            |()| self.index.withheld(),
        )
    }

    fn offered(&self) -> u32 {
        std::fs::read_to_string(&self.offers)
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0)
    }

    fn note_offer(&self) -> Result<(), String> {
        let next = self.offered().saturating_add(1);
        if let Some(folder) = self.offers.parent() {
            std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
        }
        std::fs::write(&self.offers, next.to_string()).map_err(|error| {
            format!(
                "Raiden could not note the file search offer in {}: {error}",
                self.offers.display()
            )
        })
    }

    fn last_run(&self) -> Asking {
        self.run
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn fresh(&self, allowed: Option<&[Folder]>, last: &Asking) -> Asking {
        Asking::new(
            &self.home,
            &protected::shown(&self.home),
            allowed,
            self.full_disk,
            |folder| readable(self.index.readable(folder), last.answer_for(folder)),
        )
    }

    pub fn view(&self, allowed: impl FnOnce() -> Option<Vec<Folder>>) -> View {
        let running = self.last_run();
        let allowed = allowed();
        let allowed = allowed.as_deref();
        let shown = if running.asking() {
            running.clone()
        } else {
            self.fresh(allowed, &running)
        };
        View {
            choice: choice_of(allowed, self.full_disk),
            folders: shown.rows().to_vec(),
            asking: shown.asking(),
            answered: shown.answered(),
            offer: protected::offers(allowed, self.full_disk, self.offered()),
            folder_icon: self.folder_icon.clone(),
            problem: running.problem().map(str::to_owned),
        }
    }

    fn allow(
        &self,
        allowed: impl Fn() -> Option<Vec<Folder>>,
        ask: impl FnMut(&Path) -> bool + Send + 'static,
        save: impl FnMut(&[Folder]) -> Result<(), String> + Send + 'static,
    ) -> (View, Option<JoinHandle<()>>) {
        let running = self.ask(allowed(), ask, save);
        (self.view(allowed), running)
    }

    fn ask(
        &self,
        allowed: Option<Vec<Folder>>,
        ask: impl FnMut(&Path) -> bool + Send + 'static,
        save: impl FnMut(&[Folder]) -> Result<(), String> + Send + 'static,
    ) -> Option<JoinHandle<()>> {
        let mut run = self.fresh(allowed.as_deref(), &self.last_run());
        if !run.start() || ASKING.swap(true, Ordering::SeqCst) {
            return None;
        }
        *self.run.lock().unwrap_or_else(PoisonError::into_inner) = run;
        let shared = Arc::clone(&self.run);
        let started = names::reading_thread("file access", move || {
            let mut now = allowed.unwrap_or_default();
            protected::ask_each(&shared, &mut now, ask, save);
            ASKING.store(false, Ordering::SeqCst);
        });
        match started {
            Ok(running) => Some(running),
            Err(error) => {
                self.run
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .give_up(format!(
                        "Raiden could not ask macOS for its folders: {error}"
                    ));
                ASKING.store(false, Ordering::SeqCst);
                None
            }
        }
    }

    fn follow(&self, before: Option<&[Folder]>, after: Option<&[Folder]>) {
        if self.full_disk {
            return;
        }
        let held =
            |list: Option<&[Folder]>, folder: &Folder| list.unwrap_or_default().contains(folder);
        let mut opened = Vec::new();
        for folder in Folder::ALL {
            match (held(before, &folder), held(after, &folder)) {
                (false, true) => opened.extend(folder.paths(&self.home)),
                (true, false) => {
                    for path in folder.paths(&self.home) {
                        self.index.withhold(&path);
                    }
                }
                _ => {}
            }
        }
        if !opened.is_empty() {
            names::allow_in_background(&self.index, opened);
        }
    }

    fn stop(&self) {
        self.run
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .stop();
    }
}

pub fn follow(app: &AppHandle, before: Option<&[Folder]>, after: Option<&[Folder]>) {
    if let Some(access) = app.try_state::<FileAccess>() {
        access.follow(before, after);
    }
}

pub fn stop_on_hide(app: &AppHandle) {
    if let Some(access) = app.try_state::<FileAccess>() {
        access.stop();
    }
}

pub fn hide_when_another_app_comes_forward(app: &AppHandle) {
    let handle = app.clone();
    let block = RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| {
        let front = NSWorkspace::sharedWorkspace().frontmostApplication();
        let bundle = front
            .as_ref()
            .and_then(|front| front.bundleIdentifier())
            .map(|bundle| bundle.to_string());
        let ours = front.as_ref().is_some_and(|front| {
            u32::try_from(front.processIdentifier()).is_ok_and(|pid| pid == std::process::id())
        });
        if hides_when_app_comes_forward(asking(), bundle.as_deref(), ours) {
            crate::hide_panel_keeping_questions(&handle);
        }
    });
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    let observer = unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(NSWorkspaceDidActivateApplicationNotification),
            None,
            Some(&NSOperationQueue::mainQueue()),
            &block,
        )
    };
    std::mem::forget(observer);
}

fn bring_back(app: &AppHandle) {
    crate::on_main_thread(app, |app| {
        if let Ok(panel) = app.get_webview_panel(crate::PANEL)
            && panel.is_visible()
        {
            panel.make_key_window();
        }
    });
}

#[tauri::command]
pub async fn file_access(app: AppHandle, access: State<'_, FileAccess>) -> Result<View, ()> {
    Ok(access.view(|| crate::settings::file_access(&app)))
}

#[tauri::command]
pub async fn allow_file_access(app: AppHandle, access: State<'_, FileAccess>) -> Result<View, ()> {
    let asked = app.clone();
    let saving = app.clone();
    Ok(access
        .allow(
            || crate::settings::file_access(&app),
            move |folder| {
                let granted = protected::readable(folder);
                bring_back(&asked);
                granted
            },
            move |now| crate::settings::set_file_access(&saving, now),
        )
        .0)
}

#[tauri::command]
pub fn stop_file_access(access: State<'_, FileAccess>) {
    access.stop();
}

#[tauri::command]
pub fn decline_file_access(app: AppHandle) -> Result<(), String> {
    if crate::settings::file_access(&app).is_some() {
        return Ok(());
    }
    crate::settings::set_file_access(&app, &[])
}

#[tauri::command]
pub fn count_file_offer(access: State<'_, FileAccess>) -> Result<(), String> {
    access.note_offer()
}

#[tauri::command]
pub async fn open_files_and_folders(app: AppHandle) -> Result<(), String> {
    crate::hide_panel(&app);
    let (sender, receiver) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || {
        let opened = NSURL::URLWithString(&NSString::from_str(protected::FILES_AND_FOLDERS))
            .is_some_and(|url| NSWorkspace::sharedWorkspace().openURL(&url));
        let _ = sender.send(opened);
    })
    .map_err(|error| error.to_string())?;
    if receiver.recv_timeout(std::time::Duration::from_secs(5)) == Ok(true) {
        Ok(())
    } else {
        Err("macOS did not open System Settings.".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use raiden_core::protected::State as Shown;
    use std::time::{Duration, Instant};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let folder = std::env::temp_dir()
                .join(format!("raiden-file-access-{label}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(folder.join("home")).unwrap();
            std::fs::create_dir_all(folder.join("state")).unwrap();
            Self(folder.canonicalize().unwrap())
        }

        fn home(&self) -> String {
            self.0.join("home").to_string_lossy().into_owned()
        }

        fn file(&self, relative: &str) {
            let path = self.0.join("home").join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, relative).unwrap();
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn access(scratch: &Scratch, full_disk: bool) -> FileAccess {
        FileAccess::new(
            Arc::default(),
            &scratch.home(),
            &scratch.0.join("state"),
            full_disk,
        )
    }

    fn states(view: &View) -> Vec<Shown> {
        view.folders.iter().map(|row| row.state).collect()
    }

    static ONE_RUN_AT_A_TIME: Mutex<()> = Mutex::new(());

    fn one_run() -> std::sync::MutexGuard<'static, ()> {
        ONE_RUN_AT_A_TIME
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    #[test]
    fn the_panel_stays_while_macos_asks_about_a_folder() {
        let _one = one_run();
        assert!(crate::hides_on_resign());
        ASKING.store(true, Ordering::SeqCst);
        let stays = !crate::hides_on_resign();
        ASKING.store(false, Ordering::SeqCst);
        assert!(stays);
    }

    #[test]
    fn while_asking_the_panel_hides_for_another_app_but_not_for_the_prompt() {
        assert!(hides_when_app_comes_forward(
            true,
            Some("com.apple.Safari"),
            false
        ));
        assert!(hides_when_app_comes_forward(true, None, false));
        assert!(!hides_when_app_comes_forward(true, Some(PROMPTS), false));
        assert!(!hides_when_app_comes_forward(
            true,
            Some("com.larsx2.raiden"),
            true
        ));
        assert!(!hides_when_app_comes_forward(
            false,
            Some("com.apple.Safari"),
            false
        ));
    }

    type Saved = Arc<Mutex<Option<Vec<Folder>>>>;

    fn saving_into(saved: &Saved) -> impl FnMut(&[Folder]) -> Result<(), String> + Send + 'static {
        let saved = Arc::clone(saved);
        move |now| {
            *saved.lock().unwrap() = Some(now.to_vec());
            Ok(())
        }
    }

    fn read(saved: &Saved) -> impl Fn() -> Option<Vec<Folder>> + '_ {
        || saved.lock().unwrap().clone()
    }

    #[test]
    fn folders_macos_already_allows_never_come_back_as_spotlight() {
        let _one = one_run();
        let scratch = Scratch::new("granted");
        let access = access(&scratch, false);
        for _ in 0..100 {
            let saved = Saved::default();
            let (reply, running) =
                access.allow(read(&saved), protected::readable, saving_into(&saved));
            assert!(
                !states(&reply).contains(&Shown::Spotlight),
                "{:?}",
                states(&reply)
            );
            assert_eq!(reply.asking, states(&reply) != [Shown::Allowed; 3]);
            running.expect("asking starts").join().unwrap();
            let view = access.view(read(&saved));
            assert_eq!(states(&view), [Shown::Allowed; 3]);
            assert!(!view.asking);
            assert_eq!(view.choice, Choice::Chosen);
        }
    }

    #[test]
    fn a_look_reads_the_settings_only_after_it_has_seen_the_run() {
        let _one = one_run();
        let scratch = Scratch::new("look-order");
        let access = access(&scratch, false);
        let saved = Saved::default();
        let (answer, answered) = std::sync::mpsc::channel::<()>();
        let (asking, asked) = std::sync::mpsc::channel::<()>();
        let running = access
            .ask(
                None,
                move |_| {
                    asking.send(()).unwrap();
                    answered.recv().is_ok()
                },
                saving_into(&saved),
            )
            .expect("asking starts");
        for _ in 0..2 {
            asked.recv().unwrap();
            answer.send(()).unwrap();
        }
        asked.recv().unwrap();
        let mut running = Some(running);
        let view = access.view(|| {
            let before = saved.lock().unwrap().clone();
            answer.send(()).unwrap();
            running.take().unwrap().join().unwrap();
            before
        });
        assert!(view.asking);
        assert_eq!(view.folders[2].state, Shown::Asking);
        assert_eq!(states(&access.view(read(&saved))), [Shown::Allowed; 3]);
    }

    #[test]
    fn a_look_while_an_answer_is_being_saved_never_shows_that_folder_as_spotlight() {
        let _one = one_run();
        let scratch = Scratch::new("mid-answer");
        let access = access(&scratch, false);
        let saved = Saved::default();
        let (saving, being_saved) = std::sync::mpsc::channel();
        let (go_on, wait) = std::sync::mpsc::channel::<()>();
        let into = Arc::clone(&saved);
        let running = access
            .ask(
                None,
                |_| true,
                move |now| {
                    *into.lock().unwrap() = Some(now.to_vec());
                    saving.send(now.len()).unwrap();
                    wait.recv().unwrap();
                    Ok(())
                },
            )
            .expect("asking starts");
        for count in 1..=3 {
            assert_eq!(being_saved.recv().unwrap(), count);
            let view = access.view(read(&saved));
            assert!(view.asking, "answer {count}");
            assert_eq!(
                view.folders[count - 1].state,
                Shown::Asking,
                "answer {count}"
            );
            go_on.send(()).unwrap();
        }
        running.join().unwrap();
        assert_eq!(states(&access.view(read(&saved))), [Shown::Allowed; 3]);
    }

    #[test]
    fn a_choice_that_cannot_be_saved_is_reported_and_leaves_the_rest_to_spotlight() {
        let _one = one_run();
        let scratch = Scratch::new("unsaved");
        let access = access(&scratch, false);
        let running = access
            .ask(
                None,
                |_| {
                    assert!(!raiden_core::reads::may_download());
                    true
                },
                |_| Err("Raiden could not save its settings".to_owned()),
            )
            .expect("asking starts");
        running.join().unwrap();
        let view = access.view(|| None);
        assert_eq!(states(&view), [Shown::Spotlight; 3]);
        assert!(!view.asking);
        assert_eq!(
            view.problem.as_deref(),
            Some("Raiden could not save its settings")
        );
        access.stop();
        assert_eq!(access.view(|| None).problem, None);
    }

    #[test]
    fn the_offer_shows_on_three_searches_at_most_and_never_after_not_now() {
        let scratch = Scratch::new("offers");
        let access = access(&scratch, false);
        let view = access.view(|| None);
        assert_eq!(view.choice, Choice::NotAsked);
        assert_eq!(states(&view), [Shown::Spotlight; 3]);
        assert!(view.offer);
        for _ in 0..2 {
            access.note_offer().unwrap();
        }
        assert!(access.view(|| None).offer);
        access.note_offer().unwrap();
        assert!(!access.view(|| None).offer);
        let fresh = Scratch::new("offers-not-now");
        let not_now = self::access(&fresh, false).view(|| Some(Vec::new()));
        assert_eq!(not_now.choice, Choice::NotNow);
        assert!(!not_now.offer);
    }

    #[test]
    fn showing_the_folders_never_lists_one() {
        let scratch = Scratch::new("never-lists");
        for folder in ["Desktop", "Documents", "Downloads"] {
            scratch.file(&format!("{folder}/kept.txt"));
        }
        let home = scratch.home();
        let watches: Vec<raiden_core::reads::Watch> = Folder::ALL
            .iter()
            .map(|folder| raiden_core::reads::Watch::new(&folder.path(&home)))
            .collect();
        let three = vec![Folder::Desktop, Folder::Documents, Folder::Downloads];
        for full_disk in [false, true] {
            let view = access(&scratch, full_disk).view(|| Some(three.clone()));
            assert_eq!(states(&view), [Shown::Allowed; 3]);
        }
        let index = names::start_withholding(&home, &scratch.0.join("state"), Vec::new());
        eventually(&index, "kept", true);
        let before: Vec<usize> = watches
            .iter()
            .map(raiden_core::reads::Watch::reads)
            .collect();
        let access = FileAccess::new(index, &home, &scratch.0.join("state"), false);
        let view = access.view(|| Some(three.clone()));
        assert_eq!(states(&view), [Shown::Allowed; 3]);
        let after: Vec<usize> = watches
            .iter()
            .map(raiden_core::reads::Watch::reads)
            .collect();
        assert_eq!(before, after, "showing the folders listed one");
        assert!(watches[..3].iter().all(|watch| watch.reads() > 0));
    }

    #[test]
    fn a_folder_just_allowed_counts_as_allowed_while_the_index_still_reads_it() {
        assert!(readable(Some(false), Some(true)));
        assert!(!readable(Some(false), Some(false)));
        assert!(!readable(Some(false), None));
        assert!(readable(Some(true), Some(false)));
        assert!(readable(None, None));
        assert!(!readable(None, Some(false)));
    }

    #[test]
    fn a_folder_macos_keeps_closed_shows_as_declined_from_what_the_index_found() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new("declined-from-index");
        scratch.file("Desktop/shot.png");
        scratch.file("Code/kept.txt");
        let home = scratch.home();
        let desktop = Folder::Desktop.path(&home);
        std::fs::set_permissions(&desktop, std::fs::Permissions::from_mode(0o000)).unwrap();
        let index = names::start_withholding(&home, &scratch.0.join("state"), Vec::new());
        eventually(&index, "kept", true);
        std::fs::set_permissions(&desktop, std::fs::Permissions::from_mode(0o755)).unwrap();
        let access = FileAccess::new(index, &home, &scratch.0.join("state"), false);
        let view = access.view(|| Some(vec![Folder::Desktop, Folder::Downloads]));
        assert_eq!(
            states(&view),
            [Shown::Declined, Shown::Spotlight, Shown::Allowed]
        );
    }

    #[test]
    fn with_full_disk_access_every_folder_is_allowed_and_nothing_is_offered() {
        let scratch = Scratch::new("full-disk");
        let view = access(&scratch, true).view(|| None);
        assert_eq!(view.choice, Choice::FullDisk);
        assert_eq!(states(&view), [Shown::Allowed; 3]);
        assert!(!view.offer);
    }

    fn eventually(index: &Index, query: &str, wanted: bool) {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(15) {
            let shown = index
                .search(query, 10)
                .is_some_and(|found| !found.hits.is_empty());
            if shown == wanted {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!(
            "{query:?} was never {}",
            if wanted { "found" } else { "gone" }
        );
    }

    #[test]
    fn allowing_only_icloud_drive_leaves_the_desktop_kept_in_it_unread() {
        let scratch = Scratch::new("drive-desktop");
        let drive = "Library/Mobile Documents/com~apple~CloudDocs";
        scratch.file(&format!("{drive}/Desktop/drive-desktop-secret.txt"));
        scratch.file(&format!("{drive}/drive-kept.txt"));
        let home = scratch.home();
        let reads =
            raiden_core::reads::Watch::new(&Folder::IcloudDrive.path(&home).join("Desktop"));
        let (withheld, _) = withheld_at_launch(&home, Some(&[Folder::IcloudDrive]));
        let index = names::start_withholding(&home, &scratch.0.join("state"), withheld);
        eventually(&index, "drive-kept", true);
        assert!(
            index
                .search("drive-desktop-secret", 10)
                .unwrap()
                .hits
                .is_empty()
        );
        while index.used.busy() {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            reads.reads(),
            0,
            "something inside iCloud Drive's Desktop was read"
        );
        let access = FileAccess::new(Arc::clone(&index), &home, &scratch.0.join("state"), false);
        access.follow(
            Some(&[Folder::IcloudDrive]),
            Some(&[Folder::IcloudDrive, Folder::Desktop]),
        );
        eventually(&index, "drive-desktop-secret", true);
        access.follow(
            Some(&[Folder::IcloudDrive, Folder::Desktop]),
            Some(&[Folder::IcloudDrive]),
        );
        eventually(&index, "drive-desktop-secret", false);
    }

    #[test]
    fn choosing_a_folder_opens_it_to_the_index_and_dropping_it_closes_it_again() {
        let scratch = Scratch::new("follow");
        scratch.file("Documents/plan-in-documents.txt");
        scratch.file("Code/kept.txt");
        let home = scratch.home();
        let (withheld, full_disk) = withheld_at_launch(&home, None);
        assert!(!full_disk);
        let index = names::start_withholding(&home, &scratch.0.join("state"), withheld);
        eventually(&index, "kept", true);
        let access = FileAccess::new(Arc::clone(&index), &home, &scratch.0.join("state"), false);
        access.follow(None, Some(&[Folder::Documents]));
        eventually(&index, "plan-in-documents", true);
        access.follow(Some(&[Folder::Documents]), Some(&[]));
        eventually(&index, "plan-in-documents", false);
        assert!(index.withheld().contains(&Folder::Documents.path(&home)));
    }
}
