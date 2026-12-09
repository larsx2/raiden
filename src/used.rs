use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{CStr, CString};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use raiden_core::files;

pub const LAST_USED: &CStr = c"com.apple.lastuseddate#PS";
const SECONDS_FROM_1970_TO_2001: f64 = 978_307_200.0;
const MOST_KEPT: usize = 2_000_000;
const NO_DATE: u32 = 0;
const MOST_DEPTH: usize = 512;
const READERS: usize = 4;
const READS_PER_READER: usize = 32;
const READS_BETWEEN_LOOKS: usize = 16;

pub fn last_used(path: &str) -> Option<f64> {
    let path = CString::new(path).ok()?;
    let mut stamp = [0_u8; 16];
    let read = unsafe {
        libc::getxattr(
            path.as_ptr(),
            LAST_USED.as_ptr(),
            stamp.as_mut_ptr().cast(),
            stamp.len(),
            0,
            0,
        )
    };
    if read < 8 {
        return None;
    }
    let seconds = i64::from_le_bytes(stamp[..8].try_into().ok()?);
    let nanoseconds = i64::from_le_bytes(stamp[8..].try_into().ok()?);
    Some(seconds as f64 + nanoseconds as f64 / 1e9 - SECONDS_FROM_1970_TO_2001)
}

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

fn named(name: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    hasher.finish()
}

fn stored(used: Option<f64>) -> u32 {
    used.map_or(NO_DATE, |seconds| {
        seconds.round().clamp(1.0, f64::from(u32::MAX)) as u32
    })
}

fn date(stored: u32) -> Option<f64> {
    (stored != NO_DATE).then(|| f64::from(stored))
}

struct Folder {
    parent: u64,
    whole: bool,
    names: Vec<(u64, u32)>,
}

#[derive(Default)]
struct Kept {
    by_folder: HashMap<u64, Folder>,
    count: usize,
}

impl Kept {
    fn get(&self, path: &str) -> Option<Option<f64>> {
        let (folder, name) = split(path);
        let kept = self.by_folder.get(&named(folder))?;
        match kept
            .names
            .binary_search_by_key(&named(name), |(name, _)| *name)
        {
            Ok(at) => Some(date(kept.names[at].1)),
            Err(_) => kept.whole.then_some(None),
        }
    }

    fn make_room(&mut self, more: usize) {
        if self.count + more > MOST_KEPT {
            *self = Self::default();
        }
    }

    fn put(&mut self, path: &str, used: Option<f64>) {
        self.make_room(2);
        let (folder, name) = split(path);
        let count = &mut self.count;
        let kept = self.by_folder.entry(named(folder)).or_insert_with(|| {
            *count += 1;
            Folder {
                parent: named(split(folder).0),
                whole: false,
                names: Vec::new(),
            }
        });
        let name = named(name);
        match kept.names.binary_search_by_key(&name, |(name, _)| *name) {
            Ok(at) => kept.names[at].1 = stored(used),
            Err(at) => {
                kept.names.insert(at, (name, stored(used)));
                *count += 1;
            }
        }
    }

    fn fill(&mut self, folder: &str, mut names: Vec<(u64, u32)>) {
        names.sort_unstable();
        names.dedup_by_key(|(name, _)| *name);
        names.shrink_to_fit();
        self.make_room(names.len() + 1);
        self.count += names.len() + 1;
        let whole = Folder {
            parent: named(split(folder).0),
            whole: true,
            names,
        };
        if let Some(old) = self.by_folder.insert(named(folder), whole) {
            self.count -= old.names.len() + 1;
        }
    }

    fn whole(&self, folder: &str) -> bool {
        self.by_folder
            .get(&named(folder))
            .is_some_and(|kept| kept.whole)
    }

    fn inside(&self, folder: u64, root: u64) -> bool {
        let mut at = folder;
        for _ in 0..MOST_DEPTH {
            let Some(kept) = self.by_folder.get(&at) else {
                return false;
            };
            if kept.parent == root {
                return true;
            }
            at = kept.parent;
        }
        false
    }

