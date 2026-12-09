use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use raiden_core::names::Names;
use raiden_core::probe::Drift;
use raiden_core::reads;

use crate::names::{self, Index};

const READY_WITHIN: Duration = Duration::from_secs(180);
const SLOW_SEARCH: Duration = Duration::from_millis(50);
const HOST_HOME: &str = "RAIDEN_STRESS_HOST_HOME";
const HOST_STATE: &str = "RAIDEN_STRESS_HOST_STATE";
const HOST_READY: &str = "RAIDEN-STRESS-HOST-READY";
const WORKERS: usize = 8;

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let folder =
            std::env::temp_dir().join(format!("raiden-stress-{label}-{}", std::process::id()));
        if folder.exists() {
            opened_up(&folder);
            let _ = std::fs::remove_dir_all(&folder);
        }
        for part in ["home", "outside", "state"] {
            std::fs::create_dir_all(folder.join(part)).unwrap();
        }
        Self(folder.canonicalize().unwrap())
    }

    fn home(&self) -> String {
        self.0.join("home").to_str().unwrap().to_owned()
    }

    fn at(&self, relative: &str) -> PathBuf {
        self.0.join("home").join(relative)
    }

    fn outside(&self, relative: &str) -> PathBuf {
        self.0.join("outside").join(relative)
    }

    fn state(&self) -> PathBuf {
        self.0.join("state")
    }

    fn file(&self, relative: &str) -> PathBuf {
        let path = self.at(relative);
        touch(&path);
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        opened_up(&self.0);
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn opened_up(folder: &Path) {
    let _ = Command::new("/bin/chmod")
        .args(["-R", "u+rwx"])
        .arg(folder)
        .stderr(Stdio::null())
        .status();
}

fn touch(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    File::create(path).unwrap();
}

fn dated(path: &Path, at: SystemTime) {
    File::open(path).unwrap().set_modified(at).unwrap();
}

fn year(year: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs((year - 1970) * 365 * 24 * 60 * 60)
}

fn in_parallel(paths: &[PathBuf], work: impl Fn(&Path) + Sync) {
    let chunk = paths.len().div_ceil(WORKERS).max(1);
    std::thread::scope(|scope| {
        for part in paths.chunks(chunk) {
            let work = &work;
            scope.spawn(move || part.iter().for_each(|path| work(path)));
        }
    });
}

fn create_all(paths: &[PathBuf]) {
    let folders: BTreeSet<PathBuf> = paths
        .iter()
        .filter_map(|path| path.parent().map(Path::to_owned))
        .collect();
    let folders: Vec<PathBuf> = folders.into_iter().collect();
    in_parallel(&folders, |folder| std::fs::create_dir_all(folder).unwrap());
    in_parallel(paths, |path| {
        File::create(path).unwrap();
    });
}

fn remove_all(paths: &[PathBuf]) {
    in_parallel(paths, |path| std::fs::remove_file(path).unwrap());
}

fn tree(root: &Path, folders: usize, files: usize) -> Vec<PathBuf> {
    let paths: Vec<PathBuf> = (0..folders)
        .flat_map(|folder| {
            let deeper = if folder % 2 == 0 {
                format!("d{folder:03}/inner")
            } else {
                format!("d{folder:03}")
            };
            (0..files).map(move |file| {
                root.join(&deeper)
                    .join(format!("t{folder:03}-{file:03}.md"))
            })
        })
        .collect();
    create_all(&paths);
    paths
}

fn started(home: &str, state: &Path, withheld: Vec<PathBuf>) -> Arc<Index> {
    let index = names::start_withholding(home, state, withheld);
    ready(&index);
    index
}

fn ready(index: &Index) {
    let begun = Instant::now();
    while begun.elapsed() < READY_WITHIN {
        if index.with(|_| ()).is_some() && index.caught_up() {
            eprintln!("[stress] the index was ready in {:?}", begun.elapsed());
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the index was not ready after {READY_WITHIN:?}");
}

struct Settled {
    took: Duration,
    on: bool,
    drift: Drift,
    stale_blocked: Vec<String>,
    unseen_blocked: Vec<String>,
}

impl Settled {
    fn clear(&self) -> bool {
        self.on
            && self.drift.is_clear()
            && self.stale_blocked.is_empty()
            && self.unseen_blocked.is_empty()
    }
}

fn compared(index: &Index, home: &str) -> Option<Settled> {
    let fresh = Names::build_withholding(home, &index.withheld());
    let mut drift = index.with(|live| live.drift(&fresh))?;
    let live: BTreeSet<String> = index
        .with(|live| live.blocked().to_vec())?
        .into_iter()
        .collect();
    let disk: BTreeSet<String> = fresh.blocked().iter().cloned().collect();
    drift.extra.retain(|path| {
        !live
            .iter()
            .any(|folder| Path::new(path).starts_with(folder) && path != folder)
    });
    Some(Settled {
        took: Duration::ZERO,
        on: true,
        drift,
        stale_blocked: live.difference(&disk).cloned().collect(),
        unseen_blocked: disk.difference(&live).cloned().collect(),
    })
}

fn settle(index: &Index, home: &str, within: Duration) -> Settled {
    let begun = Instant::now();
    std::thread::sleep(Duration::from_secs(2));
    loop {
        let Some(mut found) = compared(index, home) else {
            return Settled {
                took: begun.elapsed(),
                on: false,
                drift: Drift {
                    missing: Vec::new(),
                    extra: Vec::new(),
                    entries: 0,
                    cleared: 0,
                },
                stale_blocked: Vec::new(),
                unseen_blocked: Vec::new(),
            };
        };
        found.took = begun.elapsed();
        if found.clear() || begun.elapsed() >= within {
            return found;
        }
        if found.took.as_secs() % 10 == 0 {
            eprintln!(
                "[stress]   still settling after {:.0} s: {} missing, {} extra",
                found.took.as_secs_f64(),
                found.drift.missing.len(),
                found.drift.extra.len()
            );
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn shown(paths: &[String]) -> String {
    let mut shown: Vec<&str> = paths.iter().take(6).map(String::as_str).collect();
    if paths.len() > 6 {
        shown.push("...");
    }
    format!("{shown:#?}")
}

fn by_folder(paths: &[String]) -> String {
    let mut counts: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for path in paths {
        *counts
            .entry(path.rsplit_once('/').map_or("", |(folder, _)| folder))
            .or_default() += 1;
    }
    let mut counts: Vec<(&str, usize)> = counts.into_iter().collect();
    counts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    counts
        .iter()
        .take(8)
        .map(|(folder, count)| {
            format!(
                "{count} in {}",
                folder.rsplit('/').take(3).collect::<Vec<_>>().join("<")
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn report(label: &str, settled: &Settled) -> String {
    format!(
        "[stress] {label}: on {}, settled {} in {:.1} s, {} entries, {} missing, {} extra, {} stale blocked, {} unseen blocked\n  missing by folder: {}\n  extra by folder: {}\n  missing: {}\n  extra: {}\n  stale blocked: {}\n  unseen blocked: {}",
        settled.on,
        settled.clear(),
        settled.took.as_secs_f64(),
        settled.drift.entries,
        settled.drift.missing.len(),
        settled.drift.extra.len(),
        settled.stale_blocked.len(),
        settled.unseen_blocked.len(),
        by_folder(&settled.drift.missing),
        by_folder(&settled.drift.extra),
        shown(&settled.drift.missing),
        shown(&settled.drift.extra),
        shown(&settled.stale_blocked),
        shown(&settled.unseen_blocked),
    )
}

fn check(label: &str, index: &Index, home: &str, within: Duration) {
    let settled = settle(index, home, within);
    let report = report(label, &settled);
    eprintln!("{report}");
    assert!(settled.on, "the index switched itself off\n{report}");
    assert!(settled.clear(), "{report}");
}

fn hits(index: &Index, query: &str) -> Vec<String> {
    index
        .search(query, 100)
        .map(|found| found.hits.into_iter().map(|hit| hit.path).collect())
        .unwrap_or_default()
}

#[derive(Debug, Default)]
struct Searched {
    count: usize,
    slow: usize,
    longest: Duration,
    longest_query: String,
    longest_wait: Duration,
    panics: usize,
    off: usize,
}

struct Searcher {
    stop: Arc<AtomicBool>,
    running: JoinHandle<Searched>,
}

impl Searcher {
    fn start(index: &Arc<Index>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let index = Arc::clone(index);
        let stopping = Arc::clone(&stop);
        let running = std::thread::spawn(move || {
            let queries = [
                "file", "f00", "txt", "b1 f2", "r-f", "item 7", "t050", "zzz-none", "cafe", "md",
                "inner", "new",
            ];
            let mut searched = Searched::default();
            let mut at = 0;
            while !stopping.load(Ordering::Relaxed) {
                let query = queries[at % queries.len()];
                at += 1;
                let waited = Instant::now();
                index.with(|_| ());
                searched.longest_wait = searched.longest_wait.max(waited.elapsed());
                let begun = Instant::now();
                let found = catch_unwind(AssertUnwindSafe(|| index.search(query, 50)));
                let took = begun.elapsed();
                searched.count += 1;
                match found {
                    Ok(Some(_)) => {}
                    Ok(None) => searched.off += 1,
                    Err(_) => searched.panics += 1,
                }
                if took > SLOW_SEARCH {
                    searched.slow += 1;
                }
                if took > searched.longest {
                    searched.longest = took;
                    query.clone_into(&mut searched.longest_query);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            searched
        });
        Self { stop, running }
    }

    fn finish(self) -> Searched {
        self.stop.store(true, Ordering::Relaxed);
        let searched = self.running.join().unwrap();
        eprintln!(
            "[stress] searches: {} run, {} over {SLOW_SEARCH:?}, longest {:?} for {:?}, longest wait for the index alone {:?}, {} panics, {} while off",
            searched.count,
            searched.slow,
            searched.longest,
            searched.longest_query,
            searched.longest_wait,
            searched.panics,
            searched.off
        );
        searched
    }
}

fn assert_quick(searched: &Searched) {
    assert_eq!(searched.panics, 0, "{searched:?}");
    assert_eq!(searched.off, 0, "{searched:?}");
    assert!(
        searched.longest <= SLOW_SEARCH && searched.longest_wait <= SLOW_SEARCH,
        "a search waited {:?}: {searched:?}",
        searched.longest
    );
}

struct Host(Child);

impl Host {
    fn start(home: &str, state: &Path) -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "stress::index_host_for_restarts",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(HOST_HOME, home)
            .env(HOST_STATE, state)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap());
        let ready = lines
            .lines()
            .any(|line| line.is_ok_and(|line| line.contains(HOST_READY)));
        let host = Self(child);
        if !ready {
            host.kill();
            panic!("the index host ended before it was ready");
        }
        host
    }

    fn kill(mut self) {
        let pid = libc::pid_t::try_from(self.0.id()).unwrap();
        unsafe { libc::kill(pid, libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "run by the restart scenarios in a child process"]
fn index_host_for_restarts() {
    let (Ok(home), Ok(state)) = (std::env::var(HOST_HOME), std::env::var(HOST_STATE)) else {
        return;
    };
    let state = PathBuf::from(state);
    let index = names::start(&home, &state);
    ready(&index);
    let begun = Instant::now();
    while !state.join("names.idx").exists() && begun.elapsed() < READY_WITHIN {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_secs(2));
    println!("{HOST_READY}");
    std::thread::sleep(Duration::from_secs(600));
}

fn left_in(state: &Path) -> Vec<String> {
    let mut left: Vec<String> = std::fs::read_dir(state)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    left
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_bursts_of_files_while_searching() {
    let scratch = Scratch::new("burst");
    scratch.file("Seed/seed.txt");
    let home = scratch.home();
    let index = started(&home, &scratch.state(), Vec::new());
    let searcher = Searcher::start(&index);
    let folders: Vec<PathBuf> = (0..2000)
        .map(|at| scratch.at(&format!("Burst/b{:02}/f{at:04}", at / 50)))
        .collect();
    let files: Vec<PathBuf> = folders
        .iter()
        .flat_map(|folder| (0..25).map(move |at| folder.join(format!("file-{at:02}.txt"))))
        .collect();
    let begun = Instant::now();
    create_all(&files);
    eprintln!(
        "[stress] {} files in {} folders made in {:?}",
        files.len(),
        folders.len(),
        begun.elapsed()
    );
    let doomed: Vec<PathBuf> = files.iter().step_by(2).cloned().collect();
    let begun = Instant::now();
    remove_all(&doomed);
    eprintln!(
        "[stress] {} files deleted in {:?}",
        doomed.len(),
        begun.elapsed()
    );
    let renamed: Vec<PathBuf> = folders.iter().step_by(4).cloned().collect();
    let begun = Instant::now();
    in_parallel(&renamed, |folder| {
        let name = folder.file_name().unwrap().to_str().unwrap();
        std::fs::rename(folder, folder.with_file_name(format!("r-{name}"))).unwrap();
    });
    eprintln!(
        "[stress] {} folders renamed in {:?}",
        renamed.len(),
        begun.elapsed()
    );
    let settled = settle(&index, &home, Duration::from_secs(120));
    let searched = searcher.finish();
    let report = report("bursts", &settled);
    eprintln!("{report}");
    assert!(settled.clear(), "{report}");
    assert_quick(&searched);
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_a_huge_folder_and_a_compaction_never_hold_searches_up() {
    let scratch = Scratch::new("huge");
    let huge: Vec<PathBuf> = (0..150_000)
        .map(|at| scratch.at(&format!("Huge/item {at:06}.dat")))
        .collect();
    let begun = Instant::now();
    create_all(&huge);
    tree(&scratch.at("Other"), 50, 20);
    eprintln!(
        "[stress] {} files in one folder made in {:?}",
        huge.len(),
        begun.elapsed()
    );
    let home = scratch.home();
    let index = started(&home, &scratch.state(), Vec::new());
    let searcher = Searcher::start(&index);
    for at in 0..20 {
        touch(&scratch.at(&format!("Huge/new {at}.dat")));
        std::thread::sleep(Duration::from_millis(150));
    }
    let doomed: Vec<PathBuf> = huge.iter().take(110_000).cloned().collect();
    let begun = Instant::now();
    remove_all(&doomed);
    eprintln!(
        "[stress] {} files deleted in {:?}",
        doomed.len(),
        begun.elapsed()
    );
    let settled = settle(&index, &home, Duration::from_secs(120));
    let searched = searcher.finish();
    let report = report("huge folder", &settled);
    eprintln!("{report}");
    assert!(settled.clear(), "{report}");
    assert_quick(&searched);
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_deep_moves_in_out_and_between_watched_folders() {
    let scratch = Scratch::new("moves");
    scratch.file("A/a.txt");
    scratch.file("B/b.txt");
    tree(&scratch.at("X"), 20, 10);
    tree(&scratch.at("Y"), 15, 12);
    let outside = scratch.outside("Tree");
    let begun = Instant::now();
    tree(&outside, 100, 99);
    eprintln!(
        "[stress] a tree of about 10,000 entries made in {:?}",
        begun.elapsed()
    );
    let home = scratch.home();
    let index = started(&home, &scratch.state(), Vec::new());
    let searcher = Searcher::start(&index);
    let in_a = scratch.at("A/Tree");
    let in_b = scratch.at("B/Tree");
    std::fs::rename(&outside, &in_a).unwrap();
    check("tree moved in", &index, &home, Duration::from_secs(60));
    std::fs::rename(&in_a, &outside).unwrap();
    check("tree moved out", &index, &home, Duration::from_secs(60));
    std::fs::rename(&outside, &in_a).unwrap();
    std::fs::rename(&in_a, &in_b).unwrap();
    check(
        "tree moved in, then from A to B",
        &index,
        &home,
        Duration::from_secs(60),
    );
    std::fs::rename(&in_b, &in_a).unwrap();
    check(
        "tree moved from B to A",
        &index,
        &home,
        Duration::from_secs(60),
    );
    let (x, y, swap) = (scratch.at("X"), scratch.at("Y"), scratch.at("swap-tmp"));
    std::fs::rename(&x, &swap).unwrap();
    std::fs::rename(&y, &x).unwrap();
    std::fs::rename(&swap, &y).unwrap();
    check(
        "X and Y swapped through a temporary name",
        &index,
        &home,
        Duration::from_secs(60),
    );
    let searched = searcher.finish();
    assert_quick(&searched);
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_a_folder_moved_out_changed_and_moved_back_quickly() {
    let scratch = Scratch::new("out-and-back");
    scratch.file("A/a.txt");
    tree(&scratch.at("A/Quick"), 10, 5);
    let home = scratch.home();
    let index = started(&home, &scratch.state(), Vec::new());
    let inside = scratch.at("A/Quick");
    let away = scratch.outside("Quick");
    std::fs::rename(&inside, &away).unwrap();
    touch(&away.join("d001/added-while-away.txt"));
    touch(&away.join("Brand new folder/added-folder-while-away.txt"));
    std::fs::remove_file(away.join("d003/t003-000.md")).unwrap();
    std::fs::rename(&away, &inside).unwrap();
    check(
        "moved out, changed and moved back within a second",
        &index,
        &home,
        Duration::from_secs(60),
    );
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_case_only_and_unicode_renames() {
    let scratch = Scratch::new("unicode");
    scratch.file("Notes/inner.txt");
    scratch.file("Notes/Deeper/deep-note.txt");
    scratch.file("Uni/caf\u{e9}.txt");
    scratch.file("Uni/R\u{e9}sum\u{e9}/cv.txt");
    scratch.file("Uni/plain.txt");
    let home = scratch.home();
    let index = started(&home, &scratch.state(), Vec::new());
    std::fs::rename(scratch.at("Notes"), scratch.at("notes")).unwrap();
    check(
        "Notes renamed to notes",
        &index,
        &home,
        Duration::from_secs(30),
    );
    assert_eq!(
        hits(&index, "deep-note"),
        [format!("{home}/notes/Deeper/deep-note.txt")]
    );
    touch(&scratch.at("Notes/Deeper/written-through-the-old-case.txt"));
    check(
        "a file written through the old case",
        &index,
        &home,
        Duration::from_secs(30),
    );
    std::fs::rename(
        scratch.at("Uni/caf\u{e9}.txt"),
        scratch.at("Uni/cafe\u{301}.txt"),
    )
    .unwrap();
    std::fs::rename(
        scratch.at("Uni/R\u{e9}sum\u{e9}"),
        scratch.at("Uni/Re\u{301}sume\u{301}"),
    )
    .unwrap();
    check(
        "composed names renamed to decomposed ones",
        &index,
        &home,
        Duration::from_secs(30),
    );
    touch(&scratch.at("Uni/R\u{e9}sum\u{e9}/through-composed.txt"));
    check(
        "a file written through the composed spelling",
        &index,
        &home,
        Duration::from_secs(30),
    );
    assert_eq!(hits(&index, "cafe").len(), 1, "{:?}", hits(&index, "cafe"));
    let long_ascii = format!("{}.txt", "a".repeat(251));
    let long_accented = format!("{}.txt", "\u{e9}".repeat(125));
    let odd = [
        "Odd/\u{1f4c1} Folder \u{1f680}/\u{1f389}.txt".to_owned(),
        format!("Odd/{long_ascii}"),
        format!("Odd/{long_accented}"),
        "Odd/line\nbreak.txt".to_owned(),
        "Odd/tab\tname.txt".to_owned(),
        "Odd/trailing space ".to_owned(),
        "Odd/:colon:.txt".to_owned(),
        "Odd/back\\slash.txt".to_owned(),
        "Odd/\u{1f469}\u{200d}\u{1f469}\u{200d}\u{1f467} family.txt".to_owned(),
        "Odd/\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}.txt".to_owned(),
        "Odd/\u{130}stanbul.txt".to_owned(),
        "Odd/Stra\u{df}e.txt".to_owned(),
        "Odd/\u{fb01}le.txt".to_owned(),
        "Odd/zero\u{200b}width.txt".to_owned(),
        "Odd/\u{301}starts-with-a-mark.txt".to_owned(),
    ];
    for name in &odd {
        touch(&scratch.at(name));
    }
    check("odd names", &index, &home, Duration::from_secs(30));
    for (query, wanted) in [
        ("\u{1f389}", 1),
        ("line", 1),
        ("istanbul", 1),
        ("family", 1),
    ] {
        assert_eq!(
            hits(&index, query).len(),
            wanted,
            "{query:?}: {:?}",
            hits(&index, query)
        );
    }
    std::fs::rename(scratch.at("Odd"), scratch.at("odd")).unwrap();
    std::fs::rename(
        scratch.at(&format!("odd/{long_ascii}")),
        scratch.at(&format!(
            "odd/{}",
            long_ascii.to_uppercase().replace(".TXT", ".txt")
        )),
    )
    .unwrap();
    check(
        "odd names after case-only renames",
        &index,
        &home,
        Duration::from_secs(30),
    );
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_killed_mid_burst_changed_while_down_and_restarted() {
    let scratch = Scratch::new("restart");
    let base: Vec<PathBuf> = (0..2000)
        .map(|at| scratch.at(&format!("Base/g{:02}/base-{at:04}.txt", at / 100)))
        .collect();
    create_all(&base);
    let home = scratch.home();
    let state = scratch.state();
    let host = Host::start(&home, &state);
    let burst: Vec<PathBuf> = (0..30_000)
        .map(|at| scratch.at(&format!("Burst/h{:03}/burst-{at:05}.txt", at / 100)))
        .collect();
    let (first, rest) = burst.split_at(10_000);
    create_all(first);
    host.kill();
    eprintln!(
        "[stress] the index host was killed after {} files",
        first.len()
    );
    create_all(rest);
    remove_all(&base.iter().step_by(2).cloned().collect::<Vec<_>>());
    for at in 0..10 {
        std::fs::rename(
            scratch.at(&format!("Base/g{at:02}")),
            scratch.at(&format!("Base/moved-g{at:02}")),
        )
        .unwrap();
    }
    std::fs::remove_dir_all(scratch.at("Burst/h000")).unwrap();
    eprintln!("[stress] left in the state folder: {:?}", left_in(&state));
    std::thread::sleep(Duration::from_secs(2));
    let index = started(&home, &state, Vec::new());
    eprintln!(
        "[stress] restarted, rebuilt instead of read: {}",
        index.built()
    );
    check(
        "restarted after a kill mid-burst",
        &index,
        &home,
        Duration::from_secs(120),
    );
    assert!(!index.built(), "the saved index was thrown away");
}

#[derive(Debug, Clone, Copy)]
enum Damage {
    Truncated,
    HeaderOnly,
    Garbage,
    Empty,
    Folder,
    Unreadable,
}

fn damaged(saved: &Path, damage: Damage) {
    let bytes = std::fs::read(saved).unwrap();
    match damage {
        Damage::Truncated => std::fs::write(saved, &bytes[..bytes.len() / 2]).unwrap(),
        Damage::HeaderOnly => std::fs::write(saved, &bytes[..12]).unwrap(),
        Damage::Garbage => {
            let mut noise = bytes.clone();
            for (at, byte) in noise.iter_mut().enumerate().skip(40) {
                *byte = byte
                    .wrapping_mul(31)
                    .wrapping_add(u8::try_from(at % 251).unwrap());
            }
            std::fs::write(saved, noise).unwrap();
        }
        Damage::Empty => std::fs::write(saved, b"").unwrap(),
        Damage::Folder => {
            std::fs::remove_file(saved).unwrap();
            std::fs::create_dir_all(saved.join("inside")).unwrap();
        }
        Damage::Unreadable => {
            std::fs::set_permissions(saved, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
    }
}

fn saved_once(scratch: &Scratch) -> Vec<u8> {
    let host = Host::start(&scratch.home(), &scratch.state());
    host.kill();
    std::fs::read(scratch.state().join("names.idx")).unwrap()
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_a_damaged_saved_index_is_rebuilt_and_saved_again() {
    let scratch = Scratch::new("damaged");
    tree(&scratch.at("Code"), 30, 20);
    scratch.file("Notes/kept.txt");
    let good = saved_once(&scratch);
    let mut failures = Vec::new();
    for damage in [
        Damage::Truncated,
        Damage::HeaderOnly,
        Damage::Garbage,
        Damage::Empty,
        Damage::Folder,
        Damage::Unreadable,
    ] {
        let state = scratch.0.join(format!("state-{damage:?}"));
        std::fs::create_dir_all(&state).unwrap();
        let saved = state.join("names.idx");
        std::fs::write(&saved, &good).unwrap();
        damaged(&saved, damage);
        let index = started(&scratch.home(), &state, Vec::new());
        let settled = settle(&index, &scratch.home(), Duration::from_secs(30));
        eprintln!("{}", report(&format!("{damage:?}"), &settled));
        let readable = Names::read(BufReader::new(
            File::open(&saved).unwrap_or_else(|_| File::open("/dev/null").unwrap()),
        ))
        .is_ok();
        eprintln!(
            "[stress] {damage:?}: rebuilt {}, a readable index saved again {readable}, left {:?}",
            index.built(),
            left_in(&state)
        );
        if !settled.clear() || !index.built() {
            failures.push(format!("{damage:?}: the index did not recover"));
        }
        if !readable {
            failures.push(format!("{damage:?}: no good index was saved in its place"));
        }
        opened_up(&state);
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_a_save_left_unfinished_by_a_killed_process_is_cleared_away() {
    let scratch = Scratch::new("unfinished");
    scratch.file("Notes/kept.txt");
    let state = scratch.state();
    let stale = state.join("names.writing.99999");
    std::fs::write(&stale, vec![7_u8; 4 * 1024 * 1024]).unwrap();
    let index = started(&scratch.home(), &state, Vec::new());
    check(
        "a stale unfinished save",
        &index,
        &scratch.home(),
        Duration::from_secs(30),
    );
    let left = left_in(&state);
    eprintln!("[stress] left in the state folder: {left:?}");
    assert!(
        !stale.exists(),
        "a 4 MB unfinished save from another process stays forever: {left:?}"
    );
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_a_saved_index_with_a_damaged_name_is_corrected() {
    let scratch = Scratch::new("bitrot");
    scratch.file("Archive/2019/original-report.txt");
    scratch.file("Notes/kept.txt");
    let long_ago = year(2019);
    dated(&scratch.at("Archive/2019"), long_ago);
    dated(&scratch.at("Archive"), long_ago);
    let good = saved_once(&scratch);
    let at = good
        .windows(b"original-report".len())
        .position(|window| window == b"original-report")
        .unwrap();
    let mut rotten = good;
    rotten[at] = b'0';
    std::fs::write(scratch.state().join("names.idx"), rotten).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let index = started(&scratch.home(), &scratch.state(), Vec::new());
    eprintln!("[stress] rebuilt instead of read: {}", index.built());
    check(
        "a saved index with one damaged name",
        &index,
        &scratch.home(),
        Duration::from_secs(30),
    );
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_links_in_loops_out_of_home_and_into_a_withheld_folder() {
    use std::os::unix::fs::symlink;
    let scratch = Scratch::new("links");
    let home = scratch.home();
    scratch.file("Documents/Inner/secret-in-documents.txt");
    scratch.file("Code/app/main.rs");
    scratch.file("Code/proj/readme.md");
    scratch.file("Loop/a/b/c.txt");
    for at in 0..1000 {
        touch(&scratch.outside(&format!("Far/far-{at:04}.txt")));
    }
    let documents = scratch.at("Documents");
    symlink(scratch.at("Loop"), scratch.at("Loop/self")).unwrap();
    symlink("..", scratch.at("Loop/up")).unwrap();
    symlink("../../../Loop", scratch.at("Loop/a/b/round")).unwrap();
    symlink(scratch.outside("Far"), scratch.at("Far link")).unwrap();
    symlink("/", scratch.at("Root link")).unwrap();
    symlink(&documents, scratch.at("Docs link")).unwrap();
    symlink(documents.join("Inner"), scratch.at("Code/inner link")).unwrap();
    symlink(scratch.at("nowhere"), scratch.at("Dangling")).unwrap();
    let watched = reads::Watch::new(&documents);
    let index = started(&home, &scratch.state(), vec![documents.clone()]);
    let searcher = Searcher::start(&index);
    symlink("../app", scratch.at("Code/app/again")).unwrap();
    std::fs::remove_dir_all(scratch.at("Code/proj")).unwrap();
    symlink(&documents, scratch.at("Code/proj")).unwrap();
    touch(&scratch.at("Code/proj-sibling.txt"));
    touch(&documents.join("Inner/written-later-secret.txt"));
    touch(&scratch.outside("Far/far-new.txt"));
    std::fs::remove_file(scratch.at("Loop/self")).unwrap();
    std::fs::create_dir(scratch.at("Loop/self")).unwrap();
    symlink(scratch.at("Loop/self"), scratch.at("Loop/self/inside")).unwrap();
    check("links", &index, &home, Duration::from_secs(60));
    let searched = searcher.finish();
    assert_quick(&searched);
    assert!(
        hits(&index, "secret").is_empty(),
        "{:?}",
        hits(&index, "secret")
    );
    assert!(
        hits(&index, "far-0").is_empty(),
        "{:?}",
        hits(&index, "far-0")
    );
    assert_eq!(watched.reads(), 0, "something inside Documents was read");
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_a_withheld_folder_renamed_in_another_case_stays_unread() {
    let scratch = Scratch::new("withheld-case");
    let home = scratch.home();
    scratch.file("Documents/Taxes/secret-return.pdf");
    scratch.file("Code/kept.txt");
    let documents = scratch.at("Documents");
    let watched = [
        reads::Watch::new(&documents),
        reads::Watch::new(&scratch.at("documents")),
        reads::Watch::new(&scratch.at("DOCUMENTS")),
    ];
    let index = started(&home, &scratch.state(), vec![documents.clone()]);
    std::fs::rename(&documents, scratch.at("documents")).unwrap();
    touch(&scratch.at("Code/after.txt"));
    let begun = Instant::now();
    while hits(&index, "after.txt").is_empty() && begun.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_secs(3));
    let read: usize = watched.iter().map(reads::Watch::reads).sum();
    let found = hits(&index, "secret");
    eprintln!("[stress] reads inside the withheld folder: {read}, secret hits {found:?}");
    assert!(
        found.is_empty(),
        "names inside the withheld folder are searchable: {found:?}"
    );
    assert_eq!(
        read, 0,
        "the withheld folder was read once renamed to another case"
    );
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_permission_flips_and_folders_swapped_for_files() {
    let scratch = Scratch::new("permissions");
    for name in ["a", "b", "c", "d", "e"] {
        scratch.file(&format!("Perm/Locked/locked-{name}.txt"));
    }
    scratch.file("Perm/Locked/Sub/locked-sub.txt");
    scratch.file("Perm/Open/open.txt");
    scratch.file("Swap/X/x-inside.txt");
    scratch.file("Busy/start.txt");
    let home = scratch.home();
    let index = started(&home, &scratch.state(), Vec::new());
    let searcher = Searcher::start(&index);
    let mode = |path: &Path, mode: u32| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let locked = scratch.at("Perm/Locked");
    mode(&locked, 0o000);
    let settled = settle(&index, &home, Duration::from_secs(10));
    eprintln!(
        "{}",
        report("a folder locked (reported, not checked)", &settled)
    );
    mode(&locked, 0o755);
    check(
        "the folder opened again",
        &index,
        &home,
        Duration::from_secs(30),
    );
    mode(&scratch.at("Perm"), 0o000);
    std::thread::sleep(Duration::from_secs(2));
    mode(&scratch.at("Perm"), 0o755);
    touch(&scratch.at("Perm/Open/after-unlock.txt"));
    check(
        "the parent locked and opened",
        &index,
        &home,
        Duration::from_secs(30),
    );
    std::fs::remove_dir_all(scratch.at("Swap/X")).unwrap();
    std::fs::write(scratch.at("Swap/X"), "now a file").unwrap();
    check(
        "a folder replaced by a file",
        &index,
        &home,
        Duration::from_secs(30),
    );
    std::fs::remove_file(scratch.at("Swap/X")).unwrap();
    scratch.file("Swap/X/back-inside.txt");
    check(
        "the file replaced by a folder again",
        &index,
        &home,
        Duration::from_secs(30),
    );
    let busy = scratch.at("Busy");
    let stop = Arc::new(AtomicBool::new(false));
    let writer = {
        let busy = busy.clone();
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            let mut at = 0;
            while !stop.load(Ordering::Relaxed) {
                let _ = File::create(busy.join(format!("busy-{at:05}.txt")));
                at += 1;
                std::thread::sleep(Duration::from_millis(2));
            }
        })
    };
    for flip in 0..20 {
        mode(&busy, if flip % 2 == 0 { 0o000 } else { 0o755 });
        std::thread::sleep(Duration::from_millis(300));
    }
    mode(&busy, 0o755);
    stop.store(true, Ordering::Relaxed);
    writer.join().unwrap();
    check(
        "permissions flipped while files were written",
        &index,
        &home,
        Duration::from_secs(40),
    );
    let searched = searcher.finish();
    assert_quick(&searched);
}

fn swept_at(state: &Path) -> Option<SystemTime> {
    std::fs::metadata(state.join("names.swept"))
        .and_then(|found| found.modified())
        .ok()
}

fn held_up(index: &Arc<Index>, for_how_long: Duration) -> JoinHandle<()> {
    let index = Arc::clone(index);
    let (holding, held) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        index.with(|_| {
            let _ = holding.send(());
            std::thread::sleep(for_how_long);
        });
    });
    held.recv().unwrap();
    holder
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_lost_track_storms_and_the_thirty_second_catch_up_limit() {
    let scratch = Scratch::new("storm");
    scratch.file("Calm/calm.txt");
    let home = scratch.home();
    let state = scratch.state();
    let index = started(&home, &state, Vec::new());
    let before = swept_at(&state);
    let holder = held_up(&index, Duration::from_secs(20));
    let storm: Vec<PathBuf> = (0..150_000)
        .map(|at| {
            scratch.at(&format!(
                "Storm/s{:02}/t{:04}/storm-{at:06}.txt",
                at / 10_000,
                at / 100
            ))
        })
        .collect();
    let begun = Instant::now();
    create_all(&storm);
    eprintln!(
        "[stress] {} files made in {:?} while the watcher was held up",
        storm.len(),
        begun.elapsed()
    );
    holder.join().unwrap();
    let second = held_up(&index, Duration::from_secs(10));
    let more: Vec<PathBuf> = (0..50_000)
        .map(|at| scratch.at(&format!("Storm2/u{:03}/storm2-{at:05}.txt", at / 100)))
        .collect();
    create_all(&more);
    remove_all(&storm.iter().step_by(3).cloned().collect::<Vec<_>>());
    second.join().unwrap();
    let settled = settle(&index, &home, Duration::from_secs(90));
    let lost = swept_at(&state)
        .zip(before)
        .is_some_and(|(after, before)| after < before);
    eprintln!(
        "[stress] FSEvents reported lost track, so the full read was brought forward: {lost}"
    );
    let report = report("after two storms", &settled);
    eprintln!("{report}");
    assert!(settled.clear(), "{report}");
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_folders_with_old_dates_changed_while_events_were_lost() {
    let scratch = Scratch::new("storm-dates");
    tree(&scratch.at("Restored"), 40, 5);
    let home = scratch.home();
    let state = scratch.state();
    let index = started(&home, &state, Vec::new());
    let before = swept_at(&state);
    let holder = held_up(&index, Duration::from_secs(15));
    let filler: Vec<PathBuf> = (0..100_000)
        .map(|at| scratch.at(&format!("Filler/f{:04}/filler-{at:06}.txt", at / 100)))
        .collect();
    create_all(&filler);
    let mut restored = Vec::new();
    for at in (0..40).step_by(3) {
        let folder = if at % 2 == 0 {
            scratch.at(&format!("Restored/d{at:03}/inner"))
        } else {
            scratch.at(&format!("Restored/d{at:03}"))
        };
        let file = folder.join(format!("restored-late-{at:03}.txt"));
        touch(&file);
        dated(&folder, year(1995));
        restored.push(file);
    }
    holder.join().unwrap();
    let settled = settle(&index, &home, Duration::from_secs(60));
    let lost = swept_at(&state)
        .zip(before)
        .is_some_and(|(after, before)| after < before);
    eprintln!("[stress] FSEvents reported lost track: {lost}");
    let unseen: Vec<&PathBuf> = restored
        .iter()
        .filter(|file| !index.with(|names| names.tracks(file)).unwrap_or_default())
        .collect();
    let report = report("old-dated folders changed while events were lost", &settled);
    eprintln!("{report}");
    eprintln!(
        "[stress] {} of {} files added under old-dated folders are missing",
        unseen.len(),
        restored.len()
    );
    assert!(settled.clear(), "{report}");
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_dates_in_the_future_in_1970_and_restored_with_old_dates() {
    let scratch = Scratch::new("clock");
    scratch.file("Code/app/src/main.rs");
    scratch.file("Code/app/docs/old.md");
    let home = scratch.home();
    let index = started(&home, &scratch.state(), Vec::new());
    let future = scratch.file("Clock/Future/from-2100.txt");
    dated(&future, year(2100));
    dated(future.parent().unwrap(), year(2100));
    let past = scratch.file("Clock/Past/from-1970.txt");
    dated(&past, SystemTime::UNIX_EPOCH + Duration::from_secs(1));
    dated(
        past.parent().unwrap(),
        SystemTime::UNIX_EPOCH + Duration::from_secs(1),
    );
    check(
        "future and 1970 dates",
        &index,
        &home,
        Duration::from_secs(30),
    );
    let backup = scratch.outside("Backup");
    let restored = tree(&backup, 30, 10);
    for path in restored.iter().rev() {
        dated(path.parent().unwrap(), year(2001));
    }
    dated(&backup, year(2001));
    let status = Command::new("/usr/bin/ditto")
        .arg(&backup)
        .arg(scratch.at("Code/app/Restored"))
        .status()
        .unwrap();
    assert!(status.success());
    check(
        "a tree restored with ditto keeping 2001 dates",
        &index,
        &home,
        Duration::from_secs(40),
    );
    let archive = scratch.outside("docs.tar");
    touch(&scratch.outside("Docs/docs/from-the-archive.md"));
    dated(&scratch.outside("Docs/docs"), year(2001));
    let status = Command::new("/usr/bin/tar")
        .arg("-cf")
        .arg(&archive)
        .arg("-C")
        .arg(scratch.outside("Docs"))
        .arg("docs")
        .status()
        .unwrap();
    assert!(status.success());
    let status = Command::new("/usr/bin/tar")
        .arg("-xf")
        .arg(&archive)
        .arg("-C")
        .arg(scratch.at("Code/app"))
        .status()
        .unwrap();
    assert!(status.success());
    check(
        "an archive unpacked over a known folder with an old date",
        &index,
        &home,
        Duration::from_secs(40),
    );
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_old_dated_restores_while_closed_are_seen_after_a_restart() {
    let scratch = Scratch::new("clock-restart");
    scratch.file("Code/app/src/main.rs");
    scratch.file("Code/app/docs/old.md");
    let home = scratch.home();
    let long_ago = year(2001);
    for folder in ["Code/app/src", "Code/app/docs", "Code/app", "Code"] {
        dated(&scratch.at(folder), long_ago);
    }
    let host = Host::start(&home, &scratch.state());
    host.kill();
    touch(&scratch.at("Code/app/docs/restored-while-closed.md"));
    dated(&scratch.at("Code/app/docs"), long_ago);
    let backup = scratch.outside("Backup");
    tree(&backup, 10, 10);
    dated(&backup, long_ago);
    let status = Command::new("/usr/bin/ditto")
        .arg(&backup)
        .arg(scratch.at("Code/app/src/Restored"))
        .status()
        .unwrap();
    assert!(status.success());
    dated(&scratch.at("Code/app/src"), long_ago);
    std::thread::sleep(Duration::from_secs(2));
    let index = started(&home, &scratch.state(), Vec::new());
    eprintln!("[stress] rebuilt instead of read: {}", index.built());
    check(
        "old-dated restores made while closed",
        &index,
        &home,
        Duration::from_secs(40),
    );
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_icloud_drive_that_appears_after_launch() {
    let scratch = Scratch::new("late-drive");
    scratch.file("Code/kept.txt");
    let home = scratch.home();
    let index = started(&home, &scratch.state(), Vec::new());
    let drive = raiden_core::files::icloud_drive(&home);
    let drive = Path::new(&drive);
    for at in 0..200 {
        touch(&drive.join(format!("Work/w{:02}/drive-{at:03}.key", at / 20)));
    }
    check(
        "iCloud Drive made after launch",
        &index,
        &home,
        Duration::from_secs(60),
    );
    std::fs::remove_dir_all(drive.join("Work/w03")).unwrap();
    check(
        "a folder deleted inside the late iCloud Drive",
        &index,
        &home,
        Duration::from_secs(60),
    );
}

#[test]
#[ignore = "stress scenario: minutes of disk churn"]
fn stress_folders_nested_past_the_longest_path() {
    let scratch = Scratch::new("deep");
    let home = scratch.home();
    scratch.file("Deep/top.txt");
    let index = started(&home, &scratch.state(), Vec::new());
    let base = std::ffi::CString::new(scratch.at("Deep").to_str().unwrap()).unwrap();
    let name = c"n";
    let file = c"deep-file.txt";
    unsafe {
        let mut folder = libc::open(base.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY);
        assert!(folder >= 0);
        for _ in 0..700 {
            assert_eq!(libc::mkdirat(folder, name.as_ptr(), 0o755), 0);
            let next = libc::openat(folder, name.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY);
            assert!(next >= 0);
            libc::close(folder);
            folder = next;
        }
        let made = libc::openat(folder, file.as_ptr(), libc::O_CREAT | libc::O_WRONLY, 0o644);
        assert!(made >= 0);
        libc::close(made);
        libc::close(folder);
    }
    check(
        "folders nested 700 deep",
        &index,
        &home,
        Duration::from_secs(60),
    );
}
