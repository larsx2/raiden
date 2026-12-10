use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use core_foundation::ConcreteCFType;
use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::date::CFDate;
use core_foundation::runloop::{CFRunLoopRunInMode, kCFRunLoopDefaultMode, kCFRunLoopRunFinished};
use core_foundation::string::{CFString, CFStringRef};
use raiden_core::files::{self, FileRow, Found, Picks, Shape};
use tauri::State;
use tokio::sync::oneshot;

use crate::names::Index;
use raiden_core::names::Hit;
use raiden_core::protected;

type MDQueryRef = *const c_void;

const SYNCHRONOUS: usize = 1;
const LONGEST: Duration = Duration::from_secs(2);
const SEED_LONGEST: Duration = Duration::from_secs(5);
const SLICE: f64 = 0.01;
const REMEMBERED: usize = 400;
const LAST_USED_QUERY: &str = "kMDItemLastUsedDate == *";
const MOST_LAST_USED: usize = 1_000_000;
const FIRST_ANSWER_READS_UNTIL: Duration = Duration::from_millis(3);

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn MDQueryCreate(
        allocator: *const c_void,
        query: CFStringRef,
        values: CFArrayRef,
        sorting: CFArrayRef,
    ) -> MDQueryRef;
    fn MDQuerySetSearchScope(query: MDQueryRef, folders: CFArrayRef, options: u32);
    fn MDQuerySetMaxCount(query: MDQueryRef, most: isize);
    fn MDQueryExecute(query: MDQueryRef, options: usize) -> u8;
    fn MDQueryStop(query: MDQueryRef);
    fn MDQueryIsGatheringComplete(query: MDQueryRef) -> u8;
    fn MDQueryGetResultCount(query: MDQueryRef) -> isize;
    fn MDQueryGetAttributeValueOfResultAtIndex(
        query: MDQueryRef,
        name: CFStringRef,
        index: isize,
    ) -> CFTypeRef;
    fn MDQueryGetResultAtIndex(query: MDQueryRef, index: isize) -> *const c_void;
    fn MDItemCopyAttribute(item: *const c_void, name: CFStringRef) -> CFTypeRef;
    static kMDItemPath: CFStringRef;
    static kMDItemLastUsedDate: CFStringRef;
    static kMDItemContentType: CFStringRef;
}

struct Query(CFType);

impl Query {
    fn new(text: &str, folders: &[String], most: usize, values: &[CFStringRef]) -> Option<Self> {
        let text = CFString::new(text);
        let names: Vec<CFString> = values
            .iter()
            .map(|name| unsafe { CFString::wrap_under_get_rule(*name) })
            .collect();
        let names = CFArray::from_CFTypes(&names);
        let made = unsafe {
            MDQueryCreate(
                std::ptr::null(),
                text.as_concrete_TypeRef(),
                names.as_concrete_TypeRef(),
                std::ptr::null(),
            )
        };
        if made.is_null() {
            return None;
        }
        let query = Self(unsafe { CFType::wrap_under_create_rule(made) });
        let folders: Vec<CFString> = folders.iter().map(|folder| CFString::new(folder)).collect();
        let scope = CFArray::from_CFTypes(&folders);
        unsafe {
            MDQuerySetSearchScope(query.raw(), scope.as_concrete_TypeRef(), 0);
            MDQuerySetMaxCount(query.raw(), isize::try_from(most).unwrap_or(isize::MAX));
        }
        Some(query)
    }

    fn raw(&self) -> MDQueryRef {
        self.0.as_CFTypeRef()
    }

    fn start(&self, options: usize) -> bool {
        unsafe { MDQueryExecute(self.raw(), options) != 0 }
    }

    fn gathered(&self) -> bool {
        unsafe { MDQueryIsGatheringComplete(self.raw()) != 0 }
    }

    fn count(&self) -> isize {
        unsafe { MDQueryGetResultCount(self.raw()) }
    }

    fn value(&self, name: CFStringRef, index: isize) -> CFTypeRef {
        unsafe { MDQueryGetAttributeValueOfResultAtIndex(self.raw(), name, index) }
    }

    fn typed<T: ConcreteCFType>(&self, name: CFStringRef, index: isize) -> Option<T> {
        let value = self.value(name, index);
        if value.is_null() {
            return None;
        }
        unsafe { CFType::wrap_under_get_rule(value) }.downcast_into::<T>()
    }

    fn path(&self, index: isize) -> Option<CFString> {
        let item = unsafe { MDQueryGetResultAtIndex(self.raw(), index) };
        if item.is_null() {
            return None;
        }
        let path = unsafe { MDItemCopyAttribute(item, kMDItemPath) };
        if path.is_null() {
            return None;
        }
        unsafe { CFType::wrap_under_create_rule(path) }.downcast_into::<CFString>()
    }

    fn found(&self) -> Vec<Found> {
        (0..self.count())
            .filter_map(|index| {
                let path = self.path(index)?;
                let used_at = self
                    .typed::<CFDate>(unsafe { kMDItemLastUsedDate }, index)
                    .map(|used| used.abs_time());
                let kind = self
                    .typed::<CFString>(unsafe { kMDItemContentType }, index)
                    .map(|kind| kind.to_string());
                Some(Found {
                    path: path.to_string(),
                    used_at,
                    kind,
                })
            })
            .collect()
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        unsafe { MDQueryStop(self.raw()) };
    }
}

static INDEX_CHECKED: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
const INDEX_KEPT: Duration = Duration::from_secs(60);

fn index_on_now() -> bool {
    Query::new(
        "kMDItemContentTypeTree == \"public.folder\"",
        &[home()],
        1,
        &[],
    )
    .is_some_and(|query| query.start(SYNCHRONOUS) && query.count() > 0)
}