    fn forget(&mut self, folder: &str, deep: bool) -> bool {
        let root = named(folder);
        let mut again = false;
        if let Some(kept) = self.by_folder.get_mut(&root) {
            again = kept.whole;
            self.count -= kept.names.len();
            kept.whole = false;
            kept.names = Vec::new();
        }
        if !deep {
            return again;
        }
        let gone: Vec<u64> = self
            .by_folder
            .iter()
            .filter(|(id, kept)| !kept.whole || **id == root || self.inside(**id, root))
            .map(|(id, _)| *id)
            .collect();
        for id in gone {
            if let Some(kept) = self.by_folder.remove(&id) {
                self.count -= kept.names.len() + 1;
                again |= kept.whole;
            }
        }
        again
    }
}

#[derive(Default)]
struct Warming {
    home: String,
    waiting: VecDeque<String>,
    pending: HashSet<String>,
    readers: usize,
}

#[derive(Default)]
struct Shared {
    kept: Mutex<Kept>,
    warming: Mutex<Warming>,
}

impl Shared {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn warming(&self) -> MutexGuard<'_, Warming> {
        self.warming.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn run_in_background() {
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_BACKGROUND, 0);
    }
}

fn read_folder(shared: &Arc<Shared>, folder: &str, home: &str) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let device = std::fs::metadata(folder).map(|found| found.dev()).ok();
    let mut names = Vec::new();
    let mut inside = Vec::new();
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !files::listed(&name, folder == home) {
            continue;
        }
        let path = format!("{folder}/{name}");
        if let Some(used) = last_used(&path) {
            names.push((named(&name), stored(Some(used))));
        }
        let opens = entry.file_type().is_ok_and(|kind| kind.is_dir())
            && files::opened(&name)
            && entry.metadata().ok().map(|found| found.dev()) == device;
        if opens {
            inside.push(path);
        }
    }
    let mut kept = shared.kept();
    kept.fill(folder, names);
    inside.retain(|path| !kept.whole(path));
    drop(kept);
    queue(shared, inside);
}

fn read_waiting(shared: &Arc<Shared>) {
    run_in_background();
    loop {
        let (folder, home) = {
            let mut warming = shared.warming();
            let Some(folder) = warming.waiting.pop_front() else {
                warming.readers -= 1;
                return;
            };
            warming.pending.remove(&folder);
            (folder, warming.home.clone())
        };
        read_folder(shared, &folder, &home);
    }
}

fn queue(shared: &Arc<Shared>, folders: Vec<String>) {
    let mut warming = shared.warming();
    for folder in folders {
        if warming.pending.insert(folder.clone()) {
            warming.waiting.push_back(folder);
        }
    }
    while warming.readers < READERS.min(warming.waiting.len()) {
        let reading = Arc::clone(shared);
        let started = std::thread::Builder::new()
            .name("last used dates".to_owned())
            .spawn(move || read_waiting(&reading));
        if started.is_err() {
            break;
        }
        warming.readers += 1;
    }
}

pub struct Dated {
    pub dates: Vec<Option<f64>>,
    pub complete: bool,
}

#[derive(Default)]
pub struct UsedDates {
    shared: Arc<Shared>,
}

