use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSString, NSURL};
use raiden_core::protected::{self, Asking, Folder, Row};
use tauri::{AppHandle, Manager, State};
use tauri_nspanel::ManagerExt;

use crate::names::{self, Index};

const OFFERS: &str = "file-offers";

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
}

pub fn asking() -> bool {
    ASKING.load(Ordering::SeqCst)
}

pub fn withheld_at_launch(home: &str, allowed: Option<&[Folder]>) -> (Vec<PathBuf>, bool) {
    let home = names::real_home(home);
    let full_disk = protected::full_disk_access(std::path::Path::new(&home));
    (protected::withheld(&home, allowed, full_disk), full_disk)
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
                    .map(|folder| folder.path(&self.home))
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

    fn fresh(&self, allowed: Option<&[Folder]>) -> Asking {
        Asking::new(
            &self.home,
            &protected::shown(&self.home),
            allowed,
            self.full_disk,
            protected::readable,
        )
    }

    pub fn view(&self, allowed: Option<&[Folder]>) -> View {
        let running = self
            .run
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let asking = if running.asking() {
            running
        } else {
            self.fresh(allowed)
        };
        View {
            choice: choice_of(allowed, self.full_disk),
            folders: asking.rows().to_vec(),
            asking: asking.asking(),
            answered: asking.answered(),
            offer: protected::offers(allowed, self.full_disk, self.offered()),
            folder_icon: self.folder_icon.clone(),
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
            let path = folder.path(&self.home);
            match (held(before, &folder), held(after, &folder)) {
                (false, true) => opened.push(path),
                (true, false) => self.index.withhold(&path),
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
pub fn file_access(app: AppHandle, access: State<'_, FileAccess>) -> View {
    access.view(crate::settings::file_access(&app).as_deref())
}

#[tauri::command]
pub fn allow_file_access(app: AppHandle, access: State<'_, FileAccess>) -> View {
    let allowed = crate::settings::file_access(&app);
    let mut run = access.fresh(allowed.as_deref());
    if !run.start() || ASKING.swap(true, Ordering::SeqCst) {
        return access.view(allowed.as_deref());
    }
    *access.run.lock().unwrap_or_else(PoisonError::into_inner) = run;
    let shared = Arc::clone(&access.run);
    let handle = app.clone();
    let before = allowed.clone();
    let started = std::thread::Builder::new()
        .name("file access".to_owned())
        .spawn(move || {
            names::keep_from_downloading();
            let mut now = allowed.unwrap_or_default();
            protected::ask_each(
                &shared,
                &mut now,
                |folder| {
                    let granted = protected::readable(folder);
                    bring_back(&handle);
                    granted
                },
                |now| {
                    if let Err(why) = crate::settings::set_file_access(&handle, now) {
                        eprintln!("{why}");
                    }
                },
            );
            ASKING.store(false, Ordering::SeqCst);
        });
    if let Err(error) = started {
        eprintln!("Raiden could not ask macOS for its folders: {error}");
        ASKING.store(false, Ordering::SeqCst);
    }
    access.view(before.as_deref())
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

    #[test]
    fn the_panel_stays_while_macos_asks_about_a_folder() {
        assert!(crate::hides_on_resign());
        ASKING.store(true, Ordering::SeqCst);
        let stays = !crate::hides_on_resign();
        ASKING.store(false, Ordering::SeqCst);
        assert!(stays);
    }

    #[test]
    fn the_offer_shows_on_three_searches_at_most_and_never_after_not_now() {
        let scratch = Scratch::new("offers");
        let access = access(&scratch, false);
        let view = access.view(None);
        assert_eq!(view.choice, Choice::NotAsked);
        assert_eq!(states(&view), [Shown::Spotlight; 3]);
        assert!(view.offer);
        for _ in 0..2 {
            access.note_offer().unwrap();
        }
        assert!(access.view(None).offer);
        access.note_offer().unwrap();
        assert!(!access.view(None).offer);
        let fresh = Scratch::new("offers-not-now");
        let not_now = self::access(&fresh, false).view(Some(&[]));
        assert_eq!(not_now.choice, Choice::NotNow);
        assert!(!not_now.offer);
    }

    #[test]
    fn with_full_disk_access_every_folder_is_allowed_and_nothing_is_offered() {
        let scratch = Scratch::new("full-disk");
        let view = access(&scratch, true).view(None);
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
