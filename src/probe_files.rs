use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use raiden_core::names::Names;
use raiden_core::probe::{self, Idle, Measured, Ready, SECOND_LOOK};

use crate::{files, memory, names, used};

const NAMES_LOOKED_AT: usize = 4 * probe::SEARCHES;
const LONGEST_READY: Duration = Duration::from_secs(15 * 60);
const LONGEST_CHANGE: Duration = Duration::from_secs(10);
const LOOK_EVERY: Duration = Duration::from_millis(10);
const SAMPLED: usize = 200;
const LONGEST_STOP: Duration = Duration::from_secs(30);

const SAVED: [&str; 2] = ["names.idx", "names.swept"];

fn own_copy(state: &Path) -> std::io::Result<Scratch> {
    use std::os::unix::fs::DirBuilderExt;
    let copy = Scratch(std::env::temp_dir().join(format!("raiden-probe-{}", unique())));
    std::fs::DirBuilder::new().mode(0o700).create(&copy.0)?;
    for name in SAVED {
        let from = state.join(name);
        let Ok(found) = std::fs::metadata(&from) else {
            continue;
        };
        let to = copy.0.join(name);
        std::fs::copy(&from, &to)?;
        if let Ok(modified) = found.modified() {
            std::fs::File::options()
                .write(true)
                .open(&to)?
                .set_modified(modified)?;
        }
    }
    Ok(copy)
}

pub fn measure(home: &str, state: &Path, quick: bool) -> Measured {
    let home = home.to_owned();
    let state = state.to_owned();
    let measuring = names::reading_thread("probe", move || measure_here(&home, &state, quick));
    match measuring.map(std::thread::JoinHandle::join) {
        Ok(Ok(measured)) => measured,
        Ok(Err(_)) => Measured::not_ready("the probe failed while it measured".to_owned()),
        Err(error) => Measured::not_ready(format!("the probe could not start: {error}")),
    }
}

fn measure_here(home: &str, state: &Path, quick: bool) -> Measured {
    let started = Instant::now();
    let (withheld, _) = crate::file_access::withheld_at_launch(
        home,
        crate::settings::file_access_at_launch(cfg!(debug_assertions)).as_deref(),
    );
    let own = match own_copy(state) {
        Ok(own) => own,
        Err(error) => {
            return Measured::not_ready(format!(
                "the saved index could not be copied for the probe: {error}"
            ));
        }
    };
    let probed = Probed {
        index: names::start_withholding(home, &own.0, withheld),
        _own: own,
    };
    let index = &probed.index;
    let home = names::real_home(home);
    let ready = match ready(index, started) {
        Ok(ready) => ready,
        Err(why) => return Measured::not_ready(why),
    };
    let dates = dates(&home, index);
    let picks = files::picks_in(&state.join("usage"), &home);
    let Searched {
        timed: searches,
        complete,
        reordered,
        spotlight,
    } = searches(&home, index, &picks);
    let changes = freshness(&home, index);
    let index_bytes = index.with(Names::bytes).unwrap_or(0);
    let footprint = memory::own_footprint();
    let drift = drift(&home, index);
    let idle = (!quick).then(idle);
    Measured {
        ready: Ok(ready),
        searches,
        complete,
        reordered,
        dates,
        spotlight,
        changes,
        drift,
        idle,
        index_bytes,
        footprint,
    }
}