pub fn last_used_dates(folders: &[String]) -> Option<Vec<(String, f64)>> {
    let values = unsafe { [kMDItemLastUsedDate] };
    let query = Query::new(LAST_USED_QUERY, folders, MOST_LAST_USED, &values)?;
    if !query.start(0) {
        return None;
    }
    wait_for(&query, SEED_LONGEST, || None);
    if !query.gathered() {
        return None;
    }
    Some(
        query
            .found()
            .into_iter()
            .filter_map(|found| Some((found.path, found.used_at?)))
            .collect(),
    )
}

pub fn index_on() -> bool {
    let mut checked = INDEX_CHECKED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, on)) = *checked
        && at.elapsed() < INDEX_KEPT
    {
        return on;
    }
    let on = index_on_now();
    *checked = Some((Instant::now(), on));
    on
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    query: String,
    files: Vec<FileRow>,
    index_off: bool,
    pub more: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    First,
    Whole,
}

pub fn reordered(first: &Answer, whole: &Answer) -> bool {
    let in_both = |rows: &[FileRow], other: &[FileRow]| -> Vec<String> {
        rows.iter()
            .filter(|row| other.iter().any(|kept| kept.path == row.path))
            .map(|row| row.path.clone())
            .collect()
    };
    in_both(&first.files, &whole.files) != in_both(&whole.files, &first.files)
}

pub enum Outcome<T> {
    Done(Answer),
    Replaced(T),
}

fn wait_for(query: &Query, longest: Duration, mut newer: impl FnMut() -> Option<()>) -> bool {
    let started = Instant::now();
    while !query.gathered() && started.elapsed() < longest {
        if newer().is_some() {
            return false;
        }
        let ran = unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, SLICE, 1) };
        if ran == kCFRunLoopRunFinished {
            std::thread::sleep(Duration::from_secs_f64(SLICE));
        }
    }
    true
}

fn inside_any(path: &str, folders: &[String]) -> bool {
    folders.iter().any(|folder| {
        let (path, folder) = (Path::new(path), Path::new(folder));
        protected::inside(path, folder) && !protected::same_place(path, folder)
    })
}

fn tier_that_can_show(hits: &[Hit]) -> u8 {
    hits.get(files::SHOWN - 1).map_or(0, |hit| hit.closeness)
}

struct Gathered {
    found: Vec<Found>,
    shapes: HashMap<String, Shape>,
    ask_spotlight: Arc<[String]>,
    dated: bool,
}

fn picked_but_cut(
    lifts: &HashMap<String, f32>,
    hits: &[Hit],
    blocked: &[String],
) -> Vec<(String, Shape)> {
    let mut cut: HashSet<&str> = lifts
        .keys()
        .map(String::as_str)
        .filter(|path| !inside_any(path, blocked))
        .collect();
    if cut.is_empty() {
        return Vec::new();
    }
    for hit in hits {
        cut.remove(hit.path.as_str());
    }
    cut.into_iter()
        .filter_map(|path| {
            raiden_core::reads::item(Path::new(path));
            let found = std::fs::symlink_metadata(path).ok()?;
            let shape = if found.is_file() {
                Shape::File
            } else if found.is_dir() {
                Shape::Folder
            } else {
                Shape::Other
            };
            Some((path.to_owned(), shape))
        })
        .collect()
}

fn gather<T>(
    text: &str,
    home: &str,
    index: &Index,
    lifts: &HashMap<String, f32>,
    until: Option<Instant>,
    newer: &mut impl FnMut() -> Option<T>,
) -> Result<Gathered, T> {
    let Some(lookup) = index.search(text, files::GATHERED) else {
        return Ok(Gathered {
            found: Vec::new(),
            shapes: HashMap::new(),
            ask_spotlight: Arc::from([home.to_owned()]),
            dated: true,
        });
    };
    let mut hits = lookup.hits;
    let lowest = tier_that_can_show(&hits);
    for (path, shape) in picked_but_cut(lifts, &hits, &lookup.blocked) {
        hits.push(Hit {
            closeness: files::closeness(path.rsplit('/').next().unwrap_or(&path), text),
            path,
            shape,
        });
    }
    let shapes = hits
        .iter()
        .map(|hit| (hit.path.clone(), hit.shape))
        .collect();
    let mut dated: Vec<usize> = (0..hits.len())
        .filter(|at| hits[*at].closeness >= lowest)
        .collect();
    dated.sort_by_key(|at| !lifts.contains_key(&hits[*at].path));
    let paths: Vec<&str> = dated.iter().map(|at| hits[*at].path.as_str()).collect();
    let read = index.used.of(&paths, until, newer)?;
    let mut used_at = vec![None; hits.len()];
    for (at, date) in dated.into_iter().zip(read.dates) {
        used_at[at] = date;
    }
    let found = hits
        .into_iter()
        .zip(used_at)
        .map(|(hit, used_at)| Found {
            path: hit.path,
            used_at,
            kind: None,
        })
        .collect();
    Ok(Gathered {
        found,
        shapes,
        ask_spotlight: lookup.blocked,
        dated: read.complete,
    })
}