impl UsedDates {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.shared.kept()
    }

    pub fn forget(&self, folder: &Path, deep: bool) {
        if let Some(folder) = folder.to_str() {
            let folder = folder.trim_end_matches('/');
            if self.kept().forget(folder, deep) {
                queue(&self.shared, vec![folder.to_owned()]);
            }
        }
    }

    pub fn start_over(&self, home: Option<&str>) {
        *self.kept() = Kept::default();
        let mut warming = self.shared.warming();
        warming.waiting.clear();
        warming.pending.clear();
        let Some(home) = home else {
            return;
        };
        let home = home.trim_end_matches('/');
        home.clone_into(&mut warming.home);
        drop(warming);
        queue(
            &self.shared,
            vec![home.to_owned(), files::icloud_drive(home)],
        );
    }

    pub fn bytes(&self) -> usize {
        let kept = self.kept();
        let folders = kept.by_folder.capacity() * (size_of::<(u64, Folder)>() + 1);
        let names: usize = kept
            .by_folder
            .values()
            .map(|kept| kept.names.capacity() * size_of::<(u64, u32)>())
            .sum();
        folders + names
    }

    pub fn warming(&self) -> bool {
        let warming = self.shared.warming();
        warming.readers > 0 || !warming.waiting.is_empty()
    }

    pub fn of<T>(
        &self,
        paths: &[&str],
        until: Option<Instant>,
        newer: &mut impl FnMut() -> Option<T>,
    ) -> Result<Dated, T> {
        let mut dates = vec![None; paths.len()];
        let mut missing = Vec::new();
        {
            let kept = self.kept();
            for (at, path) in paths.iter().enumerate() {
                match kept.get(path) {
                    Some(used) => dates[at] = used,
                    None => missing.push(at),
                }
            }
        }
        let wanted: Vec<&str> = missing.iter().map(|at| paths[*at]).collect();
        let (read, replaced) = read_all(&wanted, until, newer);
        let complete = read.len() == wanted.len();
        let mut kept = self.kept();
        for (at, used) in read {
            kept.put(wanted[at], used);
            dates[missing[at]] = date(stored(used));
        }
        match replaced {
            Some(next) => Err(next),
            None => Ok(Dated { dates, complete }),
        }
    }
}

type Read = Vec<(usize, Option<f64>)>;

fn read_all<T>(
    paths: &[&str],
    until: Option<Instant>,
    newer: &mut impl FnMut() -> Option<T>,
) -> (Read, Option<T>) {
    if paths.is_empty() {
        return (Vec::new(), None);
    }
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let read = |most: usize| {
        let mut read = Vec::new();
        while read.len() < most && !stop.load(Ordering::Relaxed) {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some(path) = paths.get(at) else {
                break;
            };
            read.push((at, last_used(path)));
        }
        read
    };
    let readers = (paths.len() / READS_PER_READER).clamp(1, READERS);
    std::thread::scope(|scope| {
        let helpers: Vec<_> = (1..readers)
            .map(|_| scope.spawn(|| read(usize::MAX)))
            .collect();
        let mut found = Vec::with_capacity(paths.len());
        let replaced = loop {
            let some = read(READS_BETWEEN_LOOKS);
            let finished = some.len() < READS_BETWEEN_LOOKS;
            found.extend(some);
            let replaced = newer();
            let late = until.is_some_and(|until| Instant::now() >= until);
            if replaced.is_some() || late {
                stop.store(true, Ordering::Relaxed);
            }
            if finished || replaced.is_some() || late {
                break replaced;
            }
        };
        for helper in helpers {
            found.extend(helper.join().unwrap_or_default());
        }
        (found, replaced)
    })
}