fn ready(index: &names::Index, started: Instant) -> Result<Ready, String> {
    let mut took = None;
    while started.elapsed() < LONGEST_READY {
        if took.is_none() && index.with(|_| ()).is_some() {
            took = Some(started.elapsed());
        }
        if let Some(took) = took
            && index.caught_up()
        {
            return Ok(Ready {
                built: index.built(),
                took,
                caught_up: started.elapsed(),
                peak: memory::own_peak(),
            });
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let stage = if took.is_some() {
        "caught up with changes"
    } else {
        "ready"
    };
    Err(format!(
        "the index was not {stage} after {} s",
        LONGEST_READY.as_secs()
    ))
}

type Timed = Vec<(String, f64)>;

struct Searched {
    timed: Timed,
    complete: Timed,
    reordered: usize,
    spotlight: Vec<String>,
}

fn dates(home: &str, index: &names::Index) -> Option<probe::Dates> {
    let started = Instant::now();
    while index.used.busy() {
        if started.elapsed() > LONGEST_READY {
            return None;
        }
        std::thread::sleep(LOOK_EVERY);
    }
    let seeding = index.used.seeding()?;
    let count = index.used.seeded()?;
    let (sampled, differing) = sample(home, index);
    Some(probe::Dates {
        took: seeding.took,
        cpu: seeding.cpu,
        bytes: index.used.bytes(),
        count,
        sampled,
        differing,
    })
}

fn sample(home: &str, index: &names::Index) -> (usize, Vec<String>) {
    let withheld = index.withheld();
    let roots = [home.to_owned(), raiden_core::files::icloud_drive(home)];
    let found = objc2::rc::autoreleasepool(|_| files::last_used_dates(&roots)).unwrap_or_default();
    let readable: Vec<(String, f64)> = found
        .into_iter()
        .filter(|(path, _)| {
            raiden_core::files::kept(path, home)
                && !withheld
                    .iter()
                    .any(|folder| raiden_core::protected::inside(Path::new(path), folder))
        })
        .collect();
    let step = (readable.len() / SAMPLED).max(1);
    let picked: Vec<&(String, f64)> = readable.iter().step_by(step).take(SAMPLED).collect();
    let differing = picked
        .iter()
        .filter_map(|(path, spotlight)| match used::last_used(path) {
            Some(own) if (own - spotlight).abs() <= 1.0 => None,
            Some(own) => Some(format!("differs by {:.0} s: {path}", own - spotlight)),
            None => Some(format!("has no date of its own: {path}")),
        })
        .collect();
    (picked.len(), differing)
}

fn answered(
    query: &str,
    home: &str,
    index: &names::Index,
    picks: &raiden_core::files::Picks,
    part: files::Part,
) -> Option<files::Answer> {
    let lifts = picks.lifts(query, crate::picks::now());
    let outcome = objc2::rc::autoreleasepool(|_| {
        files::search(query, home, index, &lifts, part, || None::<()>)
    });
    match outcome {
        files::Outcome::Done(answer) => Some(answer),
        files::Outcome::Replaced(()) => None,
    }
}

fn names_across(index: &names::Index) -> Vec<String> {
    index
        .with(|names| {
            let step = (names.len() / NAMES_LOOKED_AT).max(1);
            names
                .paths()
                .step_by(step)
                .take(NAMES_LOOKED_AT)
                .map(|path| path.rsplit('/').next().unwrap_or_default().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn searches(home: &str, index: &names::Index, picks: &raiden_core::files::Picks) -> Searched {
    let names = names_across(index);
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let queries = probe::queries(&names);
    let mut timed = Vec::with_capacity(queries.len());
    let mut complete = Vec::new();
    let mut reordered = 0;
    let ms = |started: Instant| started.elapsed().as_secs_f64() * 1000.0;
    for query in &queries {
        let started = Instant::now();
        let first = answered(query, home, index, picks, files::Part::First);
        timed.push((query.clone(), ms(started)));
        let Some(first) = first.filter(|first| first.more) else {
            continue;
        };
        let whole = answered(query, home, index, picks, files::Part::Whole);
        complete.push((query.clone(), ms(started)));
        if let Some(whole) = whole {
            reordered += usize::from(files::reordered(&first, &whole));
        }
    }
    let spotlight = index
        .search("", 0)
        .map(|lookup| lookup.blocked.to_vec())
        .unwrap_or_default();
    Searched {
        timed,
        complete,
        reordered,
        spotlight,
    }
}

struct Scratch(PathBuf);

struct Probed {
    index: std::sync::Arc<names::Index>,
    _own: Scratch,
}

impl Drop for Probed {
    fn drop(&mut self) {
        self.index.stop(LONGEST_STOP);
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn unique() -> String {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.subsec_nanos());
    format!("rp{:x}{nanos:x}", std::process::id())
}

fn shows(index: &names::Index, path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    index
        .search(name, 10)
        .is_some_and(|lookup| lookup.hits.iter().any(|hit| Path::new(&hit.path) == path))
}

fn timed(change: std::io::Result<()>, seen: impl Fn() -> bool) -> Result<Duration, String> {
    if let Err(error) = change {
        return Err(format!("could not be made: {error}"));
    }
    let started = Instant::now();
    while started.elapsed() < LONGEST_CHANGE {
        if seen() {
            return Ok(started.elapsed());
        }
        std::thread::sleep(LOOK_EVERY);
    }
    Err(format!("not seen within {} s", LONGEST_CHANGE.as_secs()))
}

fn freshness(home: &str, index: &names::Index) -> Vec<(String, Result<Duration, String>)> {
    let id = unique();
    let scratch = Scratch(Path::new(home).join(format!("Raiden probe {id}")));
    if let Err(error) = std::fs::create_dir(&scratch.0) {
        return vec![(
            "scratch folder".to_owned(),
            Err(format!("could not be made: {error}")),
        )];
    }
    let new = scratch.0.join(format!("{id}-new.txt"));
    let renamed = scratch.0.join(format!("{id}-renamed.txt"));
    let nested = scratch
        .0
        .join(format!("Nested {id}/Deeper/{id}-nested.txt"));
    let new_file = timed(std::fs::write(&new, "probe"), || shows(index, &new));
    let rename = timed(std::fs::rename(&new, &renamed), || {
        shows(index, &renamed) && !shows(index, &new)
    });
    let delete = timed(std::fs::remove_file(&renamed), || !shows(index, &renamed));
    let made = nested
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&nested, "probe"));
    let new_folder = timed(made, || shows(index, &nested));
    let folder_gone = timed(std::fs::remove_dir_all(&scratch.0), || {
        !shows(index, &scratch.0) && !shows(index, &nested)
    });
    vec![
        ("new file".to_owned(), new_file),
        ("rename".to_owned(), rename),
        ("delete".to_owned(), delete),
        ("new folder".to_owned(), new_folder),
        ("folder removed".to_owned(), folder_gone),
    ]
}

fn drift(home: &str, index: &names::Index) -> Option<probe::Drift> {
    let fresh = Names::build_withholding(home, &index.withheld());
    let found = index.with(|live| live.drift(&fresh))?;
    drop(fresh);
    if found.is_clear() {
        return Some(found);
    }
    std::thread::sleep(SECOND_LOOK);
    index.with(|live| found.confirmed(live))
}

fn cpu_time() -> Duration {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } != 0 {
        return Duration::ZERO;
    }
    let usage = unsafe { usage.assume_init() };
    let of = |time: libc::timeval| {
        Duration::from_secs(u64::try_from(time.tv_sec).unwrap_or(0))
            + Duration::from_micros(u64::try_from(time.tv_usec).unwrap_or(0))
    };
    of(usage.ru_utime) + of(usage.ru_stime)
}

fn idle() -> Idle {
    let before = cpu_time();
    let started = Instant::now();
    std::thread::sleep(probe::IDLE);
    Idle {
        cpu: cpu_time().saturating_sub(before),
        over: started.elapsed(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Home(PathBuf);

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_quick_files_check_of_a_small_home_passes_and_leaves_nothing_behind() {
        let folder =
            std::env::temp_dir().join(format!("raiden-probe-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let scratch = Home(folder);
        let home = scratch.0.join("home");
        for file in [
            "Code/raiden/README.md",
            "Code/raiden/test/plan.txt",
            "Pictures/screenshot one.png",
            "Música/canción.mp3",
            "Notes/project plan.md",
        ] {
            let path = home.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let state = scratch.0.join("state");
        std::fs::create_dir_all(&state).unwrap();
        let reads = raiden_core::reads::Watch::new(&home.canonicalize().unwrap());
        let measured = measure(home.to_str().unwrap(), &state, true);
        assert!(reads.reads() > 0);
        assert_eq!(
            reads.reads_that_may_download(),
            0,
            "the probe read the home where it could download iCloud files"
        );
        let outcome = probe::files(&measured);
        eprint!("{}", outcome.output);
        assert!(measured.idle.is_none());
        assert!(measured.searches.len() >= probe::SEARCHES);
        assert!(
            probe::freshness_line(&measured.changes).1,
            "{}",
            outcome.output
        );
        assert!(
            measured.drift.as_ref().is_some_and(probe::Drift::is_clear),
            "{}",
            outcome.output
        );
        let left: Vec<_> = std::fs::read_dir(&home)
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("Raiden probe")
            })
            .collect();
        assert!(left.is_empty(), "the scratch folder was left behind");
        let written: Vec<_> = std::fs::read_dir(&state).unwrap().flatten().collect();
        assert!(written.is_empty(), "the probe wrote into Raiden's state");
    }

    #[test]
    fn the_probe_starts_from_a_copy_of_the_saved_index_and_never_touches_it() {
        let folder = std::env::temp_dir().join(format!("raiden-probe-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let scratch = Home(folder);
        let state = scratch.0.join("state");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(state.join("names.idx"), "saved").unwrap();
        std::fs::write(state.join("names.swept"), "").unwrap();
        let swept_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        std::fs::File::options()
            .write(true)
            .open(state.join("names.swept"))
            .unwrap()
            .set_modified(swept_at)
            .unwrap();
        let copy = own_copy(&state).unwrap();
        assert_ne!(copy.0, state);
        assert_eq!(std::fs::read(copy.0.join("names.idx")).unwrap(), b"saved");
        assert_eq!(
            std::fs::metadata(copy.0.join("names.swept"))
                .unwrap()
                .modified()
                .unwrap(),
            swept_at
        );
        let gone = copy.0.clone();
        drop(copy);
        assert!(!gone.exists());
    }
}