pub fn search<T>(
    text: &str,
    home: &str,
    index: &Index,
    lifts: &HashMap<String, f32>,
    part: Part,
    mut newer: impl FnMut() -> Option<T>,
) -> Outcome<T> {
    let started = Instant::now();
    let answer = |files: Vec<FileRow>, index_off: bool| Answer {
        query: text.to_owned(),
        files,
        index_off,
        more: false,
    };
    let Some(spotlight) = files::spotlight_query(text) else {
        return Outcome::Done(answer(Vec::new(), false));
    };
    let until = (part == Part::First).then(|| started + FIRST_ANSWER_READS_UNTIL);
    let Gathered {
        mut found,
        shapes,
        ask_spotlight,
        dated,
    } = match gather(text, home, index, lifts, until, &mut newer) {
        Ok(gathered) => gathered,
        Err(next) => return Outcome::Replaced(next),
    };
    let from_index = ask_spotlight.first().is_none_or(|first| first != home);
    let shape = |path: &str| shapes.get(path).copied().unwrap_or(Shape::Folder);
    if part == Part::First || ask_spotlight.is_empty() {
        return Outcome::Done(Answer {
            more: !dated || !ask_spotlight.is_empty(),
            ..answer(files::ranked(found, text, home, lifts, shape), false)
        });
    }
    let values = unsafe { [kMDItemLastUsedDate, kMDItemContentType] };
    let Some(query) = Query::new(&spotlight, &ask_spotlight, files::GATHERED, &values) else {
        return Outcome::Done(answer(
            files::ranked(found, text, home, lifts, shape),
            false,
        ));
    };
    if !query.start(0) {
        let rows = files::ranked(found, text, home, lifts, shape);
        let off = rows.is_empty() && !from_index && !index_on();
        return Outcome::Done(answer(rows, off));
    }
    let mut replaced = None;
    let finished = wait_for(&query, LONGEST, || {
        replaced = newer();
        replaced.as_ref().map(|_| ())
    });
    if let (false, Some(next)) = (finished, replaced) {
        return Outcome::Replaced(next);
    }
    found.extend(query.found());
    drop(query);
    let rows = files::ranked(found, text, home, lifts, shape);
    let off = rows.is_empty() && !from_index && !index_on();
    Outcome::Done(answer(rows, off))
}

struct Request {
    query: String,
    asked: u64,
    rest: bool,
    reply: oneshot::Sender<Option<Answer>>,
}

impl Request {
    fn order(&self) -> (u64, bool) {
        (self.asked, self.rest)
    }

    fn part(&self) -> Part {
        if self.rest { Part::Whole } else { Part::First }
    }
}

fn later(current: Request, next: Request) -> Request {
    let (kept, dropped) = if next.order() > current.order() {
        (next, current)
    } else {
        (current, next)
    };
    let _ = dropped.reply.send(None);
    kept
}

fn newest(waiting: &Receiver<Request>, mut current: Request) -> Request {
    while let Ok(next) = waiting.try_recv() {
        current = later(current, next);
    }
    current
}

fn newer_than(waiting: &Receiver<Request>, order: (u64, bool)) -> Option<Request> {
    while let Ok(next) = waiting.try_recv() {
        if next.order() > order {
            return Some(next);
        }
        let _ = next.reply.send(None);
    }
    None
}

type Shown = Arc<Mutex<VecDeque<String>>>;

fn remember(shown: &Shown, answer: &Answer) {
    let mut paths = shown.lock().unwrap_or_else(PoisonError::into_inner);
    for row in &answer.files {
        paths.retain(|path| *path != row.path);
        paths.push_back(row.path.clone());
    }
    while paths.len() > REMEMBERED {
        paths.pop_front();
    }
}

fn serve(
    waiting: &Receiver<Request>,
    home: &str,
    index: &Index,
    shown: &Shown,
    picks: &Mutex<Picks>,
) {
    let mut next = None;
    let mut served = (0, false);
    loop {
        let request = match next.take() {
            Some(request) => request,
            None => match waiting.recv() {
                Ok(request) => request,
                Err(_) => return,
            },
        };
        let request = newest(waiting, request);
        if request.order() <= served {
            let _ = request.reply.send(None);
            continue;
        }
        let lifts = picks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .lifts(&request.query, crate::picks::now());
        let outcome = objc2::rc::autoreleasepool(|_| {
            search(&request.query, home, index, &lifts, request.part(), || {
                newer_than(waiting, request.order())
            })
        });
        match outcome {
            Outcome::Done(answer) => {
                served = request.order();
                remember(shown, &answer);
                let _ = request.reply.send(Some(answer));
            }
            Outcome::Replaced(newer) => {
                let _ = request.reply.send(None);
                next = Some(newer);
            }
        }
    }
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

pub fn picks_in(usage: &Path, home: &str) -> Picks {
    let mut picks = Picks::new(home);
    let text = std::fs::read_to_string(usage).unwrap_or_default();
    for pick in raiden_core::usage::parse(&text) {
        picks.add(&pick);
    }
    picks
}

pub struct Files {
    asking: Mutex<Sender<Request>>,
    shown: Shown,
    picks: Arc<Mutex<Picks>>,
    usage: PathBuf,
}

impl Files {
    pub fn start(index: Arc<Index>, usage: PathBuf) -> Self {
        let (sender, waiting) = channel();
        let home = crate::names::real_home(&home());
        let picks = Arc::new(Mutex::new(picks_in(&usage, &home)));
        let shown = Shown::default();
        let kept = Arc::clone(&shown);
        let learned = Arc::clone(&picks);
        let started = crate::names::reading_thread("file search", move || {
            serve(&waiting, &home, &index, &kept, &learned);
        });
        if let Err(error) = started {
            eprintln!("Raiden could not start file search: {error}");
        }
        Self {
            asking: Mutex::new(sender),
            shown,
            picks,
            usage,
        }
    }

    pub fn picked(&self, path: &str, query: String, row: usize) {
        let pick = crate::picks::note(&self.usage, path, query, row);
        self.picks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .add(&pick);
    }

    pub fn showed(&self, path: &str) -> bool {
        self.shown
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|shown| shown == path)
    }
}

