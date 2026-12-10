use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{CStr, CString};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use raiden_core::files;
use raiden_core::protected::{self, same_place};

pub const LAST_USED: &CStr = c"com.apple.lastuseddate#PS";
const SECONDS_FROM_1970_TO_2001: f64 = 978_307_200.0;
const MOST_KEPT: usize = 2_000_000;
const NO_DATE: u32 = 0;
const READERS: usize = 4;
const READS_PER_READER: usize = 32;
const READS_BETWEEN_LOOKS: usize = 16;

pub fn last_used(path: &str) -> Option<f64> {
    raiden_core::reads::item(Path::new(path));
    let path = CString::new(path).ok()?;
    let mut stamp = [0_u8; 16];
    let read = unsafe {
        libc::getxattr(
            path.as_ptr(),
            LAST_USED.as_ptr(),
            stamp.as_mut_ptr().cast(),
            stamp.len(),
            0,
            libc::XATTR_NOFOLLOW,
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

fn under(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn held_back(path: &str, folder: &str) -> bool {
    protected::inside(Path::new(path), Path::new(folder))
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

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Held {
    #[default]
    Seeded,
    Dropped,
    Read,
}

#[derive(Default)]
struct Folder {
    held: Held,
    names: Vec<(u64, u32)>,
}

impl Folder {
    fn at(&self, name: u64) -> Result<usize, usize> {
        self.names.binary_search_by_key(&name, |(name, _)| *name)
    }
}

#[derive(Default)]
struct Kept {
    by_folder: HashMap<Box<str>, Folder>,
    seeded: bool,
    seeding: Vec<String>,
    count: usize,
}

impl Kept {
    fn get(&self, path: &str) -> Option<Option<f64>> {
        let (folder, name) = split(path);
        if let Some(kept) = self.by_folder.get(folder) {
            if let Ok(at) = kept.at(named(name)) {
                return Some(date(kept.names[at].1));
            }
            match kept.held {
                Held::Read => return Some(None),
                Held::Dropped => return None,
                Held::Seeded => {}
            }
        }
        let known = self.seeded && !self.seeding.iter().any(|root| under(path, root));
        known.then_some(None)
    }

    fn make_room(&mut self, more: usize) {
        if self.count + more > MOST_KEPT {
            *self = Self {
                seeded: false,
                ..Self::default()
            };
        }
    }

    fn folder(&mut self, folder: &str) -> &mut Folder {
        let count = &mut self.count;
        self.by_folder.entry(folder.into()).or_insert_with(|| {
            *count += 1;
            Folder::default()
        })
    }

    fn put(&mut self, path: &str, used: u32, over: bool) {
        self.make_room(2);
        let (folder, name) = split(path);
        let name = named(name);
        let kept = self.folder(folder);
        let added = match kept.at(name) {
            Ok(at) if over => {
                kept.names[at].1 = used;
                false
            }
            Ok(_) => false,
            Err(at) => {
                kept.names.insert(at, (name, used));
                true
            }
        };
        self.count += usize::from(added);
    }

    fn fill(&mut self, folder: &str, names: Vec<(u64, u32)>) {
        self.make_room(names.len() + 1);
        let kept = self.folder(folder);
        kept.held = Held::Read;
        let mut added = 0;
        for (name, used) in names.into_iter().filter(|(_, used)| *used != NO_DATE) {
            match kept.at(name) {
                Ok(at) => kept.names[at].1 = used,
                Err(at) => {
                    kept.names.insert(at, (name, used));
                    added += 1;
                }
            }
        }
        self.count += added;
        let known_without_a_mark =
            self.seeded && !self.seeding.iter().any(|root| under(folder, root));
        if known_without_a_mark {
            self.unmark(folder);
        }
    }

    fn shrink(&mut self) {
        if self.by_folder.capacity() > 2 * self.by_folder.len() + 64 {
            self.by_folder.shrink_to_fit();
        }
    }

    fn unmark(&mut self, folder: &str) {
        let Some(kept) = self.by_folder.get_mut(folder) else {
            return;
        };
        kept.held = Held::Seeded;
        if kept.names.is_empty() {
            self.by_folder.remove(folder);
            self.count -= 1;
        }
    }

    fn bytes(&self) -> usize {
        let folders = table_bytes::<(Box<str>, Folder)>(self.by_folder.capacity());
        let inside: usize = self
            .by_folder
            .iter()
            .map(|(folder, kept)| folder.len() + kept.names.capacity() * size_of::<(u64, u32)>())
            .sum();
        let seeding: usize = self.seeding.iter().map(String::capacity).sum();
        folders + inside + seeding + self.seeding.capacity() * size_of::<String>()
    }

    fn drop_folder(&mut self, folder: &str, kept_names: &[u64]) {
        let kept = self.folder(folder);
        let before = kept.names.len();
        kept.names.retain(|(name, _)| kept_names.contains(name));
        kept.held = Held::Dropped;
        let gone = before - kept.names.len();
        self.count -= gone;
    }

    fn take_in(&mut self, roots: &[String], found: Option<Vec<(String, f64)>>) {
        self.seeding.retain(|root| !roots.contains(root));
        let Some(found) = found.filter(|found| self.seeded || !found.is_empty()) else {
            return;
        };
        for (path, used) in found {
            self.put(&path, stored(Some(used)), false);
        }
        self.seeded = true;
    }

    fn forget_inside(&mut self, root: &str) -> bool {
        self.drop_inside(root);
        if self.seeded {
            self.seeding.push(root.to_owned());
        }
        self.seeded
    }

    fn drop_inside(&mut self, root: &str) {
        let count = &mut self.count;
        self.by_folder.retain(|folder, kept| {
            let inside = under(folder, root);
            if inside {
                *count -= kept.names.len() + 1;
            }
            !inside
        });
    }
}

enum Job {
    Seed(Vec<String>),
    Read(String),
}

#[derive(Default)]
struct Work {
    home: String,
    waiting: VecDeque<Job>,
    queued: HashSet<String>,
    withheld: Vec<String>,
    reading: bool,
    #[cfg(test)]
    reads: usize,
}

#[derive(Clone, Copy)]
pub struct Cost {
    pub took: Duration,
    pub cpu: Duration,
}

#[derive(Default)]
struct Shared {
    kept: Mutex<Kept>,
    work: Mutex<Work>,
    seeding: Mutex<Option<Cost>>,
}

impl Shared {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn work(&self) -> MutexGuard<'_, Work> {
        self.work.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn seeding(&self) -> MutexGuard<'_, Option<Cost>> {
        self.seeding.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn run_in_background() {
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_BACKGROUND, 0);
    }
}

fn read_folder(shared: &Shared, folder: &str, skip: &[String], home: &str) {
    raiden_core::reads::listing(Path::new(folder));
    let Ok(entries) = std::fs::read_dir(folder) else {
        shared.kept().fill(folder, Vec::new());
        return;
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let path = format!("{folder}/{name}");
        if !files::listed(&name, folder == home) || skip.iter().any(|kept| held_back(&path, kept)) {
            continue;
        }
        names.push((named(&name), stored(last_used(&path))));
    }
    shared.kept().fill(folder, names);
}

fn table_bytes<T>(capacity: usize) -> usize {
    if capacity == 0 {
        return 0;
    }
    let buckets = (capacity * 8).div_ceil(7).next_power_of_two();
    buckets * (size_of::<T>() + 1)
}

fn thread_cpu() -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut time) };
    Duration::new(
        u64::try_from(time.tv_sec).unwrap_or(0),
        u32::try_from(time.tv_nsec).unwrap_or(0),
    )
}

fn seed(shared: &Shared, roots: &[String]) {
    let started = Instant::now();
    let before = thread_cpu();
    let found = objc2::rc::autoreleasepool(|_| crate::files::last_used_dates(roots));
    let mut kept = shared.kept();
    let first = !kept.seeded;
    kept.take_in(roots, found);
    if first && kept.seeded {
        *shared.seeding() = Some(Cost {
            took: started.elapsed(),
            cpu: thread_cpu().saturating_sub(before),
        });
    }
}

impl Work {
    fn withholds(&self, path: &str) -> bool {
        self.withheld.iter().any(|folder| held_back(path, folder))
    }

    fn next(&mut self) -> Option<(Job, Vec<String>)> {
        loop {
            let job = self.waiting.pop_front()?;
            let job = match job {
                Job::Read(folder) => {
                    self.queued.remove(&folder);
                    if self.withholds(&folder) {
                        continue;
                    }
                    Job::Read(folder)
                }
                Job::Seed(mut roots) => {
                    roots.retain(|root| !self.withholds(root));
                    if roots.is_empty() {
                        continue;
                    }
                    Job::Seed(roots)
                }
            };
            let skip = match &job {
                Job::Read(folder) => self
                    .withheld
                    .iter()
                    .filter(|kept| same_place(Path::new(split(kept).0), Path::new(folder)))
                    .cloned()
                    .collect(),
                Job::Seed(_) => Vec::new(),
            };
            return Some((job, skip));
        }
    }

    fn drained(&mut self) {
        self.reading = false;
        self.waiting = VecDeque::new();
        self.queued = HashSet::new();
    }

    fn bytes(&self) -> usize {
        let jobs: usize = self
            .waiting
            .iter()
            .map(|job| match job {
                Job::Read(folder) => folder.capacity(),
                Job::Seed(roots) => roots
                    .iter()
                    .map(|root| root.capacity() + size_of::<String>())
                    .sum(),
            })
            .sum();
        let queued: usize = self.queued.iter().map(String::capacity).sum();
        let withheld: usize = self
            .withheld
            .iter()
            .map(|folder| folder.capacity() + size_of::<String>())
            .sum();
        self.waiting.capacity() * size_of::<Job>()
            + jobs
            + table_bytes::<String>(self.queued.capacity())
            + queued
            + withheld
    }
}

fn work_through(shared: &Arc<Shared>) {
    run_in_background();
    loop {
        let (job, skip, home) = {
            let mut work = shared.work();
            let Some((job, skip)) = work.next() else {
                work.drained();
                drop(work);
                shared.kept().shrink();
                return;
            };
            (job, skip, work.home.clone())
        };
        match job {
            Job::Seed(roots) => seed(shared, &roots),
            Job::Read(folder) => read_folder(shared, &folder, &skip, &home),
        }
    }
}

fn queue(shared: &Arc<Shared>, job: Job) {
    let mut work = shared.work();
    let waiting = match &job {
        Job::Read(folder) => !work.queued.insert(folder.clone()),
        Job::Seed(_) => false,
    };
    if !waiting {
        #[cfg(test)]
        {
            work.reads += usize::from(matches!(job, Job::Read(_)));
        }
        work.waiting.push_back(job);
    }
    if work.reading {
        return;
    }
    let reading = Arc::clone(shared);
    let started = crate::names::reading_thread("last used dates", move || work_through(&reading));
    work.reading = started.is_ok();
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
        let Some(folder) = folder.to_str() else {
            return;
        };
        let folder = folder.trim_end_matches('/');
        let skip: Vec<String> = {
            let work = self.shared.work();
            if work.withholds(folder) {
                return;
            }
            work.withheld
                .iter()
                .filter(|kept| same_place(Path::new(split(kept).0), Path::new(folder)))
                .cloned()
                .collect()
        };
        let mut kept = self.kept();
        if deep {
            if kept.forget_inside(folder) {
                drop(kept);
                queue(&self.shared, Job::Seed(vec![folder.to_owned()]));
            }
            return;
        }
        let kept_names: Vec<u64> = skip.iter().map(|path| named(split(path).1)).collect();
        kept.drop_folder(folder, &kept_names);
        drop(kept);
        queue(&self.shared, Job::Read(folder.to_owned()));
    }

    pub fn withhold(&self, folder: &Path) {
        let Some(folder) = folder.to_str() else {
            return;
        };
        let folder = folder.trim_end_matches('/').to_owned();
        let mut work = self.shared.work();
        let Work {
            waiting, queued, ..
        } = &mut *work;
        waiting.retain_mut(|job| match job {
            Job::Read(inside) if held_back(inside, &folder) => {
                queued.remove(inside.as_str());
                false
            }
            Job::Read(_) => true,
            Job::Seed(roots) => {
                roots.retain(|root| !held_back(root, &folder));
                !roots.is_empty()
            }
        });
        if !work
            .withheld
            .iter()
            .any(|kept| same_place(Path::new(kept), Path::new(&folder)))
        {
            work.withheld.push(folder);
        }
    }

    pub fn allow(&self, folder: &Path) {
        let Some(folder) = folder.to_str() else {
            return;
        };
        let folder = folder.trim_end_matches('/');
        self.shared
            .work()
            .withheld
            .retain(|kept| !same_place(Path::new(kept), Path::new(folder)));
    }

    pub fn start_over(&self, home: Option<&str>) {
        *self.kept() = Kept::default();
        *self.shared.seeding() = None;
        let mut work = self.shared.work();
        work.waiting.clear();
        work.queued.clear();
        work.withheld.clear();
        let Some(home) = home else {
            return;
        };
        let home = home.trim_end_matches('/');
        home.clone_into(&mut work.home);
        drop(work);
        queue(
            &self.shared,
            Job::Seed(vec![home.to_owned(), files::icloud_drive(home)]),
        );
    }

    pub fn bytes(&self) -> usize {
        let kept = self.kept().bytes();
        kept + self.shared.work().bytes()
    }

    #[cfg(test)]
    pub fn reads_queued(&self) -> usize {
        self.shared.work().reads
    }

    pub fn busy(&self) -> bool {
        let work = self.shared.work();
        work.reading || !work.waiting.is_empty()
    }

    pub fn seeding(&self) -> Option<Cost> {
        *self.shared.seeding()
    }

    pub fn seeded(&self) -> Option<usize> {
        let kept = self.kept();
        kept.seeded.then(|| {
            kept.by_folder
                .values()
                .flat_map(|kept| &kept.names)
                .filter(|(_, used)| *used != NO_DATE)
                .count()
        })
    }

    #[cfg(test)]
    pub fn seeded_from(&self, found: &[(&str, f64)]) {
        let found = found
            .iter()
            .map(|(path, used)| ((*path).to_owned(), *used))
            .collect();
        self.kept().take_in(&[], Some(found));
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
            kept.put(wanted[at], stored(used), true);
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
            .map(|_| {
                scope.spawn(|| {
                    crate::names::keep_from_downloading();
                    read(usize::MAX)
                })
            })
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
    fn a_link_gives_no_date_and_never_reaches_what_it_points_to() {
        let scratch = Scratch::new("link");
        let target = scratch.file("Documents/notes.md", Some(EPOCH + 1000));
        let link = scratch.0.join("notes link.md");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(last_used(link.to_str().unwrap()), None);
        assert_eq!(last_used(&target), Some(1000.0));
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
        kept.put("/old/one", NO_DATE, true);
        assert_eq!(kept.count, 2);
        kept.count = MOST_KEPT - 1;
        kept.put("/new/one", 1, true);
        assert_eq!(kept.count, 2);
        assert_eq!(kept.get("/new/one"), Some(Some(1.0)));
        assert_eq!(kept.get("/old/one"), None);
    }

    fn settled(used: &UsedDates) {
        let started = Instant::now();
        while used.busy() {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "the dates were never all read"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn known(used: &UsedDates, path: &str) -> Option<Option<f64>> {
        used.kept().get(path)
    }

    #[test]
    fn once_seeded_a_name_without_a_date_needs_no_reading() {
        let used = UsedDates::default();
        used.seeded_from(&[("/nowhere/a/report.txt", 10.0)]);
        let paths: Vec<String> = (0..1000).map(|at| format!("/nowhere/b/{at}.txt")).collect();
        let mut paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        paths.push("/nowhere/a/report.txt");
        let Ok(dated) = used.of(&paths, Some(Instant::now()), &mut || None::<()>) else {
            panic!("nothing newer was asked");
        };
        assert!(dated.complete);
        assert_eq!(dated.dates[1000], Some(10.0));
        assert!(dated.dates[..1000].iter().all(Option::is_none));
        assert_eq!(used.seeded(), Some(1));
    }

    #[test]
    fn spotlight_gives_the_homes_last_used_dates_when_the_index_is_ready() {
        let home = crate::names::real_home(&std::env::var("HOME").unwrap_or_default());
        let used = UsedDates::default();
        used.start_over(Some(&home));
        settled(&used);
        let dated = crate::files::last_used_dates(&[home]).unwrap_or_default();
        assert!(used.seeded().is_some() || dated.is_empty());
    }

    #[test]
    fn a_folder_spotlight_does_not_index_leaves_dates_to_be_read_as_searches_go() {
        let scratch = Scratch::new("unindexed");
        let report = scratch.file("a/report.txt", Some(EPOCH + 10));
        let used = UsedDates::default();
        used.start_over(scratch.0.to_str());
        settled(&used);
        assert_eq!(used.seeded(), None);
        assert_eq!(known(&used, &report), None);
        assert_eq!(dates(&used, &[&report]), [Some(10.0)]);
    }

    #[test]
    fn a_refreshed_folder_has_its_own_dates_read_again_and_nothing_else() {
        let scratch = Scratch::new("again");
        let report = scratch.file("a/report.txt", Some(EPOCH + 15));
        let deeper = scratch.file("a/b/notes.md", Some(EPOCH + 25));
        let beside = scratch.file("ab/report.txt", Some(EPOCH + 15));
        let used = UsedDates::default();
        used.seeded_from(&[(&report, 10.0), (&deeper, 20.0), (&beside, 10.0)]);
        used.forget(&scratch.0.join("a"), false);
        settled(&used);
        assert_eq!(known(&used, &report), Some(Some(15.0)));
        assert_eq!(known(&used, &deeper), Some(Some(20.0)));
        assert_eq!(known(&used, &beside), Some(Some(10.0)));
    }

    #[test]
    fn a_deep_refresh_leaves_dates_inside_unknown_until_spotlight_gives_them_again() {
        let mut kept = Kept::default();
        let root = "/home/a/b".to_owned();
        kept.take_in(
            &[],
            Some(vec![
                ("/home/a/b/c/notes.md".to_owned(), 1.0),
                ("/home/a/bc/notes.md".to_owned(), 1.0),
            ]),
        );
        assert!(kept.forget_inside(&root));
        assert_eq!(kept.get("/home/a/b/c/notes.md"), None);
        assert_eq!(kept.get("/home/a/b/c/other.md"), None);
        assert_eq!(kept.get("/home/a/bc/notes.md"), Some(Some(1.0)));
        assert_eq!(kept.get("/home/a/bc/other.md"), Some(None));
        kept.take_in(
            &[root],
            Some(vec![("/home/a/b/c/notes.md".to_owned(), 2.0)]),
        );
        assert_eq!(kept.get("/home/a/b/c/notes.md"), Some(Some(2.0)));
        assert_eq!(kept.get("/home/a/b/c/other.md"), Some(None));
    }

    #[test]
    fn spotlight_finding_no_dates_at_all_leaves_the_dates_unknown() {
        let mut kept = Kept::default();
        kept.take_in(&["/home".to_owned()], None);
        assert_eq!(kept.get("/home/notes.md"), None);
        kept.take_in(&["/home".to_owned()], Some(Vec::new()));
        assert_eq!(kept.get("/home/notes.md"), None);
        assert!(!kept.forget_inside("/home/a"));
    }

    #[test]
    fn a_folder_read_again_knows_its_undated_names_without_keeping_them() {
        let scratch = Scratch::new("undated");
        let dated = scratch.file("a/report.txt", Some(EPOCH + 4));
        let undated: Vec<String> = (0..50)
            .map(|at| scratch.file(&format!("a/draft {at}.txt"), None))
            .collect();
        let used = UsedDates::default();
        used.forget(&scratch.0.join("a"), false);
        settled(&used);
        assert_eq!(known(&used, &dated), Some(Some(4.0)));
        assert!(undated.iter().all(|path| known(&used, path) == Some(None)));
        assert_eq!(used.kept().count, 2);
    }

    #[test]
    fn queueing_a_folder_takes_the_same_time_however_many_are_waiting() {
        let used = UsedDates::default();
        used.shared.work().reading = true;
        let started = Instant::now();
        for at in 0..100_000 {
            used.forget(Path::new(&format!("/nowhere/folder {at}")), false);
        }
        used.forget(Path::new("/nowhere/folder 7"), false);
        let took = started.elapsed();
        assert_eq!(used.shared.work().waiting.len(), 100_000);
        assert_eq!(used.reads_queued(), 100_000);
        assert!(took < Duration::from_secs(2), "{took:?}");
    }

    #[test]
    fn folders_read_again_once_spotlight_gave_the_dates_keep_only_their_dates() {
        let scratch = Scratch::new("marks");
        let dated = scratch.file("dated/report.txt", Some(EPOCH + 5));
        let folders: Vec<std::path::PathBuf> = (0..50)
            .map(|at| {
                let folder = scratch.0.join(format!("undated {at}"));
                scratch.file(&format!("undated {at}/draft.txt"), None);
                folder
            })
            .collect();
        let used = UsedDates::default();
        used.seeded_from(&[(&dated, 5.0)]);
        for folder in &folders {
            used.forget(folder, false);
        }
        used.forget(&scratch.0.join("dated"), false);
        settled(&used);
        assert_eq!(used.kept().by_folder.len(), 1);
        assert_eq!(used.kept().count, 2);
        assert_eq!(known(&used, &dated), Some(Some(5.0)));
        let draft = folders[7].join("draft.txt");
        assert_eq!(known(&used, draft.to_str().unwrap()), Some(None));
    }

    #[test]
    fn the_size_of_the_dates_counts_what_waits_to_be_read() {
        let used = UsedDates::default();
        used.seeded_from(&[("/elsewhere/report.txt", 1.0)]);
        used.shared.work().reading = true;
        let empty = used.bytes();
        for at in 0..10_000 {
            used.forget(Path::new(&format!("/nowhere/folder {at}")), false);
        }
        let waiting = used.bytes();
        assert!(waiting >= empty + 10_000 * 100, "{empty} then {waiting}");
        work_through(&used.shared);
        assert!(
            used.bytes() < waiting / 4,
            "{waiting} then {}",
            used.bytes()
        );
    }

    #[test]
    fn withholding_a_folder_drops_the_reads_queued_inside_it() {
        let scratch = Scratch::new("withheld-queued");
        let desktop = scratch.0.join("Desktop");
        let shot = scratch.file("Desktop/Shots/shot.png", Some(EPOCH + 9));
        let notes = scratch.file("Notes/notes.md", Some(EPOCH + 7));
        let reads = raiden_core::reads::Watch::new(&desktop);
        let used = UsedDates::default();
        used.shared.work().reading = true;
        used.forget(&desktop, false);
        used.forget(&desktop.join("Shots"), false);
        used.forget(&scratch.0.join("Notes"), false);
        used.withhold(&desktop);
        work_through(&used.shared);
        assert_eq!(reads.reads(), 0, "something inside Desktop was read");
        assert_eq!(known(&used, &notes), Some(Some(7.0)));
        assert_eq!(known(&used, &shot), None);
        used.forget(&desktop.join("Shots"), false);
        assert!(!used.busy());
        used.allow(&desktop);
        used.forget(&desktop.join("Shots"), false);
        settled(&used);
        assert_eq!(known(&used, &shot), Some(Some(9.0)));
    }

    #[test]
    fn a_withheld_folder_and_what_is_inside_are_never_read() {
        let scratch = Scratch::new("withheld");
        let desktop = scratch.0.join("Desktop");
        let shot = scratch.file("Desktop/shot.png", Some(EPOCH + 9));
        let notes = scratch.file("notes.md", Some(EPOCH + 7));
        mark_used(&desktop, EPOCH + 9);
        let reads = raiden_core::reads::Watch::new(&desktop);
        let desktop = desktop.to_str().unwrap().to_owned();
        let used = UsedDates::default();
        used.start_over(scratch.0.to_str());
        settled(&used);
        used.seeded_from(&[(&desktop, 3.0), (&shot, 3.0)]);
        used.withhold(Path::new(&desktop));
        used.forget(Path::new(&desktop), false);
        used.forget(&scratch.0, false);
        settled(&used);
        assert_eq!(known(&used, &notes), Some(Some(7.0)));
        assert_eq!(known(&used, &desktop), Some(Some(3.0)));
        assert_eq!(known(&used, &shot), Some(Some(3.0)));
        assert_eq!(reads.reads(), 0, "something inside Desktop was read");
    }

    #[test]
    fn a_withheld_folder_named_in_another_case_is_never_read() {
        let scratch = Scratch::new("withheld-case");
        let desktop = scratch.0.join("Desktop");
        scratch.file("Desktop/Shots/shot.png", Some(EPOCH + 9));
        let notes = scratch.file("notes.md", Some(EPOCH + 7));
        let reads = raiden_core::reads::Watch::new(&desktop);
        let used = UsedDates::default();
        used.start_over(scratch.0.to_str());
        settled(&used);
        used.withhold(&scratch.0.join("DESKTOP"));
        used.forget(&desktop.join("Shots"), false);
        used.forget(&desktop, true);
        used.forget(&scratch.0, false);
        settled(&used);
        assert_eq!(known(&used, &notes), Some(Some(7.0)));
        assert_eq!(reads.reads(), 0, "something inside Desktop was read");
    }
}