#[cfg(test)]
pub fn mark_used(path: &Path, seconds: i64) {
    let path = CString::new(path.to_str().unwrap()).unwrap();
    let mut stamp = [0_u8; 16];
    stamp[..8].copy_from_slice(&seconds.to_le_bytes());
    let set = unsafe {
        libc::setxattr(
            path.as_ptr(),
            LAST_USED.as_ptr(),
            stamp.as_ptr().cast(),
            stamp.len(),
            0,
            0,
        )
    };
    assert_eq!(set, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let folder =
                std::env::temp_dir().join(format!("raiden-used-{label}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            Self(folder.canonicalize().unwrap())
        }

        fn file(&self, relative: &str, used: Option<i64>) -> String {
            let path = self.0.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
            if let Some(seconds) = used {
                mark_used(&path, seconds);
            }
            path.to_str().unwrap().to_owned()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dates(used: &UsedDates, paths: &[&str]) -> Vec<Option<f64>> {
        match used.of(paths, None, &mut || None::<()>) {
            Ok(dated) => {
                assert!(dated.complete);
                dated.dates
            }
            Err(()) => panic!("nothing newer was asked"),
        }
    }

    const EPOCH: i64 = 978_307_200;

    #[test]
    fn last_used_dates_are_on_spotlights_clock() {
        let scratch = Scratch::new("clock");
        let file = scratch.file("x.txt", Some(EPOCH + 1000));
        assert_eq!(last_used(&file), Some(1000.0));
        assert_eq!(last_used(&format!("{file}-missing")), None);
    }

    #[test]
    fn a_date_is_read_once_until_its_folder_is_forgotten() {
        let scratch = Scratch::new("kept");
        let file = scratch.file("a/report.txt", Some(EPOCH + 10));
        let used = UsedDates::default();
        assert_eq!(dates(&used, &[&file]), [Some(10.0)]);
        mark_used(Path::new(&file), EPOCH + 20);
        assert_eq!(dates(&used, &[&file]), [Some(10.0)]);
        used.forget(&scratch.0.join("a"), false);
        assert_eq!(dates(&used, &[&file]), [Some(20.0)]);
    }

    #[test]
    fn forgetting_deeply_reaches_every_folder_inside_but_not_its_namesakes() {
        let scratch = Scratch::new("deep");
        let inside = scratch.file("a/b/c/notes.md", Some(EPOCH + 1));
        let beside = scratch.file("a/bc/notes.md", Some(EPOCH + 1));
        let used = warmed(&scratch.0);
        for path in [&inside, &beside] {
            mark_used(Path::new(path), EPOCH + 2);
        }
        used.forget(&scratch.0.join("a/b"), false);
        settled(&used);
        assert_eq!(known(&used, &inside), Some(Some(1.0)));
        used.forget(&scratch.0.join("a/b/"), true);
        settled(&used);
        assert_eq!(known(&used, &inside), Some(Some(2.0)));
        assert_eq!(known(&used, &beside), Some(Some(1.0)));
    }

    #[test]
    fn thousands_of_dates_read_at_once_land_beside_their_own_paths() {
        let scratch = Scratch::new("many");
        let paths: Vec<String> = (0..2000)
            .map(|at| {
                scratch.file(
                    &format!("p{}/f{at}.txt", at % 40),
                    (at % 3 != 0).then_some(EPOCH + at),
                )
            })
            .collect();
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        let wanted: Vec<Option<f64>> = (0..2000)
            .map(|at| (at % 3 != 0).then_some(at as f64))
            .collect();
        let used = UsedDates::default();
        assert_eq!(dates(&used, &paths), wanted);
        assert_eq!(used.kept().count, 2000 + 40);
        assert_eq!(dates(&used, &paths), wanted);
    }

    #[test]
    fn typing_on_stops_the_reading_and_keeps_what_was_read() {
        let scratch = Scratch::new("stopped");
        let paths: Vec<String> = (0..10_000)
            .map(|at| scratch.file(&format!("f{}/{at}.txt", at % 100), None))
            .collect();
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        let used = UsedDates::default();
        let mut asked = 0;
        let outcome = used.of(&paths, None, &mut || {
            asked += 1;
            Some("newer")
        });
        assert!(matches!(outcome, Err("newer")));
        assert_eq!(asked, 1);
        let kept = used.kept().count;
        assert!(kept >= READS_BETWEEN_LOOKS && kept < paths.len(), "{kept}");
    }

    #[test]
    fn reading_stops_at_its_time_limit_and_says_dates_are_missing() {
        let scratch = Scratch::new("late");
        let paths: Vec<String> = (0..10_000)
            .map(|at| scratch.file(&format!("f{}/{at}.txt", at % 100), Some(EPOCH + at)))
            .collect();
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        let used = UsedDates::default();
        let Ok(first) = used.of(&paths, Some(Instant::now()), &mut || None::<()>) else {
            panic!("nothing newer was asked");
        };
        assert!(!first.complete);
        let read = first.dates.iter().filter(|date| date.is_some()).count();
        assert!(read >= READS_BETWEEN_LOOKS && read < paths.len(), "{read}");
        assert!(
            paths
                .iter()
                .filter(|path| used.kept().get(path).is_some())
                .count()
                >= read
        );
        assert_eq!(dates(&used, &paths)[9_999], Some(9_999.0));
    }

    #[test]
    fn the_kept_dates_start_over_once_they_reach_their_bound() {
        let mut kept = Kept::default();
        kept.put("/old/one", None);
        assert_eq!(kept.count, 2);
        kept.count = MOST_KEPT - 1;
        kept.put("/new/one", Some(1.0));
        assert_eq!(kept.count, 2);
        assert_eq!(kept.get("/new/one"), Some(Some(1.0)));
        assert_eq!(kept.get("/old/one"), None);
    }

    fn warmed(home: &Path) -> UsedDates {
        let used = UsedDates::default();
        used.start_over(home.to_str());
        settled(&used);
        used
    }

    fn settled(used: &UsedDates) {
        let started = Instant::now();
        while used.warming() {
            assert!(
                started.elapsed() < std::time::Duration::from_secs(20),
                "the dates were never all read"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn known(used: &UsedDates, path: &str) -> Option<Option<f64>> {
        used.kept().get(path)
    }

    #[test]
    fn warming_up_reads_every_listed_name_and_leaves_hidden_and_noise_folders_out() {
        let scratch = Scratch::new("warm");
        let report = scratch.file("a/report.txt", Some(EPOCH + 10));
        let deeper = scratch.file("a/b/notes.md", Some(EPOCH + 20));
        let plain = scratch.file("a/plain.txt", None);
        let drive = scratch.file(
            "Library/Mobile Documents/com~apple~CloudDocs/Work/plan.key",
            Some(EPOCH + 30),
        );
        let hidden = scratch.file(".cache/x.txt", Some(EPOCH + 1));
        let noise = scratch.file("a/node_modules/x/index.js", Some(EPOCH + 1));
        let library = scratch.file("Library/Caches/x.txt", Some(EPOCH + 1));
        let used = warmed(&scratch.0);
        assert_eq!(known(&used, &report), Some(Some(10.0)));
        assert_eq!(known(&used, &deeper), Some(Some(20.0)));
        assert_eq!(known(&used, &plain), Some(None));
        assert_eq!(known(&used, &drive), Some(Some(30.0)));
        for left_out in [&hidden, &noise, &library] {
            assert_eq!(known(&used, left_out), None, "{left_out}");
        }
    }

    #[test]
    fn a_forgotten_folder_is_read_again_in_the_background() {
        let scratch = Scratch::new("again");
        let report = scratch.file("a/report.txt", Some(EPOCH + 10));
        let deeper = scratch.file("a/b/notes.md", Some(EPOCH + 20));
        let noise = scratch.file("a/node_modules/x.js", Some(EPOCH + 1));
        let used = warmed(&scratch.0);
        mark_used(Path::new(&report), EPOCH + 15);
        assert_eq!(known(&used, &report), Some(Some(10.0)));
        used.forget(&scratch.0.join("a"), false);
        settled(&used);
        assert_eq!(known(&used, &report), Some(Some(15.0)));
        mark_used(Path::new(&deeper), EPOCH + 25);
        used.forget(&scratch.0.join("a"), true);
        settled(&used);
        assert_eq!(known(&used, &deeper), Some(Some(25.0)));
        used.forget(&scratch.0.join("a/node_modules"), false);
        assert!(!used.warming());
        assert_eq!(known(&used, &noise), None);
    }
}