#[tauri::command]
pub async fn files(
    files: State<'_, Files>,
    query: String,
    asked: u64,
    rest: Option<bool>,
) -> Result<Option<Answer>, ()> {
    let (reply, answer) = oneshot::channel();
    files
        .asking
        .lock()
        .map_err(|_| ())?
        .send(Request {
            query,
            asked,
            rest: rest.unwrap_or(false),
            reply,
        })
        .map_err(|_| ())?;
    Ok(answer.await.ok().flatten())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::used::mark_used;

    struct Scratch(std::path::PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            if let Some(folder) = self.0.parent() {
                let _ = std::fs::remove_dir_all(folder);
            }
        }
    }

    fn rows(outcome: Outcome<()>) -> Answer {
        match outcome {
            Outcome::Done(answer) => answer,
            Outcome::Replaced(()) => panic!("nothing newer was asked"),
        }
    }

    #[test]
    fn short_queries_search_nothing() {
        let answer = rows(search(
            "ab",
            &home(),
            &Index::default(),
            &HashMap::new(),
            Part::Whole,
            || None,
        ));
        assert!(answer.files.is_empty());
        assert!(!answer.index_off);
    }

    #[test]
    fn a_newer_query_cancels_the_running_one() {
        let outcome = search(
            "raiden-never-named-like-this",
            &home(),
            &Index::default(),
            &HashMap::new(),
            Part::Whole,
            || Some("newer"),
        );
        assert!(matches!(outcome, Outcome::Replaced("newer")) || !index_on());
    }

    fn request(query: &str, asked: u64) -> (Request, oneshot::Receiver<Option<Answer>>) {
        asking(query, asked, false)
    }

    fn asking(query: &str, asked: u64, rest: bool) -> (Request, oneshot::Receiver<Option<Answer>>) {
        let (reply, answer) = oneshot::channel();
        (
            Request {
                query: query.to_owned(),
                asked,
                rest,
                reply,
            },
            answer,
        )
    }

    #[test]
    fn stale_requests_are_answered_with_nothing() {
        let (sender, waiting) = channel();
        let (one, one_answer) = request("one", 1);
        let (three, three_answer) = request("three", 3);
        let (two, two_answer) = request("two", 2);
        for asked in [one, three, two] {
            sender.send(asked).unwrap();
        }
        let start = waiting.recv().unwrap();
        let kept = newest(&waiting, start);
        assert_eq!(kept.query, "three");
        drop(kept);
        assert_eq!(one_answer.blocking_recv(), Ok(None));
        assert_eq!(two_answer.blocking_recv(), Ok(None));
        assert!(three_answer.blocking_recv().is_err());
    }

    #[test]
    fn only_a_later_request_replaces_the_running_one() {
        let (sender, waiting) = channel();
        let (older, older_answer) = request("older", 4);
        let (later, _) = request("later", 6);
        sender.send(older).unwrap();
        sender.send(later).unwrap();
        assert_eq!(
            newer_than(&waiting, (5, true)).map(|next| next.asked),
            Some(6)
        );
        assert_eq!(older_answer.blocking_recv(), Ok(None));
        assert!(newer_than(&waiting, (5, true)).is_none());
    }

    #[test]
    fn the_worker_answers_the_latest_of_what_waits() {
        let (sender, waiting) = channel();
        let (latest, latest_answer) = request("ab", 2);
        let (late, late_answer) = request("a", 1);
        sender.send(latest).unwrap();
        sender.send(late).unwrap();
        drop(sender);
        serve(
            &waiting,
            &home(),
            &Index::default(),
            &Shown::default(),
            &Mutex::default(),
        );
        assert_eq!(late_answer.blocking_recv(), Ok(None));
        assert_eq!(
            latest_answer
                .blocking_recv()
                .unwrap()
                .map(|answer| answer.query),
            Some("ab".to_owned())
        );
    }

    #[test]
    fn rows_added_or_pushed_out_by_spotlight_are_not_a_reordering() {
        let answer = |paths: &[&str]| Answer {
            query: String::new(),
            files: paths
                .iter()
                .map(|path| FileRow {
                    name: String::new(),
                    path: (*path).to_owned(),
                    folder: String::new(),
                    icon: String::new(),
                })
                .collect(),
            index_off: false,
            more: false,
        };
        let first = answer(&["/a", "/b", "/c"]);
        assert!(!reordered(&first, &answer(&["/x", "/a", "/b"])));
        assert!(reordered(&first, &answer(&["/x", "/a", "/c", "/b"])));
    }

    #[test]
    fn found_paths_are_remembered_for_opening() {
        let shown = Shown::default();
        let row = |path: &str| FileRow {
            name: String::new(),
            path: path.to_owned(),
            folder: String::new(),
            icon: String::new(),
        };
        remember(
            &shown,
            &Answer {
                query: String::new(),
                files: (0..=REMEMBERED)
                    .map(|at| row(&format!("/f/{at}")))
                    .collect(),
                index_off: false,
                more: false,
            },
        );
        let paths = shown.lock().unwrap();
        assert_eq!(paths.len(), REMEMBERED);
        assert!(!paths.contains(&"/f/0".to_owned()));
        assert!(paths.contains(&format!("/f/{REMEMBERED}")));
    }

    struct Closed(std::path::PathBuf);

    impl Closed {
        fn new(folder: &Path) -> Self {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o000)).unwrap();
            Self(folder.to_owned())
        }
    }

    impl Drop for Closed {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
        }
    }

    fn gathered(text: &str, home: &str, index: &Index) -> Gathered {
        match gather(text, home, index, &HashMap::new(), None, &mut || None::<()>) {
            Ok(gathered) => gathered,
            Err(()) => panic!("nothing newer was asked"),
        }
    }

    fn scratch_home(label: &str) -> (Scratch, String) {
        let folder =
            std::env::temp_dir().join(format!("raiden-file-search-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("home")).unwrap();
        let scratch = Scratch(folder.join("home").canonicalize().unwrap());
        let home = scratch.0.to_str().unwrap().to_owned();
        (scratch, home)
    }

    fn warm_index(home: &str, state: &Path) -> Arc<Index> {
        let index = ready_index(home, state);
        let started = Instant::now();
        while index.used.busy() {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "the dates were never all read"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        index
    }

    fn cold_index(home: &str, state: &Path) -> Arc<Index> {
        let index = warm_index(home, state);
        index.used.start_over(None);
        index
    }

    fn ready_index(home: &str, state: &Path) -> Arc<Index> {
        let index = crate::names::start(home, state);
        let started = Instant::now();
        while index.search("anything", 1).is_none() {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "the index never got ready"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        index
    }

    #[test]
    fn a_new_file_is_found_within_two_seconds() {
        let (scratch, home) = scratch_home("new");
        let index = ready_index(&home, &scratch.0.with_file_name("state"));
        let file = scratch.0.join("Documents/raiden-brand-new.txt");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "found").unwrap();
        let started = Instant::now();
        let mut found = false;
        let allowed = if std::env::var_os("CI").is_some() {
            Duration::from_secs(10)
        } else {
            LONGEST
        };
        while !found && started.elapsed() < allowed {
            found = rows(search(
                "raiden-brand-new",
                &home,
                &index,
                &HashMap::new(),
                Part::Whole,
                || None,
            ))
            .files
            .iter()
            .any(|row| Path::new(&row.path) == file);
            if !found {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let took = started.elapsed();
        assert!(found, "{} was not found within {allowed:?}", file.display());
        eprintln!("found {} in {took:?}", file.display());
    }

    #[test]
    fn the_index_answers_with_recently_opened_files_first() {
        let (scratch, home) = scratch_home("used");
        for name in ["a/report.txt", "b/report.txt", "c/report.txt"] {
            let path = scratch.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
        }
        mark_used(&scratch.0.join("b/report.txt"), 1_800_000_000);
        mark_used(&scratch.0.join("c/report.txt"), 1_700_000_000);
        let index = ready_index(&home, &scratch.0.with_file_name("state"));
        let answer = rows(search(
            "report",
            &home,
            &index,
            &HashMap::new(),
            Part::Whole,
            || None,
        ));
        let folders: Vec<&str> = answer.files.iter().map(|row| row.folder.as_str()).collect();
        assert!(!answer.index_off);
        assert_eq!(answer.files[0].icon, ".txt");
        assert_eq!(folders.len(), 3);
        assert!(
            folders[0].ends_with("/b") && folders[1].ends_with("/c"),
            "{folders:?}"
        );
    }

    #[test]
    fn a_recently_opened_deep_file_beats_hundreds_of_shallow_namesakes() {
        let (scratch, home) = scratch_home("namesakes");
        for at in 0..700 {
            let path = scratch.0.join(format!("repo-{at}/README.md"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
        }
        let deep = scratch.0.join("work/clients/acme/2026/q4/notes/README.md");
        std::fs::create_dir_all(deep.parent().unwrap()).unwrap();
        std::fs::write(&deep, "").unwrap();
        mark_used(&deep, 1_800_000_000);
        let index = ready_index(&home, &scratch.0.with_file_name("state"));
        let answer = rows(search(
            "readme",
            &home,
            &index,
            &HashMap::new(),
            Part::Whole,
            || None,
        ));
        assert_eq!(Path::new(&answer.files[0].path), deep);
    }

    #[test]
    fn folders_macos_keeps_closed_are_spotlight_instead_of_the_index() {
        let (scratch, home) = scratch_home("closed");
        let documents = scratch.0.join("Documents");
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::write(documents.join("contract.pdf"), "").unwrap();
        std::fs::write(scratch.0.join("contract notes.txt"), "").unwrap();
        let closed = Closed::new(&documents);
        let index = ready_index(&home, &scratch.0.with_file_name("state"));
        let gathered = gathered("contract", &home, &index);
        drop(closed);
        assert_eq!(*gathered.ask_spotlight, [documents.to_str().unwrap()]);
        let paths: Vec<&str> = gathered
            .found
            .iter()
            .map(|item| item.path.as_str())
            .collect();
        assert_eq!(
            paths,
            [scratch.0.join("contract notes.txt").to_str().unwrap()]
        );
    }

    #[test]
    fn the_quick_answer_comes_from_the_index_and_says_spotlight_has_more() {
        let (scratch, home) = scratch_home("quick");
        let documents = scratch.0.join("Documents");
        std::fs::create_dir_all(&documents).unwrap();
        std::fs::write(documents.join("contract.pdf"), "").unwrap();
        std::fs::write(scratch.0.join("contract notes.txt"), "").unwrap();
        let closed = Closed::new(&documents);
        let index = ready_index(&home, &scratch.0.with_file_name("state"));
        let quick = rows(search(
            "contract",
            &home,
            &index,
            &HashMap::new(),
            Part::First,
            || None,
        ));
        let whole = rows(search(
            "contract",
            &home,
            &index,
            &HashMap::new(),
            Part::Whole,
            || None,
        ));
        drop(closed);
        let names: Vec<&str> = quick.files.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["contract notes.txt"]);
        assert!(quick.more);
        assert!(!whole.more);
    }

    #[test]
    fn a_quick_answer_needs_no_more_when_the_index_reads_everything() {
        let (scratch, home) = scratch_home("whole");
        std::fs::write(scratch.0.join("contract notes.txt"), "").unwrap();
        let index = ready_index(&home, &scratch.0.with_file_name("state"));
        let quick = rows(search(
            "contract",
            &home,
            &index,
            &HashMap::new(),
            Part::First,
            || None,
        ));
        assert_eq!(quick.files.len(), 1);
        assert!(!quick.more);
    }

    #[test]
    fn the_rest_of_an_answer_follows_its_quick_part_until_the_next_query() {
        let (sender, waiting) = channel();
        let worker = std::thread::spawn(move || {
            serve(
                &waiting,
                "/nowhere",
                &Index::default(),
                &Shown::default(),
                &Mutex::default(),
            );
        });
        let (quick, quick_answer) = asking("ab", 7, false);
        sender.send(quick).unwrap();
        assert!(quick_answer.blocking_recv().unwrap().is_some());
        let (rest, rest_answer) = asking("ab", 7, true);
        sender.send(rest).unwrap();
        assert!(rest_answer.blocking_recv().unwrap().is_some());
        let (stale, stale_answer) = asking("ab", 7, true);
        sender.send(stale).unwrap();
        assert_eq!(stale_answer.blocking_recv(), Ok(None));
        drop(sender);
        worker.join().unwrap();
        let (sender, waiting) = channel();
        let (rest, rest_answer) = asking("abc", 8, true);
        let (next, _) = asking("abcd", 9, false);
        sender.send(rest).unwrap();
        sender.send(next).unwrap();
        let kept = newest(&waiting, waiting.recv().unwrap());
        assert_eq!(kept.order(), (9, false));
        assert_eq!(rest_answer.blocking_recv(), Ok(None));
    }

    #[test]
    fn a_file_opened_again_moves_up_once_the_index_hears_of_it() {
        let (scratch, home) = scratch_home("reopened");
        for name in ["a/plan.txt", "b/plan.txt"] {
            let path = scratch.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, "").unwrap();
        }
        mark_used(&scratch.0.join("a/plan.txt"), 1_700_000_000);
        let index = ready_index(&home, &scratch.0.with_file_name("state"));
        let first = || {
            rows(search(
                "plan",
                &home,
                &index,
                &HashMap::new(),
                Part::First,
                || None,
            ))
            .files[0]
                .folder
                .clone()
        };
        assert!(first().ends_with("/a"));
        std::thread::sleep(Duration::from_secs(2));
        mark_used(&scratch.0.join("b/plan.txt"), 1_800_000_000);
        let started = Instant::now();
        while !first().ends_with("/b") {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "the new date was never read"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn every_folder_raiden_cannot_read_is_handed_to_spotlight() {
        let (scratch, home) = scratch_home("unprotected");
        let private = scratch.0.join("Code/db/pgdata");
        std::fs::create_dir_all(&private).unwrap();
        std::fs::write(scratch.0.join("Code/db/schema.sql"), "").unwrap();
        let closed = Closed::new(&private);
        let index = ready_index(&home, &scratch.0.with_file_name("state"));
        let gathered = gathered("schema", &home, &index);
        drop(closed);
        assert_eq!(*gathered.ask_spotlight, [private.to_string_lossy()]);
        assert_eq!(gathered.found.len(), 1);
    }

    fn quickest_gather(home: &str, index: &Index) -> Duration {
        (0..20)
            .map(|_| {
                let started = Instant::now();
                let found = gathered("report", home, index);
                assert_eq!(found.found.len(), files::GATHERED);
                started.elapsed()
            })
            .min()
            .unwrap()
    }

    #[test]
    fn two_thousand_unreadable_folders_add_little_to_a_search() {
        use raiden_core::names::Names;
        let (scratch, home) = scratch_home("many-closed");
        for folder in 0..60 {
            let at = scratch.0.join(format!("Work/project {folder}"));
            std::fs::create_dir_all(&at).unwrap();
            for file in 0..100 {
                std::fs::write(at.join(format!("report {file}.txt")), "").unwrap();
            }
        }
        let vaults: Vec<PathBuf> = (0..2000)
            .map(|folder| {
                let at = scratch
                    .0
                    .join(format!("Locked/area {}/vault {folder}", folder % 40));
                std::fs::create_dir_all(&at).unwrap();
                at
            })
            .collect();
        let mut names = Names::build(&home);
        for vault in &vaults {
            names.block(vault);
        }
        let closed = Index::holding(names);
        let open = Index::holding(Names::build(&home));
        assert_eq!(gathered("report", &home, &closed).ask_spotlight.len(), 2000);
        assert!(gathered("report", &home, &open).ask_spotlight.is_empty());
        let with = quickest_gather(&home, &closed);
        let without = quickest_gather(&home, &open);
        eprintln!("a search with 2,000 unreadable folders took {with:?}, without {without:?}");
        assert!(
            with < without * 2 + Duration::from_millis(2),
            "with 2,000 unreadable folders {with:?}, without {without:?}"
        );
    }

    #[test]
    fn typing_on_stops_reading_last_used_dates_for_the_old_query() {
        let (scratch, home) = scratch_home("superseded");
        for at in 0..400 {
            std::fs::write(scratch.0.join(format!("draft {at}.txt")), "").unwrap();
        }
        let index = cold_index(&home, &scratch.0.with_file_name("state"));
        let mut asked = 0;
        let outcome = gather("draft", &home, &index, &HashMap::new(), None, &mut || {
            asked += 1;
            Some("draft 3")
        });
        assert!(matches!(outcome, Err("draft 3")));
        assert_eq!(asked, 1);
    }

    #[test]
    fn once_spotlight_has_given_the_dates_the_first_answer_needs_no_time_for_them() {
        let (scratch, home) = scratch_home("warm");
        for at in 0..2000 {
            std::fs::write(scratch.0.join(format!("report {at}.txt")), "").unwrap();
        }
        let deep = scratch.0.join("work/clients/acme/report final.txt");
        std::fs::create_dir_all(deep.parent().unwrap()).unwrap();
        std::fs::write(&deep, "").unwrap();
        mark_used(&deep, 1_800_000_000);
        let index = warm_index(&home, &scratch.0.with_file_name("state"));
        index
            .used
            .seeded_from(&[(deep.to_str().unwrap(), 1_800_000_000.0)]);
        let Ok(gathered) = gather(
            "report",
            &home,
            &index,
            &HashMap::new(),
            Some(Instant::now()),
            &mut || None::<()>,
        ) else {
            panic!("nothing newer was asked");
        };
        assert!(gathered.dated);
        let found = gathered
            .found
            .iter()
            .find(|found| Path::new(&found.path) == deep)
            .unwrap();
        assert!(found.used_at.is_some());
    }

    #[test]
    fn a_picked_file_has_its_date_read_first_when_time_runs_short() {
        let (scratch, home) = scratch_home("picked-first");
        for at in 0..4_000 {
            std::fs::write(scratch.0.join(format!("draft {at}.txt")), "").unwrap();
        }
        let deep = scratch.0.join("work/clients/acme/draft final.txt");
        std::fs::create_dir_all(deep.parent().unwrap()).unwrap();
        std::fs::write(&deep, "").unwrap();
        mark_used(&deep, 1_800_000_000);
        let index = cold_index(&home, &scratch.0.with_file_name("state"));
        let lifts = lifted(&deep, "draft");
        let Ok(gathered) = gather(
            "draft",
            &home,
            &index,
            &lifts,
            Some(Instant::now()),
            &mut || None::<()>,
        ) else {
            panic!("nothing newer was asked");
        };
        assert!(!gathered.dated);
        let picked = gathered
            .found
            .iter()
            .find(|found| Path::new(&found.path) == deep)
            .unwrap();
        assert!(picked.used_at.is_some());
    }

    fn lifted(path: &Path, text: &str) -> HashMap<String, f32> {
        HashMap::from([(path.to_str().unwrap().to_owned(), files_lift(text))])
    }

    fn files_lift(text: &str) -> f32 {
        raiden_core::search::learned([(text, 0.0)], text)
    }

    #[test]
    fn a_picked_file_inside_a_withheld_folder_is_left_to_spotlight_and_never_looked_at() {
        let (scratch, _home) = scratch_home("picked-withheld");
        let desktop = scratch.0.join("Desktop");
        std::fs::create_dir_all(&desktop).unwrap();
        let shot = desktop.join("shot.png");
        let notes = scratch.0.join("notes.md");
        std::fs::write(&shot, "").unwrap();
        std::fs::write(&notes, "").unwrap();
        let lifts: HashMap<String, f32> = [&shot, &notes]
            .iter()
            .map(|path| (path.to_string_lossy().into_owned(), 1.0))
            .collect();
        let reads = raiden_core::reads::Watch::new(&desktop);
        for blocked in [&desktop, &scratch.0.join("DESKTOP")] {
            let blocked = [blocked.to_string_lossy().into_owned()];
            let picked = picked_but_cut(&lifts, &[], &blocked);
            assert_eq!(reads.reads(), 0);
            assert_eq!(
                picked,
                [(notes.to_string_lossy().into_owned(), Shape::File)]
            );
        }
    }

    #[test]
    fn a_link_gets_its_icon_from_its_name_and_never_from_where_it_points() {
        let (scratch, home) = scratch_home("links");
        let documents = scratch.0.join("Documents");
        std::fs::create_dir_all(documents.join("Plans")).unwrap();
        std::fs::write(documents.join("linked-notes.md"), "").unwrap();
        std::os::unix::fs::symlink(
            documents.join("linked-notes.md"),
            scratch.0.join("linked-notes.md"),
        )
        .unwrap();
        std::os::unix::fs::symlink(documents.join("Plans"), scratch.0.join("linked-plans"))
            .unwrap();
        let index = ready_index(&home, &scratch.0.with_file_name("state"));
        let icon = |query: &str| {
            let answer = rows(search(
                query,
                &home,
                &index,
                &HashMap::new(),
                Part::First,
                || None,
            ));
            answer
                .files
                .into_iter()
                .find(|row| row.path.starts_with(&home) && !row.path.contains("/Documents/"))
                .map(|row| row.icon)
        };
        assert_eq!(icon("linked-notes").as_deref(), Some(".md"));
        assert_eq!(icon("linked-plans").as_deref(), Some(files::ANY_ITEM));
    }

    #[test]
    fn a_picked_file_survives_more_namesakes_than_are_gathered() {
        let (scratch, home) = scratch_home("cut");
        for at in 0..=files::GATHERED {
            std::fs::write(scratch.0.join(format!("report {at}.txt")), "").unwrap();
        }
        let deep = scratch.0.join("work/clients/acme/q4/report final.txt");
        std::fs::create_dir_all(deep.parent().unwrap()).unwrap();
        std::fs::write(&deep, "").unwrap();
        let gone = scratch.0.join("work/report gone.txt");
        let index = ready_index(&home, &scratch.0.with_file_name("state"));
        let mut lifts = lifted(&deep, "report");
        lifts.extend(lifted(&gone, "report"));
        let answer = rows(search("report", &home, &index, &lifts, Part::Whole, || {
            None
        }));
        assert_eq!(Path::new(&answer.files[0].path), deep);
        assert_eq!(answer.files[0].icon, ".txt");
        assert!(answer.files.iter().all(|row| Path::new(&row.path) != gone));
    }

    #[test]
    fn a_pick_is_written_down_and_read_back_on_the_next_start() {
        let (scratch, _) = scratch_home("picks");
        let usage = scratch.0.with_file_name("state").join("usage");
        let home = crate::names::real_home(&home());
        let path = format!("{home}/raiden-picked-{}.md", std::process::id());
        let files = Files::start(Arc::default(), usage.clone());
        files.picked(&path, "Raiden-Picked".to_owned(), 3);
        let now = crate::picks::now();
        let remembered = files.picks.lock().unwrap().lifts("raiden-picked", now);
        let read_back = picks_in(&usage, &home).lifts("raiden-picked", now);
        assert!(remembered.contains_key(&path));
        assert_eq!(remembered, read_back);
        assert!((remembered[&path] - files_lift("raiden-picked")).abs() < 0.01);
    }

    fn large_home(label: &str) -> (Scratch, String) {
        let (scratch, home) = scratch_home(label);
        for folder in 0..2000 {
            let at = scratch.0.join(format!("project-{folder}"));
            std::fs::create_dir_all(&at).unwrap();
            for name in [
                "report.txt",
                "report draft.txt",
                "old report.txt",
                "notes.md",
                "index.ts",
                "README.md",
                "budget.xlsx",
                "invoice.pdf",
                "main.rs",
                "photo.jpg",
            ] {
                std::fs::write(at.join(name), "").unwrap();
            }
        }
        (scratch, home)
    }

    #[test]
    #[ignore = "writes 20,000 files; run with --ignored --nocapture to measure"]
    fn measures_search_on_a_large_home() {
        let (scratch, home) = large_home("measured");
        let index = ready_index(&home, &scratch.0.with_file_name("state"));
        let mut picks = Picks::new(&home);
        for at in 0..3000 {
            let name = ["report draft.txt", "notes.md", "budget.xlsx"][at % 3];
            picks.add(&raiden_core::usage::Pick {
                at_seconds: crate::picks::now() - at as u64 * 3000,
                row: 0,
                query: name[..4].to_owned(),
                path: format!("{home}/project-{}/{name}", at % 1000),
            });
        }
        let none = Picks::new(&home);
        let timed = |picks: &Picks, query: &str| {
            let started = Instant::now();
            let lifts = picks.lifts(query, crate::picks::now());
            let _ = rows(search(query, &home, &index, &lifts, Part::Whole, || None));
            started.elapsed()
        };
        let spread = |mut took: Vec<Duration>| {
            took.sort();
            format!(
                "p50 {:?}, p95 {:?}",
                took[took.len() / 2],
                took[took.len() * 95 / 100]
            )
        };
        for query in ["rep", "report", "notes", "readme md", "zzzqqq"] {
            let (without, with): (Vec<Duration>, Vec<Duration>) = (0..60)
                .map(|_| (timed(&none, query), timed(&picks, query)))
                .unzip();
            eprintln!(
                "{query:>10}: without picks {}; with picks {}",
                spread(without),
                spread(with)
            );
        }
    }

    #[test]
    fn a_home_reached_through_a_link_still_finds_its_files() {
        let (scratch, _) = scratch_home("linked");
        std::fs::write(scratch.0.join("through-link.txt"), "").unwrap();
        let link = scratch.0.with_file_name("home-link");
        std::os::unix::fs::symlink(&scratch.0, &link).unwrap();
        let link = link.to_str().unwrap().to_owned();
        let index = ready_index(&link, &scratch.0.with_file_name("state"));
        let home = crate::names::real_home(&link);
        let answer = rows(search(
            "through-link",
            &home,
            &index,
            &HashMap::new(),
            Part::Whole,
            || None,
        ));
        assert_eq!(answer.files.len(), 1);
        assert_eq!(answer.files[0].folder, "~");
    }

    const TYPED: [&str; 10] = [
        "report", "notes", "readme", "budget", "invoice", "main.rs", "photo", "draft", "index.ts",
        "zzzqqq",
    ];

    fn huge_home(label: &str) -> (Scratch, String, Vec<(String, f64)>) {
        let (scratch, home) = scratch_home(label);
        let names = [
            "report.txt",
            "report draft.txt",
            "old report.txt",
            "notes.md",
            "index.ts",
            "README.md",
            "budget.xlsx",
            "invoice.pdf",
            "main.rs",
            "photo.jpg",
        ];
        let marked = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for part in 0..8 {
                let root = &scratch.0;
                let marked = &marked;
                scope.spawn(move || {
                    for folder in (part..18_000).step_by(8) {
                        let at = root.join(format!("area-{}/project-{folder}", folder % 300));
                        std::fs::create_dir_all(&at).unwrap();
                        for (place, name) in names.iter().enumerate() {
                            let file = at.join(name);
                            std::fs::write(&file, "").unwrap();
                            if (folder + place) % 5 == 0 {
                                let seconds = 1_700_000_000 + (folder * 10 + place) as i64;
                                mark_used(&file, seconds);
                                marked.lock().unwrap().push((
                                    file.to_string_lossy().into_owned(),
                                    seconds as f64 - 978_307_200.0,
                                ));
                            }
                        }
                    }
                });
            }
        });
        (scratch, home, marked.into_inner().unwrap())
    }

    fn percentile_95(mut took: Vec<Duration>) -> Duration {
        took.sort();
        took[took.len() * 95 / 100]
    }

    #[test]
    #[ignore = "writes 200,000 files; run in release with --ignored --nocapture"]
    fn first_answers_on_a_seeded_home_of_two_hundred_thousand_entries_are_whole_within_8_ms() {
        let (scratch, home, marked) = huge_home("huge");
        let index = ready_index(&home, &scratch.0.with_file_name("state"));
        while index.used.busy() {
            std::thread::sleep(Duration::from_millis(10));
        }
        let seeding = Instant::now();
        let marked: Vec<(&str, f64)> = marked
            .iter()
            .map(|(path, used)| (path.as_str(), *used))
            .collect();
        index.used.seeded_from(&marked);
        let warmed = seeding.elapsed();
        let entries = index.with(raiden_core::names::Names::len).unwrap_or(0);
        let asked = |text: &str, part: Part| {
            let started = Instant::now();
            let answer = rows(search(text, &home, &index, &HashMap::new(), part, || None));
            (answer, started.elapsed())
        };
        let mut first = Vec::new();
        let mut whole = Vec::new();
        let mut changed = 0;
        let mut more = 0;
        for _ in 0..3 {
            for word in TYPED {
                for end in 3..=word.len() {
                    let (quick, took) = asked(&word[..end], Part::First);
                    first.push(took);
                    more += usize::from(quick.more);
                    if quick.more {
                        let (all, rest) = asked(&word[..end], Part::Whole);
                        whole.push(took + rest);
                        changed += usize::from(all.files != quick.files);
                    }
                }
            }
        }
        let p95 = percentile_95(first.clone());
        eprintln!(
            "{entries} entries, {} dates seeded in {warmed:?}, {} searches: first answers p95 \
             {p95:?}, slowest {:?}; {} had more, whole within {:?}, {changed} with other rows",
            marked.len(),
            first.len(),
            first.iter().max().unwrap(),
            whole.len(),
            whole.iter().max()
        );
        assert!(p95 < Duration::from_millis(8), "p95 {p95:?}");
        assert_eq!(more, 0);
    }
}
