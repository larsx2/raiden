use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::names::Index;
use crate::used::{UsedDates, mark_used};

pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(label: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("raiden-{label}-{}", std::process::id()));
        remove(&folder);
        std::fs::create_dir_all(folder.join("home")).unwrap();
        Self(folder.canonicalize().unwrap())
    }

    pub fn with_state(label: &str) -> Self {
        let scratch = Self::new(label);
        for part in ["outside", "state"] {
            std::fs::create_dir_all(scratch.0.join(part)).unwrap();
        }
        scratch
    }

    pub fn home(&self) -> String {
        self.0.join("home").to_str().unwrap().to_owned()
    }

    pub fn at(&self, relative: &str) -> PathBuf {
        self.0.join("home").join(relative)
    }

    pub fn outside(&self, relative: &str) -> PathBuf {
        self.0.join("outside").join(relative)
    }

    pub fn state(&self) -> PathBuf {
        self.0.join("state")
    }

    pub fn file(&self, relative: &str) -> PathBuf {
        let path = self.at(relative);
        touch(&path);
        path
    }

    pub fn used(&self, relative: &str, seconds: Option<i64>) -> String {
        let path = self.file(relative);
        if let Some(seconds) = seconds {
            mark_used(&path, seconds);
        }
        path.to_str().unwrap().to_owned()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        remove(&self.0);
    }
}

fn remove(folder: &Path) {
    if std::fs::remove_dir_all(folder).is_err() && folder.exists() {
        opened_up(folder);
        let _ = std::fs::remove_dir_all(folder);
    }
}

pub fn opened_up(folder: &Path) {
    let _ = Command::new("/bin/chmod")
        .args(["-R", "u+rwx"])
        .arg(folder)
        .stderr(Stdio::null())
        .status();
}

pub fn touch(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::File::create(path).unwrap();
}

pub fn eventually(index: &Index, query: &str, wanted: bool) -> Duration {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(15) {
        let found = index
            .search(query, 10)
            .is_some_and(|found| !found.hits.is_empty());
        if found == wanted {
            return started.elapsed();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!(
        "{query:?} was still {} after 15 s",
        if wanted { "missing" } else { "there" }
    );
}

pub fn settled(used: &UsedDates) {
    let started = Instant::now();
    while used.busy() {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "the dates were never all read"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub fn left_in(state: &Path) -> Vec<String> {
    let mut left: Vec<String> = std::fs::read_dir(state)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    left
}
