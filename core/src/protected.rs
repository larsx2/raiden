use std::path::{Component, Path, PathBuf};

use unicode_normalization::UnicodeNormalization;

use crate::files;

pub const OFFERED_AT_MOST: u32 = 3;
pub const FILES_AND_FOLDERS: &str = "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_FilesAndFolders";
const PRIVACY_DATABASE: &str = "Library/Application Support/com.apple.TCC/TCC.db";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Folder {
    Desktop,
    Documents,
    Downloads,
    IcloudDrive,
}

impl Folder {
    pub const ALL: [Self; 4] = [
        Self::Desktop,
        Self::Documents,
        Self::Downloads,
        Self::IcloudDrive,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Documents => "documents",
            Self::Downloads => "downloads",
            Self::IcloudDrive => "icloud_drive",
        }
    }

    /// ```
    /// use raiden_core::protected::Folder;
    /// assert_eq!(Folder::from_id("icloud_drive"), Some(Folder::IcloudDrive));
    /// assert_eq!(Folder::from_id("Desktop"), None);
    /// ```
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|folder| folder.id() == id)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop",
            Self::Documents => "Documents",
            Self::Downloads => "Downloads",
            Self::IcloudDrive => "iCloud Drive",
        }
    }

    /// ```
    /// use raiden_core::protected::Folder;
    /// assert_eq!(Folder::Downloads.path("/Users/me").to_str(), Some("/Users/me/Downloads"));
    /// assert_eq!(
    ///     Folder::IcloudDrive.path("/Users/me/").to_str(),
    ///     Some("/Users/me/Library/Mobile Documents/com~apple~CloudDocs")
    /// );
    /// ```
    pub fn path(self, home: &str) -> PathBuf {
        match self {
            Self::IcloudDrive => PathBuf::from(files::icloud_drive(home)),
            _ => Path::new(home.trim_end_matches('/')).join(self.name()),
        }
    }

    /// ```
    /// use std::path::PathBuf;
    /// use raiden_core::protected::Folder;
    /// let drive = PathBuf::from("/Users/me/Library/Mobile Documents/com~apple~CloudDocs");
    /// assert_eq!(
    ///     Folder::Desktop.paths("/Users/me"),
    ///     [PathBuf::from("/Users/me/Desktop"), drive.join("Desktop")]
    /// );
    /// assert_eq!(Folder::Downloads.paths("/Users/me"), [PathBuf::from("/Users/me/Downloads")]);
    /// ```
    pub fn paths(self, home: &str) -> Vec<PathBuf> {
        let mut paths = vec![self.path(home)];
        if matches!(self, Self::Desktop | Self::Documents) {
            paths.push(Self::IcloudDrive.path(home).join(self.name()));
        }
        paths
    }
}

pub fn shown(home: &str) -> Vec<Folder> {
    Folder::ALL
        .into_iter()
        .filter(|folder| {
            *folder != Folder::IcloudDrive || std::fs::symlink_metadata(folder.path(home)).is_ok()
        })
        .collect()
}

pub fn withheld(home: &str, allowed: Option<&[Folder]>, full_disk: bool) -> Vec<PathBuf> {
    if full_disk {
        return Vec::new();
    }
    Folder::ALL
        .into_iter()
        .filter(|folder| !allowed.unwrap_or_default().contains(folder))
        .flat_map(|folder| folder.paths(home))
        .collect()
}

pub(crate) fn loosely(name: &str) -> String {
    name.nfc().flat_map(char::to_lowercase).collect()
}

fn same_part(a: Component, b: Component) -> bool {
    if a == b {
        return true;
    }
    match (a.as_os_str().to_str(), b.as_os_str().to_str()) {
        (Some(a), Some(b)) if a.is_ascii() && b.is_ascii() => a.eq_ignore_ascii_case(b),
        (Some(a), Some(b)) => loosely(a) == loosely(b),
        _ => false,
    }
}

/// ```
/// use std::path::Path;
/// use raiden_core::protected::same_place;
/// assert!(same_place(Path::new("/Users/me/documents"), Path::new("/Users/me/Documents/")));
/// assert!(same_place(Path::new("/Users/me/Cafe\u{301}"), Path::new("/Users/me/CAFÉ")));
/// assert!(!same_place(Path::new("/Users/me/Documents 2"), Path::new("/Users/me/Documents")));
/// ```
pub fn same_place(a: &Path, b: &Path) -> bool {
    let (mut a, mut b) = (a.components(), b.components());
    loop {
        match (a.next_back(), b.next_back()) {
            (None, None) => return true,
            (Some(a), Some(b)) if same_part(a, b) => {}
            _ => return false,
        }
    }
}

