use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

static WATCHING: AtomicBool = AtomicBool::new(false);
static WATCHED: RwLock<Vec<(PathBuf, Arc<Counts>)>> = RwLock::new(Vec::new());

#[cfg(target_os = "macos")]
pub const MATERIALIZE_DATALESS_FILES: i32 = 3;
#[cfg(target_os = "macos")]
pub const THIS_THREAD: i32 = 1;
#[cfg(target_os = "macos")]
pub const MATERIALIZE_OFF: i32 = 1;

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn getiopolicy_np(kind: i32, scope: i32) -> i32;
}

#[derive(Default)]
struct Counts {
    reads: AtomicUsize,
    may_download: AtomicUsize,
}

pub fn listing(folder: &Path) {
    note(folder, true);
}

pub fn item(path: &Path) {
    note(path, false);
}

#[cfg(target_os = "macos")]
pub fn may_download() -> bool {
    unsafe { getiopolicy_np(MATERIALIZE_DATALESS_FILES, THIS_THREAD) != MATERIALIZE_OFF }
}

#[cfg(not(target_os = "macos"))]
pub fn may_download() -> bool {
    false
}

fn note(path: &Path, counts_the_folder_itself: bool) {
    if !WATCHING.load(Ordering::Relaxed) {
        return;
    }
    let watched = WATCHED.read().unwrap_or_else(PoisonError::into_inner);
    for (folder, counts) in watched.iter() {
        if path.starts_with(folder) && (counts_the_folder_itself || path != folder.as_path()) {
            counts.reads.fetch_add(1, Ordering::Relaxed);
            if may_download() {
                counts.may_download.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// ```
/// use std::path::Path;
/// use raiden_core::reads::{self, Watch};
/// let watch = Watch::new(Path::new("/Users/me/Documents"));
/// reads::item(Path::new("/Users/me/Documents"));
/// reads::listing(Path::new("/Users/me/Code"));
/// assert_eq!(watch.reads(), 0);
/// reads::listing(Path::new("/Users/me/Documents"));
/// reads::item(Path::new("/Users/me/Documents/taxes.pdf"));
/// assert_eq!(watch.reads(), 2);
/// assert_eq!(watch.reads_that_may_download(), 2);
/// ```
pub struct Watch(Arc<Counts>);

impl Watch {
    pub fn new(folder: &Path) -> Self {
        let counts = Arc::new(Counts::default());
        WATCHED
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push((folder.to_owned(), Arc::clone(&counts)));
        WATCHING.store(true, Ordering::Relaxed);
        Self(counts)
    }

    pub fn reads(&self) -> usize {
        self.0.reads.load(Ordering::Relaxed)
    }

    pub fn reads_that_may_download(&self) -> usize {
        self.0.may_download.load(Ordering::Relaxed)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let mut watched = WATCHED.write().unwrap_or_else(PoisonError::into_inner);
        watched.retain(|(_, counts)| !Arc::ptr_eq(counts, &self.0));
        WATCHING.store(!watched.is_empty(), Ordering::Relaxed);
    }
}
