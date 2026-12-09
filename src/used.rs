use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

pub const LAST_USED: &CStr = c"com.apple.lastuseddate#PS";
const SECONDS_FROM_1970_TO_2001: f64 = 978_307_200.0;
const MOST_KEPT: usize = 100_000;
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

#[derive(Default)]
struct Kept {
    by_folder: HashMap<String, HashMap<String, Option<f64>>>,
    count: usize,
}

impl Kept {
    fn get(&self, path: &str) -> Option<Option<f64>> {
        let (folder, name) = split(path);
        self.by_folder.get(folder)?.get(name).copied()
    }

    fn put(&mut self, path: &str, used: Option<f64>) {
        if self.count >= MOST_KEPT {
            *self = Self::default();
        }
        let (folder, name) = split(path);
        let names = self.by_folder.entry(folder.to_owned()).or_default();
        if names.insert(name.to_owned(), used).is_none() {
            self.count += 1;
        }
    }

    fn forget(&mut self, folder: &str, deep: bool) {
        if let Some(names) = self.by_folder.remove(folder) {
            self.count -= names.len();
        }
        if deep {
            let count = &mut self.count;
            self.by_folder.retain(|kept, names| {
                let inside = kept
                    .strip_prefix(folder)
                    .is_some_and(|rest| rest.starts_with('/'));
                if inside {
                    *count -= names.len();
                }
                !inside
            });
        }
    }
}

pub struct Dated {
    pub dates: Vec<Option<f64>>,
    pub complete: bool,
}

#[derive(Default)]
pub struct UsedDates {
    kept: Mutex<Kept>,
}

impl UsedDates {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn forget(&self, folder: &Path, deep: bool) {
        if let Some(folder) = folder.to_str() {
            self.kept().forget(folder.trim_end_matches('/'), deep);
        }
    }

    pub fn clear(&self) {
        *self.kept() = Kept::default();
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
            dates[missing[at]] = used;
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
        let used = UsedDates::default();
        dates(&used, &[&inside, &beside]);
        for path in [&inside, &beside] {
            mark_used(Path::new(path), EPOCH + 2);
        }
        used.forget(&scratch.0.join("a/b"), false);
        assert_eq!(dates(&used, &[&inside, &beside]), [Some(1.0), Some(1.0)]);
        used.forget(&scratch.0.join("a/b/"), true);
        assert_eq!(dates(&used, &[&inside, &beside]), [Some(2.0), Some(1.0)]);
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
        assert_eq!(used.kept().count, 2000);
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
        assert_eq!(used.kept().count, read);
        assert_eq!(dates(&used, &paths)[9_999], Some(9_999.0));
    }

    #[test]
    fn the_kept_dates_start_over_once_they_reach_their_bound() {
        let mut kept = Kept::default();
        for at in 0..MOST_KEPT {
            kept.put(&format!("/f{}/{at}", at % 100), None);
        }
        assert_eq!(kept.count, MOST_KEPT);
        kept.put("/new/one", Some(1.0));
        assert_eq!(kept.count, 1);
        assert_eq!(kept.get("/new/one"), Some(Some(1.0)));
        assert_eq!(kept.get("/f0/0"), None);
    }
}