/// ```
/// use std::path::Path;
/// use raiden_core::protected::inside;
/// let documents = Path::new("/Users/me/Documents");
/// assert!(inside(Path::new("/Users/me/DOCUMENTS/Taxes/return.pdf"), documents));
/// assert!(inside(Path::new("/Users/me/documents"), documents));
/// assert!(!inside(Path::new("/Users/me/Documents copy/a.txt"), documents));
/// assert!(!inside(Path::new("/Users/me"), documents));
/// ```
pub fn inside(path: &Path, folder: &Path) -> bool {
    let mut path = path.components();
    folder
        .components()
        .all(|part| path.next().is_some_and(|own| same_part(own, part)))
}

pub fn full_disk_access(home: &Path) -> bool {
    std::fs::File::open(home.join(PRIVACY_DATABASE)).is_ok()
}

pub fn readable(folder: &Path) -> bool {
    crate::reads::listing(folder);
    match std::fs::read_dir(folder) {
        Ok(_) => true,
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// ```
/// use raiden_core::protected::{offers, Folder};
/// assert!(offers(None, false, 2));
/// assert!(!offers(None, false, 3));
/// assert!(!offers(None, true, 0));
/// assert!(!offers(Some(&[]), false, 0));
/// assert!(!offers(Some(&[Folder::Desktop]), false, 0));
/// ```
pub fn offers(allowed: Option<&[Folder]>, full_disk: bool, offered: u32) -> bool {
    allowed.is_none() && !full_disk && offered < OFFERED_AT_MOST
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    Spotlight,
    Waiting,
    Asking,
    Allowed,
    Declined,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Row {
    pub folder: Folder,
    pub name: &'static str,
    pub path: String,
    pub state: State,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asking {
    rows: Vec<Row>,
    stopping: bool,
    problem: Option<String>,
}

impl Asking {
    pub fn new(
        home: &str,
        shown: &[Folder],
        allowed: Option<&[Folder]>,
        full_disk: bool,
        readable: impl Fn(&Path) -> bool,
    ) -> Self {
        let rows = shown
            .iter()
            .map(|folder| {
                let path = folder.path(home);
                let state = if !full_disk && !allowed.unwrap_or_default().contains(folder) {
                    State::Spotlight
                } else if readable(&path) {
                    State::Allowed
                } else {
                    State::Declined
                };
                Row {
                    folder: *folder,
                    name: folder.name(),
                    path: path.to_string_lossy().into_owned(),
                    state,
                }
            })
            .collect();
        Self {
            rows,
            stopping: false,
            problem: None,
        }
    }

    pub fn answer_for(&self, folder: &Path) -> Option<bool> {
        self.rows
            .iter()
            .find(|row| Path::new(&row.path) == folder)
            .and_then(|row| match row.state {
                State::Allowed => Some(true),
                State::Declined => Some(false),
                _ => None,
            })
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn start(&mut self) -> bool {
        self.stopping = false;
        self.problem = None;
        for row in &mut self.rows {
            if row.state == State::Spotlight {
                row.state = State::Waiting;
            }
        }
        self.asking()
    }

    pub fn ask_next(&mut self) -> Option<(Folder, PathBuf)> {
        if self.stopping {
            for row in &mut self.rows {
                if row.state == State::Waiting {
                    row.state = State::Spotlight;
                }
            }
            return None;
        }
        let row = self
            .rows
            .iter_mut()
            .find(|row| row.state == State::Waiting)?;
        row.state = State::Asking;
        Some((row.folder, PathBuf::from(&row.path)))
    }

    pub fn answer(&mut self, folder: Folder, allowed: bool) {
        if let Some(row) = self
            .rows
            .iter_mut()
            .find(|row| row.folder == folder && row.state == State::Asking)
        {
            row.state = if allowed {
                State::Allowed
            } else {
                State::Declined
            };
        }
    }

    pub fn stop(&mut self) {
        self.stopping = true;
        if !self.asking() {
            self.problem = None;
        }
    }

    pub fn give_up(&mut self, why: String) {
        for row in &mut self.rows {
            if matches!(row.state, State::Waiting | State::Asking) {
                row.state = State::Spotlight;
            }
        }
        self.problem = Some(why);
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    pub fn asking(&self) -> bool {
        self.rows
            .iter()
            .any(|row| matches!(row.state, State::Waiting | State::Asking))
    }

    pub fn answered(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| matches!(row.state, State::Allowed | State::Declined))
            .count()
    }
}

pub fn ask_each(
    asking: &std::sync::Mutex<Asking>,
    allowed: &mut Vec<Folder>,
    mut ask: impl FnMut(&Path) -> bool,
    mut save: impl FnMut(&[Folder]) -> Result<(), String>,
) {
    let run = || {
        asking
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    loop {
        let next = run().ask_next();
        let Some((folder, path)) = next else {
            return;
        };
        let granted = ask(&path);
        let mut now = allowed.clone();
        if !now.contains(&folder) {
            now.push(folder);
        }
        if let Err(why) = save(&now) {
            run().give_up(why);
            return;
        }
        *allowed = now;
        run().answer(folder, granted);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const HOME: &str = "/Users/me";
    const THREE: [Folder; 3] = [Folder::Desktop, Folder::Documents, Folder::Downloads];

    fn states(asking: &Asking) -> Vec<State> {
        asking.rows().iter().map(|row| row.state).collect()
    }

    #[test]
    fn folders_never_asked_about_stay_with_spotlight_and_answered_ones_say_how_macos_answered() {
        let downloads = Folder::Downloads.path(HOME);
        let asking = Asking::new(
            HOME,
            &THREE,
            Some(&[Folder::Desktop, Folder::Downloads]),
            false,
            |path| path != downloads,
        );
        assert_eq!(
            states(&asking),
            [State::Allowed, State::Spotlight, State::Declined]
        );
        assert!(!asking.asking());
        assert_eq!(asking.answered(), 2);
    }

    #[test]
    fn full_disk_access_counts_every_folder_as_allowed() {
        let asking = Asking::new(HOME, &THREE, None, true, |_| true);
        assert_eq!(states(&asking), [State::Allowed; 3]);
        assert!(withheld(HOME, None, true).is_empty());
    }

    #[test]
    fn asking_goes_through_each_folder_in_order_and_notes_every_answer() {
        let asking = Mutex::new(Asking::new(HOME, &THREE, None, false, |_| true));
        assert!(asking.lock().unwrap().start());
        let mut allowed = Vec::new();
        let mut seen = Vec::new();
        let mut asked = Vec::new();
        ask_each(
            &asking,
            &mut allowed,
            |path| {
                asked.push(path.to_owned());
                seen.push(states(&asking.try_lock().unwrap()));
                !path.ends_with("Documents")
            },
            |_| Ok(()),
        );
        assert_eq!(
            asked,
            [
                Folder::Desktop.path(HOME),
                Folder::Documents.path(HOME),
                Folder::Downloads.path(HOME)
            ]
        );
        assert_eq!(
            seen[1],
            [State::Allowed, State::Asking, State::Waiting],
            "the second prompt"
        );
        assert_eq!(allowed, THREE);
        let done = asking.lock().unwrap();
        assert_eq!(
            states(&done),
            [State::Allowed, State::Declined, State::Allowed]
        );
        assert!(!done.asking());
    }

    #[test]
    fn stopping_finishes_the_current_prompt_and_leaves_the_rest_to_spotlight() {
        let asking = Mutex::new(Asking::new(HOME, &THREE, None, false, |_| true));
        asking.lock().unwrap().start();
        let mut allowed = Vec::new();
        let mut saved = Vec::new();
        ask_each(
            &asking,
            &mut allowed,
            |_| {
                asking.try_lock().unwrap().stop();
                true
            },
            |now| {
                saved.push(now.to_vec());
                Ok(())
            },
        );
        assert_eq!(allowed, [Folder::Desktop]);
        assert_eq!(saved, [vec![Folder::Desktop]]);
        assert_eq!(
            states(&asking.lock().unwrap()),
            [State::Allowed, State::Spotlight, State::Spotlight]
        );
        assert_eq!(
            withheld(HOME, Some(&allowed), false),
            [
                Folder::Documents.path(HOME),
                Folder::IcloudDrive.path(HOME).join("Documents"),
                Folder::Downloads.path(HOME),
                Folder::IcloudDrive.path(HOME)
            ]
        );
    }

    #[test]
    fn an_answer_is_saved_before_its_row_says_so() {
        let asking = Mutex::new(Asking::new(HOME, &THREE, None, false, |_| true));
        asking.lock().unwrap().start();
        let mut allowed = Vec::new();
        let mut while_saving = Vec::new();
        ask_each(
            &asking,
            &mut allowed,
            |_| true,
            |now| {
                let run = asking.try_lock().unwrap();
                while_saving.push((now.to_vec(), states(&run), run.asking()));
                Ok(())
            },
        );
        assert_eq!(
            while_saving.last(),
            Some(&(
                THREE.to_vec(),
                vec![State::Allowed, State::Allowed, State::Asking],
                true
            )),
            "a look while the last answer is saved still sees it being asked"
        );
        assert_eq!(
            states(&asking.lock().unwrap()),
            [State::Allowed; 3],
            "and once saved it is allowed"
        );
    }

    #[test]
    fn a_failed_save_stops_asking_leaves_the_folder_to_spotlight_and_says_why() {
        let asking = Mutex::new(Asking::new(HOME, &THREE, None, false, |_| true));
        asking.lock().unwrap().start();
        let mut allowed = Vec::new();
        let mut asked = 0;
        ask_each(
            &asking,
            &mut allowed,
            |_| {
                asked += 1;
                true
            },
            |now| {
                if now.len() < 2 {
                    Ok(())
                } else {
                    Err("the settings file is read-only".to_owned())
                }
            },
        );
        assert_eq!(asked, 2);
        assert_eq!(allowed, [Folder::Desktop]);
        let run = asking.lock().unwrap();
        assert_eq!(
            states(&run),
            [State::Allowed, State::Spotlight, State::Spotlight]
        );
        assert!(!run.asking());
        assert_eq!(run.problem(), Some("the settings file is read-only"));
        let mut again = run.clone();
        again.start();
        assert_eq!(again.problem(), None);
    }

    #[test]
    fn asking_again_asks_only_the_folders_left() {
        let mut asking = Asking::new(HOME, &THREE, Some(&[Folder::Desktop]), false, |_| true);
        asking.start();
        assert_eq!(
            asking.ask_next(),
            Some((Folder::Documents, Folder::Documents.path(HOME)))
        );
    }

    #[test]
    fn until_allowed_every_protected_folder_is_withheld_and_not_now_keeps_them_so() {
        for allowed in [None, Some(&[][..])] {
            let every: Vec<PathBuf> = Folder::ALL
                .into_iter()
                .flat_map(|folder| folder.paths(HOME))
                .collect();
            assert_eq!(withheld(HOME, allowed, false), every);
        }
    }

    #[test]
    fn allowing_only_icloud_drive_still_withholds_the_desktop_and_documents_kept_in_it() {
        let drive = Folder::IcloudDrive.path(HOME);
        let only_drive = withheld(HOME, Some(&[Folder::IcloudDrive]), false);
        assert!(!only_drive.contains(&drive));
        assert!(only_drive.contains(&drive.join("Desktop")));
        assert!(only_drive.contains(&drive.join("Documents")));
        let with_desktop = withheld(HOME, Some(&[Folder::IcloudDrive, Folder::Desktop]), false);
        assert!(!with_desktop.contains(&drive.join("Desktop")));
        assert!(with_desktop.contains(&drive.join("Documents")));
    }

    fn scratch(label: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("raiden-protected-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn full_disk_access_shows_as_reading_the_privacy_database() {
        let home = scratch("full-disk");
        assert!(!full_disk_access(&home));
        let database = home.join(PRIVACY_DATABASE);
        std::fs::create_dir_all(database.parent().unwrap()).unwrap();
        std::fs::write(&database, "").unwrap();
        assert!(full_disk_access(&home));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn icloud_drive_is_shown_only_where_it_exists() {
        let home = scratch("drive");
        let text = home.to_str().unwrap();
        assert_eq!(shown(text), THREE);
        std::fs::create_dir_all(Folder::IcloudDrive.path(text)).unwrap();
        assert_eq!(shown(text), Folder::ALL);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_missing_folder_counts_as_readable_and_a_closed_one_does_not() {
        use std::os::unix::fs::PermissionsExt;
        let home = scratch("readable");
        assert!(readable(&home.join("Downloads")));
        let closed = home.join("Documents");
        std::fs::create_dir_all(&closed).unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let open = readable(&closed);
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!open);
        let _ = std::fs::remove_dir_all(&home);
    }
}
