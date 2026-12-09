use std::path::{Path, PathBuf};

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
        .map(|folder| folder.path(home))
        .collect()
}

pub fn full_disk_access(home: &Path) -> bool {
    std::fs::File::open(home.join(PRIVACY_DATABASE)).is_ok()
}

pub fn readable(folder: &Path) -> bool {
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
        }
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn start(&mut self) -> bool {
        self.stopping = false;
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
    mut answered: impl FnMut(&[Folder]),
) {
    loop {
        let next = asking
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .ask_next();
        let Some((folder, path)) = next else {
            return;
        };
        let granted = ask(&path);
        asking
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .answer(folder, granted);
        if !allowed.contains(&folder) {
            allowed.push(folder);
        }
        answered(allowed);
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
            |_| {},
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
            |now| saved.push(now.to_vec()),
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
                Folder::Downloads.path(HOME),
                Folder::IcloudDrive.path(HOME)
            ]
        );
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
            assert_eq!(
                withheld(HOME, allowed, false),
                Folder::ALL.map(|folder| folder.path(HOME))
            );
        }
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
