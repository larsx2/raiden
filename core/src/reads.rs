use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

static WATCHING: AtomicBool = AtomicBool::new(false);
static WATCHED: RwLock<Vec<(PathBuf, Arc<AtomicUsize>)>> = RwLock::new(Vec::new());

pub fn listing(folder: &Path) {
    note(folder, true);
}

pub fn item(path: &Path) {
    note(path, false);
}

fn note(path: &Path, counts_the_folder_itself: bool) {
    if !WATCHING.load(Ordering::Relaxed) {
        return;
    }
    let watched = WATCHED.read().unwrap_or_else(PoisonError::into_inner);
    for (folder, reads) in watched.iter() {
        if path.starts_with(folder) && (counts_the_folder_itself || path != folder.as_path()) {
            reads.fetch_add(1, Ordering::Relaxed);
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
/// ```
pub struct Watch(Arc<AtomicUsize>);

impl Watch {
    pub fn new(folder: &Path) -> Self {
        let reads = Arc::new(AtomicUsize::new(0));
        WATCHED
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push((folder.to_owned(), Arc::clone(&reads)));
        WATCHING.store(true, Ordering::Relaxed);
        Self(reads)
    }

    pub fn reads(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let mut watched = WATCHED.write().unwrap_or_else(PoisonError::into_inner);
        watched.retain(|(_, reads)| !Arc::ptr_eq(reads, &self.0));
        WATCHING.store(!watched.is_empty(), Ordering::Relaxed);
    }
}
