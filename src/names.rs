use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::fs::File;
use std::io::{BufReader, Write as _};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFAllocatorRef, CFRelease, CFRetain, CFTypeRef, TCFType};
use core_foundation::date::CFAbsoluteTimeGetCurrent;
use core_foundation::runloop::{
    CFRunLoop, CFRunLoopAddSource, CFRunLoopRef, CFRunLoopSourceContext, CFRunLoopSourceCreate,
    CFRunLoopSourceInvalidate, CFRunLoopSourceRef, CFRunLoopSourceSignal, CFRunLoopTimer,
    CFRunLoopTimerContext, CFRunLoopTimerInvalidate, CFRunLoopTimerRef,
    CFRunLoopTimerSetNextFireDate, CFRunLoopWakeUp, kCFRunLoopDefaultMode,
};
use core_foundation::string::{CFString, CFStringRef};
use raiden_core::files;
use raiden_core::names::{Hit, Look, Names, Plan, Stamp};
use raiden_core::protected::{self, Folder, same_place};

use crate::used::UsedDates;

type StreamRef = *mut c_void;

const SINCE_NOW: u64 = u64::MAX;
const LATENCY: f64 = 1.0;
const SAVED_AT_MOST_EVERY: Duration = Duration::from_secs(60 * 60);
const CAUGHT_UP_AT_MOST_EVERY: Duration = Duration::from_secs(30);
const SLICE: Duration = Duration::from_millis(50);
const BETWEEN_SLICES: Duration = Duration::from_millis(5);
const LOOKED_AT_EVERY: Duration = Duration::from_secs(60 * 60);
const MOST_EXCLUDED: usize = 8;
const NO_DEFER: u32 = 0x0000_0002;
const WATCH_ROOT: u32 = 0x0000_0004;
const SLACK: Duration = Duration::from_secs(10);
const SWEPT_EVERY: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const SWEPT_AT_NIGHT_AFTER: Duration = Duration::from_secs(6 * 24 * 60 * 60);
const NIGHT: std::ops::Range<i32> = 2..5;
const THREAD: &str = "file index";
const STEP: usize = 16_384;
const SAVED: &str = "names.idx";
const UNFINISHED: &str = "writing.";
const UNFINISHED_AT_MOST: Duration = Duration::from_secs(60 * 60);

const MATERIALIZE_DATALESS_FILES: c_int = 3;
const THIS_THREAD: c_int = 1;
const MATERIALIZE_OFF: c_int = 1;

const MUST_SCAN_SUBDIRS: u32 = 0x0000_0001;
const USER_DROPPED: u32 = 0x0000_0002;
const KERNEL_DROPPED: u32 = 0x0000_0004;
const IDS_WRAPPED: u32 = 0x0000_0008;
const HISTORY_DONE: u32 = 0x0000_0010;
const ROOT_CHANGED: u32 = 0x0000_0020;
const LOST_TRACK: u32 = MUST_SCAN_SUBDIRS | USER_DROPPED | KERNEL_DROPPED | IDS_WRAPPED;

#[repr(C)]
struct StreamContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    describe: *const c_void,
}

type Callback = extern "C" fn(StreamRef, *mut c_void, usize, *mut c_void, *const u32, *const u64);

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventStreamCreate(
        allocator: CFAllocatorRef,
        callback: Callback,
        context: *const StreamContext,
        paths: CFArrayRef,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> StreamRef;
    fn FSEventStreamSetExclusionPaths(stream: StreamRef, paths: CFArrayRef) -> u8;
    fn FSEventStreamScheduleWithRunLoop(
        stream: StreamRef,
        run_loop: CFRunLoopRef,
        mode: CFStringRef,
    );
    fn FSEventStreamStart(stream: StreamRef) -> u8;
    fn FSEventStreamStop(stream: StreamRef);
    fn FSEventStreamInvalidate(stream: StreamRef);
    fn FSEventStreamRelease(stream: StreamRef);
    fn FSEventsGetCurrentEventId() -> u64;
    fn FSEventsCopyUUIDForDevice(device: libc::dev_t) -> CFTypeRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFUUIDCreateString(allocator: CFAllocatorRef, uuid: CFTypeRef) -> CFStringRef;
}

unsafe extern "C" {
    fn setiopolicy_np(kind: c_int, scope: c_int, policy: c_int) -> c_int;
}

#[derive(Default)]
pub struct Index {
    names: RwLock<Option<Names>>,
    built: AtomicBool,
    caught_up: AtomicBool,
    pub used: UsedDates,
    orders: Mutex<Orders>,
    #[cfg(test)]
    before_listing: Mutex<Option<Hook>>,
    #[cfg(test)]
    step: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    between_steps: Mutex<Option<Step>>,
    #[cfg(test)]
    while_compacting: Mutex<Option<Step>>,
}

#[cfg(test)]
type Hook = Arc<dyn Fn(&Path) + Send + Sync>;

#[cfg(test)]
type Step = Arc<dyn Fn() + Send + Sync>;

pub struct Lookup {
    pub hits: Vec<Hit>,
    pub blocked: Arc<[String]>,
}

enum Order {
    Allow(Vec<PathBuf>, Sender<()>),
    Withhold(PathBuf),
    Stop(Sender<()>),
}

#[derive(Default)]
struct Orders {
    waiting: Vec<Order>,
    withholding: Vec<PathBuf>,
    waker: Option<Waker>,
    closed: bool,
}

struct Waker {
    run_loop: CFRunLoop,
    source: CFRunLoopSourceRef,
}

unsafe impl Send for Waker {}

impl Waker {
    fn new(source: CFRunLoopSourceRef) -> Self {
        unsafe { CFRetain(source.cast()) };
        Self {
            run_loop: CFRunLoop::get_current(),
            source,
        }
    }

    fn wake(&self) {
        unsafe {
            CFRunLoopSourceSignal(self.source);
            CFRunLoopWakeUp(self.run_loop.as_concrete_TypeRef());
        }
    }
}

impl Drop for Waker {
    fn drop(&mut self) {
        unsafe { CFRelease(self.source.cast()) };
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dates {
    Forget,
    KeepUnlessChanged,
}

struct Glances<'a>(&'a Index);

impl Look for Glances<'_> {
    fn look<T>(&self, at: impl FnOnce(&Names) -> T) -> Option<T> {
        self.0.names().as_ref().map(at)
    }

    #[cfg(test)]
    fn listing(&self, folder: &Path) {
        let hook = self
            .0
            .before_listing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(hook) = hook {
            hook(folder);
        }
    }
}

impl Index {
    fn names(&self) -> RwLockReadGuard<'_, Option<Names>> {
        self.names.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn orders(&self) -> MutexGuard<'_, Orders> {
        self.orders.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn withholding(&self) -> Vec<PathBuf> {
        self.orders().withholding.clone()
    }

    pub fn search(&self, query: &str, most: usize) -> Option<Lookup> {
        let withholding = self.withholding();
        let names = self.names();
        names.as_ref().map(|names| {
            let mut blocked = Arc::clone(names.blocked_paths());
            if !withholding.is_empty() {
                let mut more = blocked.to_vec();
                for folder in &withholding {
                    if !more
                        .iter()
                        .any(|known| same_place(Path::new(known), folder))
                    {
                        more.push(folder.to_string_lossy().into_owned());
                    }
                }
                blocked = more.into();
            }
            Lookup {
                hits: names.search_readable(query, most, &withholding),
                blocked,
            }
        })
    }

    #[cfg(test)]
    pub fn holding(names: Names) -> Self {
        let index = Self::default();
        index.set(Some(names));
        index
    }

    pub fn with<T>(&self, look: impl FnOnce(&Names) -> T) -> Option<T> {
        self.names().as_ref().map(look)
    }

    pub fn built(&self) -> bool {
        self.built.load(Ordering::Relaxed)
    }

    pub fn caught_up(&self) -> bool {
        self.caught_up.load(Ordering::Relaxed)
    }

    fn folders_in(&self, path: &Path) -> Vec<PathBuf> {
        self.with(|names| names.folders_in(path))
            .unwrap_or_default()
    }

    fn blocked(&self) -> Vec<String> {
        self.with(|names| names.blocked().to_vec())
            .unwrap_or_default()
    }

    fn change<T>(&self, change: impl FnOnce(&mut Names) -> T) -> Option<T> {
        let _raised = Raised::now();
        let mut names = self.names.write().unwrap_or_else(PoisonError::into_inner);
        names.as_mut().map(change)
    }

    fn order(&self, order: Order) {
        let mut orders = self.orders();
        if orders.closed {
            return;
        }
        if let Order::Withhold(folder) = &order {
            orders.withholding.push(folder.clone());
        }
        orders.waiting.push(order);
        if let Some(waker) = &orders.waker {
            waker.wake();
        }
    }

    pub fn withhold(&self, path: &Path) {
        self.used.withhold(path);
        self.order(Order::Withhold(path.to_owned()));
    }

    pub fn stop(&self, within: Duration) {
        let (done, stopped) = std::sync::mpsc::channel();
        self.order(Order::Stop(done));
        let _ = stopped.recv_timeout(within);
    }

    fn take_orders(&self) -> Vec<Order> {
        std::mem::take(&mut self.orders().waiting)
    }

    fn withheld_now(&self, folder: &Path) {
        let mut orders = self.orders();
        if let Some(at) = orders.withholding.iter().position(|kept| kept == folder) {
            orders.withholding.remove(at);
        }
    }

    fn listen(&self, waker: Waker) {
        let mut orders = self.orders();
        if !orders.closed {
            waker.wake();
            orders.waker = Some(waker);
        }
    }

    pub fn readable(&self, folder: &Path) -> Option<bool> {
        self.with(|names| names.readable(folder)).flatten()
    }

    pub fn withheld(&self) -> Vec<PathBuf> {
        let withholding = self.withholding();
        let mut withheld = self.applied_withheld();
        for folder in withholding {
            if !withheld.iter().any(|kept| same_place(kept, &folder)) {
                withheld.push(folder);
            }
        }
        withheld
    }

    fn applied_withheld(&self) -> Vec<PathBuf> {
        self.with(|names| names.withheld().to_vec())
            .unwrap_or_default()
    }

    fn withheld_as_listed(&self) -> Vec<PathBuf> {
        self.with(Names::withheld_as_listed).unwrap_or_default()
    }

    fn block(&self, path: &Path) {
        self.change(|names| names.block(path));
    }

    fn set(&self, names: Option<Names>) {
        let home = names.as_ref().map(|names| names.home().to_owned());
        let withheld = names
            .as_ref()
            .map(|names| names.withheld().to_vec())
            .unwrap_or_default();
        let before = {
            let _raised = Raised::now();
            let mut held = self.names.write().unwrap_or_else(PoisonError::into_inner);
            std::mem::replace(&mut *held, names)
        };
        drop(before);
        self.used.start_over(home.as_deref());
        for folder in withheld {
            self.used.withhold(&folder);
        }
    }

    fn off(&self) {
        self.set(None);
        let mut orders = self.orders();
        orders.closed = true;
        orders.waiting.clear();
        orders.withholding.clear();
        orders.waker = None;
    }

    fn refresh(&self, path: &Path, deep: Option<SystemTime>, dates: Dates) -> bool {
        let mut plan = Plan::from(Names::changes_in(&Glances(self), path, deep));
        while self.with(|names| names.prepare(&mut plan)) == Some(true) {
            self.change(|names| names.carry_out(&mut plan, self.step()));
            #[cfg(test)]
            hooked(&self.between_steps);
        }
        self.compact();
        let changed = plan.changed();
        if deep.is_some() || dates == Dates::Forget || changed {
            self.used.forget(path, deep.is_some());
        }
        changed
    }

    fn step(&self) -> usize {
        #[cfg(test)]
        if let smaller @ 1.. = self.step.load(Ordering::Relaxed) {
            return smaller;
        }
        STEP
    }

    fn compact(&self) {
        let fresh = self.with(|names| {
            if !names.wants_compacting() {
                return None;
            }
            #[cfg(test)]
            hooked(&self.while_compacting);
            Some(names.compacted())
        });
        let Some(Some(fresh)) = fresh else {
            return;
        };
        let before = self.change(|names| std::mem::replace(names, fresh));
        drop(before);
    }

    fn snapshot(&self, stamp: &Stamp) -> Option<Vec<u8>> {
        let names = self.names();
        let mut bytes = Vec::new();
        names.as_ref()?.write(stamp, &mut bytes).ok()?;
        Some(bytes)
    }

    fn save(&self, stamp: &Stamp, to: &Path) -> bool {
        self.snapshot(stamp).is_some_and(|bytes| stored(&bytes, to))
    }
}

#[cfg(test)]
fn hooked(hook: &Mutex<Option<Step>>) {
    let hook = hook.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if let Some(hook) = hook {
        hook();
    }
}

fn stored(bytes: &[u8], to: &Path) -> bool {
    match put(bytes, to) {
        Ok(()) => true,
        Err(error) => {
            eprintln!("Raiden could not save its file index: {error}");
            false
        }
    }
}

fn put(bytes: &[u8], to: &Path) -> std::io::Result<()> {
    if let Some(folder) = to.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let writing = to.with_extension(format!("{UNFINISHED}{}", std::process::id()));
    let put = written(bytes, &writing).and_then(|()| std::fs::rename(&writing, to));
    if put.is_err() {
        let _ = std::fs::remove_file(&writing);
    }
    put
}

fn written(bytes: &[u8], at: &Path) -> std::io::Result<()> {
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(at)?;
    out.write_all(bytes)?;
    out.sync_all()
}

fn clear_what_a_save_left(saved_to: &Path) {
    if let Ok(found) = std::fs::symlink_metadata(saved_to)
        && !found.is_file()
    {
        let cleared = if found.is_dir() && saved_to.file_name() == Some(SAVED.as_ref()) {
            std::fs::remove_dir_all(saved_to)
        } else {
            std::fs::remove_file(saved_to)
        };
        if let Err(error) = cleared {
            eprintln!("Raiden could not clear away a damaged file index: {error}");
        }
    }
    let (Some(state), Some(stem)) = (saved_to.parent(), saved_to.file_stem()) else {
        return;
    };
    let unfinished = format!("{}.{UNFINISHED}", stem.to_string_lossy());
    let Ok(entries) = std::fs::read_dir(state) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|name| name.strip_prefix(&unfinished))
            .and_then(|pid| pid.parse::<u32>().ok())
        else {
            continue;
        };
        let old = entry
            .metadata()
            .and_then(|found| found.modified())
            .is_ok_and(|at| at.elapsed().unwrap_or_default() >= UNFINISHED_AT_MOST);
        if pid != std::process::id() && (old || !running(pid)) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn running(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    let answered = unsafe { libc::kill(pid, 0) };
    answered == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn protected(home: &str) -> Vec<String> {
    Folder::ALL
        .iter()
        .map(|folder| folder.path(home).to_string_lossy().into_owned())
        .collect()
}

fn read(from: &Path, home: &str, history: &str, now: u64) -> Option<(Names, Stamp)> {
    let (names, stamp) = Names::read(BufReader::new(File::open(from).ok()?)).ok()?;
    let current = names.home() == home.trim_end_matches('/')
        && !history.is_empty()
        && stamp.history == history
        && stamp.home > 0
        && stamp.drive > 0
        && stamp.home <= now
        && stamp.drive <= now
        && stamp.at > 0
        && SystemTime::UNIX_EPOCH
            .checked_add(Duration::from_secs(stamp.at))
            .is_some_and(|at| at <= SystemTime::now() + Duration::from_secs(86_400));
    current.then_some((names, stamp))
}

fn history_of(folder: &str) -> String {
    let Ok(device) = std::fs::metadata(folder).map(|found| found.dev()) else {
        return String::new();
    };
    let Ok(device) = libc::dev_t::try_from(device) else {
        return String::new();
    };
    let uuid = unsafe { FSEventsCopyUUIDForDevice(device) };
    if uuid.is_null() {
        return String::new();
    }
    let text = unsafe { CFUUIDCreateString(std::ptr::null(), uuid) };
    unsafe { core_foundation::base::CFRelease(uuid) };
    if text.is_null() {
        return String::new();
    }
    unsafe { CFString::wrap_under_create_rule(text) }.to_string()
}

fn swept_marker(saved_to: &Path) -> PathBuf {
    saved_to.with_extension("swept")
}

fn swept_at(saved_to: &Path) -> SystemTime {
    std::fs::metadata(swept_marker(saved_to))
        .and_then(|found| found.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

fn mark_swept(saved_to: &Path, at: SystemTime) {
    let marked = File::create(swept_marker(saved_to)).and_then(|marker| marker.set_modified(at));
    if let Err(error) = marked {
        eprintln!("Raiden could not note its last full file index read: {error}");
    }
}

fn due(swept_at: SystemTime, now: SystemTime, hour: i32) -> bool {
    match now.duration_since(swept_at) {
        Ok(since) => {
            since >= SWEPT_EVERY || (since >= SWEPT_AT_NIGHT_AFTER && NIGHT.contains(&hour))
        }
        Err(_) => true,
    }
}

fn local_hour(at: SystemTime) -> i32 {
    let Ok(at) = libc::time_t::try_from(seconds(at)) else {
        return 0;
    };
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&raw const at, &raw mut local) }.is_null() {
        return 0;
    }
    local.tm_hour
}

fn run_in_background() {
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_BACKGROUND, 0);
    }
}

struct Raised(Option<(libc::qos_class_t, c_int)>);

impl Raised {
    fn now() -> Self {
        let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
        let mut relative = 0;
        let read = unsafe {
            libc::pthread_get_qos_class_np(libc::pthread_self(), &raw mut class, &raw mut relative)
        };
        let raised = libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE;
        let unspecified = libc::qos_class_t::QOS_CLASS_UNSPECIFIED as u32;
        if read != 0 || class as u32 == unspecified || class as u32 >= raised as u32 {
            return Self(None);
        }
        unsafe { libc::pthread_set_qos_class_self_np(raised, 0) };
        Self(Some((class, relative)))
    }
}

impl Drop for Raised {
    fn drop(&mut self) {
        if let Some((class, relative)) = self.0 {
            unsafe { libc::pthread_set_qos_class_self_np(class, relative) };
        }
    }
}

fn run_promptly() {
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
}

fn never_download() {
    let set = unsafe { setiopolicy_np(MATERIALIZE_DATALESS_FILES, THIS_THREAD, MATERIALIZE_OFF) };
    if set != 0 {
        eprintln!(
            "Raiden could not keep its file index from downloading iCloud files: {}",
            std::io::Error::last_os_error()
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Root {
    Home,
    Drive,
}

impl Root {
    fn at(self) -> usize {
        match self {
            Self::Home => 0,
            Self::Drive => 1,
        }
    }

    fn flags(self) -> u32 {
        match self {
            Self::Home => NO_DEFER,
            Self::Drive => NO_DEFER | WATCH_ROOT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reading {
    Everything,
    ChangedSince(SystemTime),
}

struct Pass {
    reading: Reading,
    waiting: Vec<PathBuf>,
    blocked: HashSet<PathBuf>,
}

impl Pass {
    fn wants(&self, folder: &Path) -> bool {
        match self.reading {
            Reading::Everything => true,
            Reading::ChangedSince(since) => {
                if self.blocked.contains(folder) {
                    return true;
                }
                raiden_core::reads::item(folder);
                std::fs::metadata(folder)
                    .and_then(|found| found.modified())
                    .ok()
                    .is_none_or(|modified| modified >= since)
            }
        }
    }
}

struct Watch {
    index: Arc<Index>,
    home: String,
    streams: [StreamRef; 2],
    retired: Vec<StreamRef>,
    excluded: Vec<String>,
    timer: CFRunLoopTimerRef,
    source: CFRunLoopSourceRef,
    saved_to: PathBuf,
    stamp: Stamp,
    heard_at: [SystemTime; 2],
    replaying: [bool; 2],
    held: [HashMap<PathBuf, SystemTime>; 2],
    caught_up_at: [Option<Instant>; 2],
    launched_from: Option<SystemTime>,
    pass: Option<Pass>,
    slice: Duration,
    saved_at: Instant,
    saving: Option<JoinHandle<()>>,
    changed: bool,
    swept_at: SystemTime,
    hour_of: fn(SystemTime) -> i32,
    drive_watched: bool,
    stopped: bool,
}

fn seconds(at: SystemTime) -> u64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn merged(
    events: &[(String, u32, u64)],
    home: &str,
    root: &str,
    lost_since: SystemTime,
) -> Vec<(PathBuf, Option<SystemTime>)> {
    let mut wanted: HashMap<PathBuf, Option<SystemTime>> = HashMap::new();
    for (path, flags, _) in events {
        if flags & HISTORY_DONE != 0 {
            continue;
        }
        let path = path.trim_end_matches('/');
        let above_root =
            root.starts_with(path) && (path.is_empty() || root[path.len()..].starts_with('/'));
        let deep = if flags & ROOT_CHANGED != 0 {
            Some(SystemTime::UNIX_EPOCH)
        } else {
            (flags & LOST_TRACK != 0).then_some(lost_since)
        };
        let path = match (above_root, deep) {
            (true, Some(_)) => PathBuf::from(root),
            (true, None) => continue,
            (false, _) if !watched(path, home) => continue,
            (false, _) => PathBuf::from(path),
        };
        let known = wanted.entry(path).or_insert(deep);
        *known = match (*known, deep) {
            (Some(known), Some(new)) => Some(known.min(new)),
            (known, new) => known.or(new),
        };
    }
    wanted.into_iter().collect()
}

impl Watch {
    fn new(index: Arc<Index>, home: &str, saved_to: PathBuf, stamp: Stamp) -> Self {
        let heard_at = SystemTime::UNIX_EPOCH
            .checked_add(Duration::from_secs(stamp.at))
            .unwrap_or(SystemTime::UNIX_EPOCH);
        Self {
            index,
            home: home.to_owned(),
            streams: [std::ptr::null_mut(); 2],
            retired: Vec::new(),
            excluded: Vec::new(),
            timer: std::ptr::null_mut(),
            source: std::ptr::null_mut(),
            saved_to,
            stamp,
            heard_at: [heard_at; 2],
            replaying: [true; 2],
            held: [HashMap::new(), HashMap::new()],
            caught_up_at: [None; 2],
            launched_from: None,
            pass: None,
            slice: SLICE,
            saved_at: Instant::now(),
            saving: None,
            changed: false,
            swept_at: SystemTime::now(),
            hour_of: local_hour,
            drive_watched: true,
            stopped: false,
        }
    }

    fn took_in(&mut self, root: Root, events: &[(String, u32, u64)]) {
        let heard_at = SystemTime::now();
        let settled = if self.replaying[root.at()] {
            SystemTime::UNIX_EPOCH + Duration::from_secs(self.stamp.at)
        } else {
            self.heard_at[root.at()]
        };
        let lost_since = settled.checked_sub(SLACK).unwrap_or(SystemTime::UNIX_EPOCH);
        let mut replayed = false;
        let mut lost = false;
        for (_, flags, event) in events {
            lost |= flags & LOST_TRACK != 0;
            if flags & HISTORY_DONE != 0 {
                replayed |= self.replaying[root.at()];
                self.replaying[root.at()] = false;
            }
            if flags & HISTORY_DONE != 0 || *event == 0 {
                continue;
            }
            match root {
                Root::Home => self.stamp.home = *event,
                Root::Drive => self.stamp.drive = *event,
            }
        }
        let root_path = match root {
            Root::Home => self.home.clone(),
            Root::Drive => files::icloud_drive(&self.home),
        };
        for (path, deep) in merged(events, &self.home, &root_path, lost_since) {
            if root == Root::Home && path == Path::new(&self.home) {
                self.look_at_exclusions_soon();
            }
            match deep {
                None => self.changed |= self.index.refresh(&path, None, Dates::Forget),
                Some(since) => {
                    let held = self.held[root.at()].entry(path).or_insert(since);
                    *held = (*held).min(since);
                }
            }
        }
        self.catch_up(root);
        if lost {
            self.sweep_soon();
        }
        if replayed && root == Root::Home {
            self.launched();
        }
        self.heard_at[root.at()] = heard_at;
        self.look_around();
        if !self.replaying[Root::Home.at()]
            && (!self.replaying[Root::Drive.at()] || !self.drive_watched)
        {
            self.index.caught_up.store(true, Ordering::Relaxed);
        }
    }

    fn turn(&mut self) {
        self.catch_up(Root::Home);
        self.catch_up(Root::Drive);
        self.read_a_slice();
        self.look_around();
    }

    fn may_catch_up(&self, root: Root) -> bool {
        self.caught_up_at[root.at()].is_none_or(|at| at.elapsed() >= CAUGHT_UP_AT_MOST_EVERY)
    }

    fn catch_up(&mut self, root: Root) {
        if self.held[root.at()].is_empty() || !self.may_catch_up(root) {
            return;
        }
        self.caught_up_at[root.at()] = Some(Instant::now());
        for (path, since) in std::mem::take(&mut self.held[root.at()]) {
            self.changed |= self.index.refresh(&path, Some(since), Dates::Forget);
        }
    }

    fn sweep_soon(&mut self) {
        let Some(soon) = SystemTime::now().checked_sub(SWEPT_AT_NIGHT_AFTER) else {
            return;
        };
        if self.swept_at > soon {
            self.swept_at = soon;
            mark_swept(&self.saved_to, soon);
        }
    }

    fn due(&self) -> bool {
        let now = SystemTime::now();
        due(self.swept_at, now, (self.hour_of)(now))
    }

    fn launched(&mut self) {
        let Some(saved_at) = self.launched_from.take() else {
            return;
        };
        if self.pass.is_some() {
            return;
        }
        let reading = if self.due() {
            Reading::Everything
        } else {
            Reading::ChangedSince(
                saved_at
                    .checked_sub(SLACK)
                    .unwrap_or(SystemTime::UNIX_EPOCH),
            )
        };
        self.read_again(reading);
    }

    fn look_around(&mut self) {
        if self.pass.is_none() && !self.replaying[Root::Home.at()] && self.due() {
            self.read_again(Reading::Everything);
        }
        if self.changed && self.saved_at.elapsed() >= SAVED_AT_MOST_EVERY {
            self.save(None);
        }
    }

    fn read_again(&mut self, reading: Reading) {
        let mut waiting = Vec::new();
        if self.drive_watched {
            waiting.push(PathBuf::from(files::icloud_drive(&self.home)));
        }
        waiting.push(PathBuf::from(&self.home));
        let blocked = match reading {
            Reading::Everything => HashSet::new(),
            Reading::ChangedSince(_) => self
                .index
                .blocked()
                .into_iter()
                .map(PathBuf::from)
                .collect(),
        };
        self.pass = Some(Pass {
            reading,
            waiting,
            blocked,
        });
    }

    fn read_a_slice(&mut self) {
        let Some(pass) = self.pass.as_mut() else {
            return;
        };
        let started = Instant::now();
        while let Some(folder) = pass.waiting.pop() {
            if pass.wants(&folder) {
                self.changed |= self.index.refresh(&folder, None, Dates::KeepUnlessChanged);
            }
            pass.waiting.extend(self.index.folders_in(&folder));
            if started.elapsed() >= self.slice {
                break;
            }
        }
        if !pass.waiting.is_empty() {
            return;
        }
        let reading = pass.reading;
        self.pass = None;
        match reading {
            Reading::Everything => {
                self.swept_at = SystemTime::now();
                self.save(Some(self.swept_at));
            }
            Reading::ChangedSince(_) => self.save(None),
        }
    }

    fn wait(&self) -> Duration {
        if self.pass.is_some() {
            return BETWEEN_SLICES;
        }
        [Root::Home, Root::Drive]
            .into_iter()
            .filter(|root| !self.held[root.at()].is_empty())
            .map(|root| {
                self.caught_up_at[root.at()].map_or(Duration::ZERO, |at| {
                    CAUGHT_UP_AT_MOST_EVERY.saturating_sub(at.elapsed())
                })
            })
            .fold(LOOKED_AT_EVERY, Duration::min)
    }

    fn settled_at(&self) -> SystemTime {
        let now = SystemTime::now();
        let replayed_from = SystemTime::UNIX_EPOCH + Duration::from_secs(self.stamp.at);
        let streams = [Root::Home, Root::Drive].map(|root| {
            if self.replaying[root.at()] {
                replayed_from
            } else {
                now
            }
        });
        let held = self.held.iter().flat_map(HashMap::values).copied();
        let checking = match self.pass.as_ref().map(|pass| pass.reading) {
            Some(Reading::ChangedSince(since)) => Some(since),
            _ => None,
        };
        held.chain(checking)
            .chain(streams)
            .fold(now, SystemTime::min)
    }

    fn save(&mut self, swept: Option<SystemTime>) {
        self.stamp.at = seconds(self.settled_at());
        self.saved_at = Instant::now();
        self.changed = false;
        let Some(bytes) = self.index.snapshot(&self.stamp) else {
            return;
        };
        self.saved();
        let to = self.saved_to.clone();
        let saving = reading_thread(&format!("{THREAD} save"), move || {
            run_in_background();
            if stored(&bytes, &to)
                && let Some(at) = swept
            {
                mark_swept(&to, at);
            }
        });
        match saving {
            Ok(saving) => self.saving = Some(saving),
            Err(error) => eprintln!("Raiden could not save its file index: {error}"),
        }
    }

    fn saved(&mut self) {
        if let Some(saving) = self.saving.take() {
            let _ = saving.join();
        }
    }

    fn stop(&mut self) {
        self.saved();
        self.stopped = true;
        self.pass = None;
        self.held = [HashMap::new(), HashMap::new()];
        self.index.off();
        self.retire(Root::Home);
        self.retire(Root::Drive);
        if !self.timer.is_null() {
            unsafe { CFRunLoopTimerInvalidate(self.timer) };
        }
        if !self.source.is_null() {
            unsafe { CFRunLoopSourceInvalidate(self.source) };
        }
    }

    fn info(&mut self) -> *mut c_void {
        std::ptr::from_mut(self).cast()
    }

    fn root_path(&self, root: Root) -> String {
        match root {
            Root::Home => self.home.clone(),
            Root::Drive => files::icloud_drive(&self.home),
        }
    }

    fn start_stream(&mut self, root: Root, since: u64) -> bool {
        let left_out = match root {
            Root::Home => left_out(&self.home, &self.excluded),
            Root::Drive => Vec::new(),
        };
        let started = stream(
            self.info(),
            &self.root_path(root),
            since,
            &left_out,
            root.flags(),
        );
        if !run(started) {
            if !started.is_null() {
                self.retired.push(started);
                unsafe { FSEventStreamInvalidate(started) };
            }
            return false;
        }
        self.retire(root);
        self.streams[root.at()] = started;
        true
    }

    fn retire(&mut self, root: Root) {
        let stream = std::mem::replace(&mut self.streams[root.at()], std::ptr::null_mut());
        if !stream.is_null() {
            unsafe {
                FSEventStreamStop(stream);
                FSEventStreamInvalidate(stream);
            }
            self.retired.push(stream);
        }
    }

    fn begin(&mut self) -> bool {
        let withheld = self.index.withheld_as_listed();
        self.excluded = excluded_from_home(&self.home, &withheld);
        if !self.start_stream(Root::Home, self.stamp.home) {
            return false;
        }
        let drive = PathBuf::from(files::icloud_drive(&self.home));
        if withheld.iter().any(|kept| same_place(kept, &drive)) {
            self.drive_watched = false;
            self.replaying[Root::Drive.at()] = false;
        } else if !self.start_stream(Root::Drive, self.stamp.drive) {
            eprintln!("Raiden could not watch iCloud Drive, so Spotlight searches it.");
            self.drive_watched = false;
            self.replaying[Root::Drive.at()] = false;
            self.index.block(&drive);
        }
        true
    }

    fn obey(&mut self) {
        let mut wanted: Vec<(PathBuf, bool)> = Vec::new();
        let mut done = Vec::new();
        let mut stops = Vec::new();
        for order in self.index.take_orders() {
            match order {
                Order::Withhold(folder) => wanted.push((folder, false)),
                Order::Allow(folders, finished) => {
                    wanted.extend(folders.into_iter().map(|folder| (folder, true)));
                    done.push(finished);
                }
                Order::Stop(stopped) => stops.push(stopped),
            }
        }
        if !stops.is_empty() {
            self.stop();
            CFRunLoop::get_current().stop();
            for stopped in stops {
                let _ = stopped.send(());
            }
            return;
        }
        self.leave_out_withheld();
        let mut last = HashMap::new();
        for (at, (folder, _)) in wanted.iter().enumerate() {
            last.insert(folder.clone(), at);
        }
        let mut allowed = Vec::new();
        for (at, (folder, allow)) in wanted.into_iter().enumerate() {
            match (last[&folder] == at, allow) {
                (true, true) => allowed.push(folder),
                (true, false) => self.withhold(&folder),
                (false, false) => self.index.withheld_now(&folder),
                (false, true) => {}
            }
        }
        for folder in allowed {
            self.allow(&folder);
        }
        for finished in done {
            let _ = finished.send(());
        }
    }

    fn withhold(&mut self, folder: &Path) {
        if let Some(pass) = self.pass.as_mut() {
            pass.waiting
                .retain(|waiting| !protected::inside(waiting, folder));
        }
        for held in &mut self.held {
            held.retain(|waiting, _| !protected::inside(waiting, folder));
        }
        self.index.used.withhold(folder);
        self.index.change(|names| names.withhold(folder));
        self.index.withheld_now(folder);
        self.changed = true;
        if same_place(folder, Path::new(&files::icloud_drive(&self.home))) {
            self.retire(Root::Drive);
            self.drive_watched = false;
            self.replaying[Root::Drive.at()] = false;
        }
        self.leave_out_withheld();
    }

    fn allow(&mut self, folder: &Path) {
        if self.index.change(|names| names.allow(folder)).is_none() {
            return;
        }
        self.index.used.allow(folder);
        self.leave_out_withheld();
        let drive = files::icloud_drive(&self.home);
        if same_place(folder, Path::new(&drive)) && self.streams[Root::Drive.at()].is_null() {
            let now = unsafe { FSEventsGetCurrentEventId() };
            if self.start_stream(Root::Drive, now) {
                self.stamp.drive = now;
                self.drive_watched = true;
            } else {
                eprintln!("Raiden could not watch iCloud Drive, so Spotlight searches it.");
                self.index.block(folder);
                return;
            }
        }
        self.changed |= self.index.refresh(folder, None, Dates::Forget);
    }

    fn look_at_exclusions_soon(&self) {
        if !self.source.is_null() {
            unsafe { CFRunLoopSourceSignal(self.source) };
        }
    }

    fn leave_out_withheld(&mut self) {
        let excluded = excluded_from_home(&self.home, &self.index.withheld_as_listed());
        if excluded == self.excluded || self.streams[Root::Home.at()].is_null() {
            return;
        }
        let before = std::mem::replace(&mut self.excluded, excluded);
        if !self.start_stream(Root::Home, self.stamp.home) {
            eprintln!("Raiden could not change which folders it watches.");
            self.excluded = before;
        }
    }

    fn release(&mut self) {
        self.retire(Root::Home);
        self.retire(Root::Drive);
        for stream in self.retired.drain(..) {
            unsafe { FSEventStreamRelease(stream) };
        }
    }

    fn wake_later(&self) {
        if !self.timer.is_null() {
            let at = unsafe { CFAbsoluteTimeGetCurrent() } + self.wait().as_secs_f64();
            unsafe { CFRunLoopTimerSetNextFireDate(self.timer, at) };
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.release();
    }
}

fn guarded(watch: &mut Watch, work: impl FnOnce(&mut Watch)) {
    if watch.stopped {
        return;
    }
    if catch_unwind(AssertUnwindSafe(|| work(watch))).is_ok() {
        watch.wake_later();
        return;
    }
    let _ = writeln!(
        std::io::stderr(),
        "Raiden's file index failed, so file search uses Spotlight."
    );
    watch.stop();
}

extern "C" fn heard(
    stream: StreamRef,
    info: *mut c_void,
    count: usize,
    paths: *mut c_void,
    flags: *const u32,
    ids: *const u64,
) {
    let watch = unsafe { &mut *info.cast::<Watch>() };
    guarded(watch, |watch| {
        let paths = unsafe { std::slice::from_raw_parts(paths.cast::<*const c_char>(), count) };
        let flags = unsafe { std::slice::from_raw_parts(flags, count) };
        let ids = unsafe { std::slice::from_raw_parts(ids, count) };
        let events: Vec<(String, u32, u64)> = paths
            .iter()
            .zip(flags)
            .zip(ids)
            .map(|((path, flags), id)| {
                let path = unsafe { CStr::from_ptr(*path) }
                    .to_string_lossy()
                    .into_owned();
                (path, *flags, *id)
            })
            .collect();
        let root = if stream == watch.streams[Root::Drive.at()] {
            Root::Drive
        } else {
            Root::Home
        };
        watch.took_in(root, &events);
    });
}

extern "C" fn ticked(_: CFRunLoopTimerRef, info: *mut c_void) {
    let watch = unsafe { &mut *info.cast::<Watch>() };
    guarded(watch, Watch::turn);
}

extern "C" fn told(info: *const c_void) {
    let watch = unsafe { &mut *info.cast::<Watch>().cast_mut() };
    guarded(watch, Watch::obey);
}

fn under(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn watched(path: &str, home: &str) -> bool {
    under(path, &files::icloud_drive(home))
        || path
            .strip_prefix(home)
            .filter(|rest| rest.is_empty() || rest.starts_with('/'))
            .and_then(|rest| rest.trim_start_matches('/').split('/').next())
            .is_some_and(|first| first.is_empty() || files::listed(first, true))
}

fn excluded_from_home(home: &str, withheld: &[PathBuf]) -> Vec<String> {
    let mut excluded: Vec<String> = withheld
        .iter()
        .filter(|folder| folder.parent() == Some(Path::new(home)))
        .map(|folder| folder.to_string_lossy().into_owned())
        .collect();
    excluded.sort();
    excluded
}

fn left_out(home: &str, withheld: &[String]) -> Vec<String> {
    let mut left_out = vec![format!("{home}/Library")];
    left_out.extend(withheld.iter().take(MOST_EXCLUDED - 1).cloned());
    let hidden = std::fs::read_dir(home)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !files::listed(name, true) && name != "Library")
        .map(|name| format!("{home}/{name}"));
    left_out.extend(hidden.take(MOST_EXCLUDED - left_out.len()));
    left_out
}

fn strings(paths: &[String]) -> CFArray<CFString> {
    let strings: Vec<CFString> = paths.iter().map(|path| CFString::new(path)).collect();
    CFArray::from_CFTypes(&strings)
}

fn stream(info: *mut c_void, root: &str, since: u64, left_out: &[String], flags: u32) -> StreamRef {
    let context = StreamContext {
        version: 0,
        info,
        retain: std::ptr::null(),
        release: std::ptr::null(),
        describe: std::ptr::null(),
    };
    let roots = strings(&[root.to_owned()]);
    let stream = unsafe {
        FSEventStreamCreate(
            std::ptr::null(),
            heard,
            &raw const context,
            roots.as_concrete_TypeRef(),
            if since == 0 { SINCE_NOW } else { since },
            LATENCY,
            flags,
        )
    };
    if !stream.is_null() && !left_out.is_empty() {
        unsafe { FSEventStreamSetExclusionPaths(stream, strings(left_out).as_concrete_TypeRef()) };
    }
    stream
}

fn run(stream: StreamRef) -> bool {
    if stream.is_null() {
        return false;
    }
    unsafe {
        FSEventStreamScheduleWithRunLoop(
            stream,
            CFRunLoop::get_current().as_concrete_TypeRef(),
            kCFRunLoopDefaultMode,
        );
        FSEventStreamStart(stream) != 0
    }
}

fn follow(watch: Watch) {
    let watch = Box::into_raw(Box::new(watch));
    let info: *mut c_void = watch.cast();
    let mut context = CFRunLoopTimerContext {
        version: 0,
        info,
        retain: None,
        release: None,
        copyDescription: None,
    };
    let every = LOOKED_AT_EVERY.as_secs_f64();
    let timer = CFRunLoopTimer::new(
        unsafe { CFAbsoluteTimeGetCurrent() } + every,
        every,
        0,
        0,
        ticked,
        &raw mut context,
    );
    let mut told_context = CFRunLoopSourceContext {
        version: 0,
        info,
        retain: None,
        release: None,
        copyDescription: None,
        equal: None,
        hash: None,
        schedule: None,
        cancel: None,
        perform: told,
    };
    let source = unsafe { CFRunLoopSourceCreate(std::ptr::null(), 0, &raw mut told_context) };
    unsafe {
        (*watch).timer = timer.as_concrete_TypeRef();
        (*watch).source = source;
    }
    if unsafe { (*watch).begin() } {
        let run_loop = CFRunLoop::get_current();
        run_loop.add_timer(&timer, unsafe { kCFRunLoopDefaultMode });
        if !source.is_null() {
            unsafe {
                CFRunLoopAddSource(
                    run_loop.as_concrete_TypeRef(),
                    source,
                    kCFRunLoopDefaultMode,
                );
                (*watch).index.listen(Waker::new(source));
            }
        }
        CFRunLoop::run_current();
    } else {
        eprintln!("Raiden could not watch the home folder, so file search uses Spotlight.");
        unsafe { (*watch).index.off() };
    }
    drop(unsafe { Box::from_raw(watch) });
    if !source.is_null() {
        unsafe {
            CFRunLoopSourceInvalidate(source);
            CFRelease(source.cast());
        }
    }
}

fn recheck_access(names: &mut Names, home: &str) {
    for folder in protected(home) {
        names.recheck(Path::new(&folder));
    }
}

fn follow_choice(names: &mut Names, home: &str, withheld: &[PathBuf]) {
    for folder in Folder::ALL.iter().flat_map(|folder| folder.paths(home)) {
        if withheld.contains(&folder) {
            names.withhold(&folder);
        } else {
            names.allow(&folder);
        }
    }
}

fn keep_current(index: &Arc<Index>, home: &str, saved_to: PathBuf, withheld: &[PathBuf]) {
    run_in_background();
    clear_what_a_save_left(&saved_to);
    let history = history_of(home);
    let mut swept_at = swept_at(&saved_to);
    let now = unsafe { FSEventsGetCurrentEventId() };
    let (stamp, launched_from) = match read(&saved_to, home, &history, now) {
        Some((mut names, stamp)) => {
            follow_choice(&mut names, home, withheld);
            recheck_access(&mut names, home);
            index.set(Some(names));
            let saved_at = SystemTime::UNIX_EPOCH + Duration::from_secs(stamp.at);
            (stamp, Some(saved_at))
        }
        None => {
            let since = unsafe { FSEventsGetCurrentEventId() };
            let started = SystemTime::now();
            index.set(Some(Names::build_withholding(home, withheld)));
            index.built.store(true, Ordering::Relaxed);
            eprintln!(
                "Raiden indexed the home folder in {:?}.",
                started.elapsed().unwrap_or_default()
            );
            let stamp = Stamp {
                home: since,
                drive: since,
                at: seconds(started),
                history,
            };
            swept_at = SystemTime::now();
            if index.save(&stamp, &saved_to) {
                mark_swept(&saved_to, swept_at);
            }
            (stamp, None)
        }
    };
    let mut watch = Watch::new(Arc::clone(index), home, saved_to, stamp);
    watch.swept_at = swept_at;
    watch.launched_from = launched_from;
    run_promptly();
    follow(watch);
}

fn or_spotlight(index: &Index, work: impl FnOnce()) {
    if catch_unwind(AssertUnwindSafe(work)).is_err() {
        index.off();
    }
}

pub fn on_index_thread() -> bool {
    std::thread::current()
        .name()
        .is_some_and(|name| name.starts_with(THREAD))
}

pub fn real_home(home: &str) -> String {
    std::fs::canonicalize(home)
        .ok()
        .and_then(|home| home.to_str().map(str::to_owned))
        .unwrap_or_else(|| home.trim_end_matches('/').to_owned())
}

#[cfg(test)]
pub fn start(home: &str, state: &Path) -> Arc<Index> {
    start_withholding(home, state, Vec::new())
}

pub fn start_withholding(home: &str, state: &Path, withheld: Vec<PathBuf>) -> Arc<Index> {
    let index = Arc::new(Index::default());
    let kept = Arc::clone(&index);
    let home = real_home(home);
    let saved_to = state.join(SAVED);
    let started = reading_thread(THREAD, move || {
        or_spotlight(&kept, || keep_current(&kept, &home, saved_to, &withheld));
    });
    if let Err(error) = started {
        eprintln!("Raiden could not start its file index: {error}");
        index.off();
    }
    index
}

pub fn allow_in_background(index: &Index, folders: Vec<PathBuf>) -> Receiver<()> {
    let (done, finished) = std::sync::mpsc::channel();
    index.order(Order::Allow(folders, done));
    finished
}

pub fn keep_from_downloading() {
    never_download();
}

pub fn reading_thread<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> std::io::Result<JoinHandle<T>> {
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            never_download();
            work()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(names: &Names, stamp: &Stamp, to: &Path) -> std::io::Result<()> {
        let mut bytes = Vec::new();
        names.write(stamp, &mut bytes)?;
        put(&bytes, to)
    }

    #[test]
    fn only_changes_the_index_could_hold_are_taken_in() {
        let home = "/Users/me";
        for wanted in [
            "/Users/me",
            "/Users/me/",
            "/Users/me/Documents",
            "/Users/me/Code/raiden/src",
            "/Users/me/Library/Mobile Documents/com~apple~CloudDocs/Work",
        ] {
            assert!(watched(wanted, home), "{wanted}");
        }
        for ignored in [
            "/Users/me/Library/Caches/x",
            "/Users/me/.cache/x",
            "/Users/me/Applications/x",
            "/Users/me/Library/Mobile Documents/com~apple~Pages",
            "/Users/meg/Documents",
            "/Users/me/Library/Mobile Documents/com~apple~CloudDocsOld/x",
        ] {
            assert!(!watched(ignored, home), "{ignored}");
        }
    }

    #[test]
    fn library_and_hidden_folders_are_left_out_of_the_stream() {
        let home = std::env::temp_dir().join(format!("raiden-left-out-{}", std::process::id()));
        for folder in ["Library", ".cache", ".npm", "Documents"] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        let home_text = home.to_str().unwrap();
        let mut left = left_out(home_text, &[]);
        left.sort();
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(
            left,
            [
                format!("{home_text}/.cache"),
                format!("{home_text}/.npm"),
                format!("{home_text}/Library"),
            ]
        );
    }

    #[test]
    fn a_saved_index_is_used_only_for_the_same_home_and_event_history() {
        let home = std::env::temp_dir().join(format!("raiden-saved-{}", std::process::id()));
        std::fs::create_dir_all(home.join("Documents")).unwrap();
        std::fs::write(home.join("Documents/plan.txt"), "").unwrap();
        let home_text = home.to_str().unwrap().to_owned();
        let saved = home.join("names.idx");
        let stamp = Stamp {
            home: 42,
            drive: 40,
            at: 1_790_000_000,
            history: "A".to_owned(),
        };
        write(&Names::build(&home_text), &stamp, &saved).unwrap();
        assert!(read(&saved, &home_text, "A", u64::MAX).is_some_and(|(_, read)| read == stamp));
        assert!(read(&saved, &home_text, "B", u64::MAX).is_none());
        assert!(read(&saved, "/Users/someone-else", "A", u64::MAX).is_none());
        std::fs::write(&saved, b"broken").unwrap();
        assert!(read(&saved, &home_text, "A", u64::MAX).is_none());
        let _ = std::fs::remove_dir_all(&home);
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
    fn a_save_that_fails_leaves_nothing_half_written() {
        let scratch = Scratch::new("failed-save");
        let state = scratch.state();
        let saved = state.join(SAVED);
        std::fs::create_dir_all(saved.join("inside")).unwrap();
        assert!(put(b"index", &saved).is_err());
        assert_eq!(left_in(&state), [SAVED]);
    }

    #[test]
    fn what_earlier_saves_left_is_cleared_at_launch() {
        use std::os::unix::fs::symlink;
        let scratch = Scratch::new("save-leftovers");
        let state = scratch.state();
        let saved = state.join(SAVED);
        std::fs::create_dir_all(saved.join("inside")).unwrap();
        let own = format!("names.writing.{}", std::process::id());
        for name in [
            "names.writing.99999",
            "names.writing.1",
            "names.writing.notes",
            &own,
        ] {
            std::fs::write(state.join(name), b"half").unwrap();
        }
        clear_what_a_save_left(&saved);
        let mut kept = vec!["names.writing.1", "names.writing.notes", own.as_str()];
        kept.sort_unstable();
        assert_eq!(left_in(&state), kept);
        let elsewhere = scratch.0.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("keep.txt"), b"keep").unwrap();
        symlink(&elsewhere, &saved).unwrap();
        clear_what_a_save_left(&saved);
        assert!(std::fs::symlink_metadata(&saved).is_err());
        assert!(elsewhere.join("keep.txt").exists());
    }

    #[test]
    fn a_saved_index_that_is_a_folder_is_replaced_by_a_good_one() {
        let scratch = Scratch::new("saved-folder");
        scratch.file("Notes/kept.txt");
        let saved = scratch.state().join(SAVED);
        std::fs::create_dir_all(saved.join("inside")).unwrap();
        let index = start(&scratch.home(), &scratch.state());
        eventually(&index, "kept", true);
        let started = Instant::now();
        while !saved.is_file() && started.elapsed() < Duration::from_secs(15) {
            std::thread::sleep(Duration::from_millis(20));
        }
        index.stop(Duration::from_secs(5));
        assert!(
            Names::read(BufReader::new(File::open(&saved).unwrap())).is_ok(),
            "{:?}",
            left_in(&scratch.state())
        );
        assert_eq!(left_in(&scratch.state()), [SAVED, "names.swept"]);
    }

    #[test]
    fn the_boot_volume_has_an_event_history() {
        assert!(!history_of("/").is_empty());
        assert!(history_of("/no/such/folder").is_empty());
    }

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(label: &str) -> Self {
            let folder =
                std::env::temp_dir().join(format!("raiden-index-{label}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(folder.join("home")).unwrap();
            Self(folder.canonicalize().unwrap())
        }

        fn home(&self) -> String {
            self.0.join("home").to_str().unwrap().to_owned()
        }

        fn state(&self) -> PathBuf {
            self.0.join("state")
        }

        fn file(&self, relative: &str) {
            let path = self.0.join("home").join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, relative).unwrap();
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn eventually(index: &Index, query: &str, wanted: bool) -> Duration {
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

    #[test]
    fn a_new_file_is_found_moments_after_it_is_written() {
        let scratch = Scratch::new("live");
        scratch.file("Documents/existing.txt");
        let index = start(&scratch.home(), &scratch.state());
        eventually(&index, "existing", true);
        scratch.file("Documents/Projects/brand-new-raiden-file.md");
        let took = eventually(&index, "brand-new-raiden", true);
        eprintln!("a new file was found {took:?} after it was written");
        std::fs::remove_dir_all(scratch.0.join("home/Documents/Projects")).unwrap();
        eventually(&index, "brand-new-raiden", false);
    }

    #[test]
    fn changes_made_while_raiden_was_closed_are_caught_up_without_a_rescan() {
        let scratch = Scratch::new("replay");
        scratch.file("Documents/before.txt");
        scratch.file("Documents/doomed.txt");
        scratch.file("Elsewhere/Deep/only-in-the-saved-index.txt");
        let home = scratch.home();
        let names = Names::build(&home);
        std::fs::remove_file(
            scratch
                .0
                .join("home/Elsewhere/Deep/only-in-the-saved-index.txt"),
        )
        .unwrap();
        File::open(scratch.0.join("home/Elsewhere/Deep"))
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000))
            .unwrap();
        std::thread::sleep(Duration::from_secs(1));
        let now = unsafe { FSEventsGetCurrentEventId() };
        let stamp = Stamp {
            home: now,
            drive: now,
            at: seconds(SystemTime::now()),
            history: history_of(&home),
        };
        let saved = scratch.state().join("names.idx");
        write(&names, &stamp, &saved).unwrap();
        mark_swept(&saved, SystemTime::now());
        scratch.file("Documents/while-closed.txt");
        std::fs::remove_file(scratch.0.join("home/Documents/doomed.txt")).unwrap();
        scratch.file("Unrelated/after.txt");
        std::fs::remove_dir_all(scratch.0.join("home/Unrelated")).unwrap();
        std::thread::sleep(Duration::from_secs(2));
        let index = start(&home, &scratch.state());
        eventually(&index, "before", true);
        eventually(&index, "while-closed", true);
        eventually(&index, "doomed", false);
        assert!(
            index
                .search("only-in-the-saved", 10)
                .is_some_and(|found| found.hits.len() == 1),
            "the saved index was rebuilt instead of caught up"
        );
    }

    #[test]
    fn changes_deep_inside_accented_folders_are_seen() {
        let scratch = Scratch::new("accents");
        scratch.file("Música/Álbumes/Año 2026/viejo.txt");
        let index = start(&scratch.home(), &scratch.state());
        eventually(&index, "viejo", true);
        scratch.file("Música/Álbumes/Año 2026/canción-nueva.txt");
        eventually(&index, "cancion-nueva", true);
        std::fs::remove_file(scratch.0.join("home/Música/Álbumes/Año 2026/viejo.txt")).unwrap();
        eventually(&index, "viejo", false);
    }

    #[test]
    fn icloud_drive_is_watched_although_library_is_left_out() {
        let scratch = Scratch::new("icloud");
        let drive = "Library/Mobile Documents/com~apple~CloudDocs";
        scratch.file(&format!("{drive}/Work/old.key"));
        let index = start(&scratch.home(), &scratch.state());
        eventually(&index, "old.key", true);
        scratch.file(&format!("{drive}/Work/new-in-icloud.key"));
        eventually(&index, "new-in-icloud", true);
        scratch.file("Library/Caches/never-indexed.txt");
        std::thread::sleep(Duration::from_secs(4));
        assert!(
            index
                .search("never-indexed", 10)
                .is_some_and(|found| found.hits.is_empty())
        );
    }

    #[test]
    fn a_saved_index_last_read_in_full_over_a_week_ago_is_read_again() {
        let scratch = Scratch::new("weekly");
        scratch.file("Documents/kept.txt");
        scratch.file("Elsewhere/Deep/only-in-the-saved-index.txt");
        let home = scratch.home();
        let names = Names::build(&home);
        std::fs::remove_file(
            scratch
                .0
                .join("home/Elsewhere/Deep/only-in-the-saved-index.txt"),
        )
        .unwrap();
        std::thread::sleep(Duration::from_secs(1));
        let now = unsafe { FSEventsGetCurrentEventId() };
        let stamp = Stamp {
            home: now,
            drive: now,
            at: seconds(SystemTime::now()),
            history: history_of(&home),
        };
        let saved = scratch.state().join("names.idx");
        write(&names, &stamp, &saved).unwrap();
        mark_swept(
            &saved,
            SystemTime::now() - SWEPT_EVERY - Duration::from_secs(60),
        );
        assert!(due(swept_at(&saved), SystemTime::now(), 12));
        let index = start(&home, &scratch.state());
        eventually(&index, "kept", true);
        eventually(&index, "only-in-the-saved", false);
        let started = Instant::now();
        while due(swept_at(&saved), SystemTime::now(), 12)
            && started.elapsed() < Duration::from_secs(5)
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!due(swept_at(&saved), SystemTime::now(), 12));
    }

    #[test]
    fn a_running_index_reads_everything_again_once_a_week() {
        let scratch = Scratch::new("weekly-running");
        scratch.file("Documents/kept.txt");
        scratch.file("Elsewhere/Deep/missed.txt");
        let home = scratch.home();
        let mut watch = watch(&home);
        watch.saved_to = scratch.state().join("names.idx");
        watch.index.set(Some(Names::build(&home)));
        std::fs::remove_file(scratch.0.join("home/Elsewhere/Deep/missed.txt")).unwrap();
        watch.took_in(Root::Home, &[]);
        assert_eq!(
            watch
                .index
                .search("missed", 10)
                .map(|found| found.hits.len()),
            Some(1)
        );
        watch.swept_at = SystemTime::now() - SWEPT_EVERY;
        watch.replaying[Root::Home.at()] = true;
        watch.took_in(Root::Home, &[]);
        assert_eq!(
            watch
                .index
                .search("missed", 10)
                .map(|found| found.hits.len()),
            Some(1),
            "the weekly read ran before catching up"
        );
        watch.replaying[Root::Home.at()] = false;
        watch.took_in(Root::Home, &[]);
        read_through(&mut watch);
        assert_eq!(
            watch
                .index
                .search("missed", 10)
                .map(|found| found.hits.len()),
            Some(0)
        );
        assert!(!watch.due());
        assert!(!due(swept_at(&watch.saved_to), SystemTime::now(), 12));
        let (saved, _) = Names::read(BufReader::new(File::open(&watch.saved_to).unwrap())).unwrap();
        assert!(saved.search("missed", 10, &[]).is_empty());
    }

    #[test]
    fn a_withheld_folder_stays_unread_through_changes_catch_ups_and_full_reads() {
        let scratch = Scratch::new("withheld-watch");
        scratch.file("Documents/Taxes/secret-return.pdf");
        scratch.file("Code/app/notes.txt");
        let home = scratch.home();
        let documents = PathBuf::from(format!("{home}/Documents"));
        let reads = raiden_core::reads::Watch::new(&documents);
        let mut watch = watch(&home);
        watch.saved_to = scratch.state().join("names.idx");
        watch.index.set(Some(Names::build_withholding(
            &home,
            std::slice::from_ref(&documents),
        )));
        scratch.file("Documents/Taxes/new-secret.pdf");
        scratch.file("Documents/Fresh/fresh-secret.txt");
        watch.took_in(
            Root::Home,
            &[
                (format!("{home}/Documents/Taxes"), 0, 200),
                (format!("{home}/Documents"), MUST_SCAN_SUBDIRS, 201),
                (home.clone(), USER_DROPPED, 202),
            ],
        );
        watch.caught_up_at = [None; 2];
        watch.catch_up(Root::Home);
        watch.launched_from = Some(SystemTime::UNIX_EPOCH);
        watch.launched();
        read_through(&mut watch);
        watch.read_again(Reading::Everything);
        read_through(&mut watch);
        recheck_access(watch.index.names.write().unwrap().as_mut().unwrap(), &home);
        assert_eq!(found(&watch, "secret"), 0);
        assert_eq!(found(&watch, "notes"), 1);
        assert_eq!(watch.index.withheld(), [documents]);
        assert_eq!(reads.reads(), 0, "something inside Documents was read");
    }

    #[test]
    fn a_saved_index_forgets_what_it_held_in_a_folder_now_withheld() {
        let scratch = Scratch::new("withheld-saved");
        scratch.file("Desktop/old-secret.txt");
        scratch.file("Code/kept.txt");
        let home = scratch.home();
        let now = unsafe { FSEventsGetCurrentEventId() };
        let stamp = Stamp {
            home: now,
            drive: now,
            at: seconds(SystemTime::now()),
            history: history_of(&home),
        };
        let saved = scratch.state().join("names.idx");
        write(&Names::build(&home), &stamp, &saved).unwrap();
        mark_swept(&saved, SystemTime::now());
        let desktop = PathBuf::from(format!("{home}/Desktop"));
        let reads = raiden_core::reads::Watch::new(&desktop);
        let index = start_withholding(&home, &scratch.state(), vec![desktop.clone()]);
        eventually(&index, "kept", true);
        assert!(index.search("old-secret", 10).unwrap().hits.is_empty());
        assert_eq!(index.withheld(), [desktop]);
        assert_eq!(reads.reads(), 0, "something inside Desktop was read");
    }

    #[test]
    fn the_running_index_reads_a_withheld_folder_only_once_it_is_allowed() {
        let scratch = Scratch::new("withheld-live");
        scratch.file("Documents/secret.txt");
        scratch.file("Code/kept.txt");
        let home = scratch.home();
        let documents = PathBuf::from(format!("{home}/Documents"));
        let reads = raiden_core::reads::Watch::new(&documents);
        let index = start_withholding(&home, &scratch.state(), vec![documents.clone()]);
        eventually(&index, "kept", true);
        scratch.file("Documents/written-later-secret.txt");
        scratch.file("Code/written-later-kept.txt");
        eventually(&index, "written-later-kept", true);
        std::thread::sleep(Duration::from_millis(1500));
        assert!(index.search("secret", 10).unwrap().hits.is_empty());
        while index.used.busy() {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(reads.reads(), 0, "something inside Documents was read");
        let finished = allow_in_background(&index, vec![documents]);
        assert!(finished.recv_timeout(Duration::from_secs(15)).is_ok());
        assert_eq!(found_in(&index, "written-later-secret"), 1);
        assert!(index.withheld().is_empty());
    }

    fn found_in(index: &Index, query: &str) -> usize {
        index.search(query, 10).map_or(0, |found| found.hits.len())
    }

    #[test]
    fn changes_are_taken_in_at_utility_priority_so_a_busy_mac_cannot_starve_them() {
        let scratch = Scratch::new("promptly");
        scratch.file("Notes/old.md");
        let home = scratch.home();
        let index = start(&home, &scratch.state());
        eventually(&index, "old", true);
        let notes = PathBuf::from(format!("{home}/Notes"));
        let (seen, priority) = std::sync::mpsc::channel();
        let seen = Mutex::new(seen);
        *index.before_listing.lock().unwrap() = Some(Arc::new(move |path: &Path| {
            if path == notes {
                let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
                let mut relative = 0;
                unsafe {
                    libc::pthread_get_qos_class_np(
                        libc::pthread_self(),
                        &raw mut class,
                        &raw mut relative,
                    );
                }
                let _ = seen.lock().unwrap().send(class as u32);
            }
        }));
        scratch.file("Notes/new.md");
        let class = priority.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(class, libc::qos_class_t::QOS_CLASS_UTILITY as u32);
    }

    fn quality_of_service() -> u32 {
        let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
        let mut relative = 0;
        unsafe {
            libc::pthread_get_qos_class_np(libc::pthread_self(), &raw mut class, &raw mut relative);
        }
        class as u32
    }

    #[test]
    fn the_index_is_changed_at_the_highest_priority_and_then_drops_back() {
        let scratch = Scratch::new("raised");
        let index = Arc::new(Index::holding(Names::new(&scratch.home())));
        let (during, after) = std::thread::spawn(move || {
            run_promptly();
            let during = index.change(|_| quality_of_service());
            (during, quality_of_service())
        })
        .join()
        .unwrap();
        assert_eq!(
            during,
            Some(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE as u32)
        );
        assert_eq!(after, libc::qos_class_t::QOS_CLASS_UTILITY as u32);
    }

    fn found_all(index: &Index, query: &str) -> usize {
        index
            .search(query, 5000)
            .map_or(0, |found| found.hits.len())
    }

    #[test]
    fn a_search_during_a_big_change_finds_part_of_it_without_waiting_for_the_rest() {
        let scratch = Scratch::new("steps");
        for at in 0..200 {
            scratch.file(&format!("Big/old-{at:03}.txt"));
        }
        let home = scratch.home();
        let index = Arc::new(Index::holding(Names::build(&home)));
        for at in 0..100 {
            std::fs::remove_file(format!("{home}/Big/old-{at:03}.txt")).unwrap();
        }
        for at in 0..300 {
            scratch.file(&format!("Big/new-{at:03}.txt"));
        }
        index.step.store(64, Ordering::Relaxed);
        let seen = Arc::new(Mutex::new(Vec::new()));
        {
            let seen = Arc::clone(&seen);
            let looking = Arc::downgrade(&index);
            *index.between_steps.lock().unwrap() = Some(Arc::new(move || {
                let index = looking.upgrade().unwrap();
                let found = (found_all(&index, "old-"), found_all(&index, "new-"));
                seen.lock().unwrap().push(found);
            }));
        }
        assert!(index.refresh(&PathBuf::from(format!("{home}/Big")), None, Dates::Forget));
        let seen = seen.lock().unwrap().clone();
        assert!(
            seen.iter().any(|(_, new)| (1..300).contains(new)),
            "no search ran while the change was half done: {seen:?}"
        );
        assert!(
            seen.iter().all(|(old, new)| *new == 0 || *old == 100),
            "a step showed new names beside ones already gone: {seen:?}"
        );
        assert_eq!(found_all(&index, "old-"), 100);
        assert_eq!(found_all(&index, "new-"), 300);
    }

    #[test]
    fn a_compaction_is_built_while_searches_go_on() {
        let scratch = Scratch::new("compacting");
        for at in 0..40 {
            scratch.file(&format!("Temp/file {at}.txt"));
        }
        scratch.file("Keep/kept.txt");
        let home = scratch.home();
        let index = Arc::new(Index::holding(Names::build(&home)));
        let generation = index.with(Names::generation).unwrap();
        std::fs::remove_dir_all(format!("{home}/Temp")).unwrap();
        let (answered, answers) = std::sync::mpsc::channel();
        {
            let looking = Arc::downgrade(&index);
            let answered = Mutex::new(answered);
            *index.while_compacting.lock().unwrap() = Some(Arc::new(move || {
                let index = looking.upgrade().unwrap();
                let (found, finding) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = found.send(found_in(&index, "kept"));
                });
                let searched = finding.recv_timeout(Duration::from_secs(1));
                let _ = answered.lock().unwrap().send(searched);
            }));
        }
        index.refresh(Path::new(&home), None, Dates::Forget);
        assert_eq!(
            answers.recv_timeout(Duration::from_secs(5)),
            Ok(Ok(1)),
            "the search waited for the compaction"
        );
        assert!(index.with(Names::generation).unwrap() > generation);
        assert_eq!(found_in(&index, "kept"), 1);
        assert_eq!(found_in(&index, "file"), 0);
    }

    fn pause_listing(index: &Index, folder: PathBuf) -> (Receiver<()>, Sender<()>) {
        let (entered, entering) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let entered = Mutex::new(entered);
        let released = Mutex::new(released);
        *index.before_listing.lock().unwrap() = Some(Arc::new(move |path: &Path| {
            if path == folder {
                let _ = entered.lock().unwrap().send(());
                let _ = released.lock().unwrap().recv();
            }
        }));
        (entering, release)
    }

    #[test]
    fn a_folder_allowed_while_a_refresh_reads_the_disk_is_read_after_it_by_the_watcher() {
        let scratch = Scratch::new("allow-race");
        let count = 30;
        scratch.file("Notes/old.md");
        for at in 0..count {
            scratch.file(&format!("Documents/doc {at}.txt"));
        }
        for at in 0..count + 4 {
            scratch.file(&format!("Junk/junk {at}.txt"));
        }
        let home = scratch.home();
        let documents = PathBuf::from(format!("{home}/Documents"));
        let notes = PathBuf::from(format!("{home}/Notes"));
        let mut watch = watch(&home);
        let index = Arc::clone(&watch.index);
        let mut names = Names::build(&home);
        names.block(&documents);
        index.set(Some(names));
        std::fs::remove_dir_all(scratch.0.join("home/Junk")).unwrap();
        index.refresh(Path::new(&home), None, Dates::Forget);
        let generation = index.with(Names::generation).unwrap();
        scratch.file("Notes/new.md");
        let (entered, release) = pause_listing(&index, notes.clone());
        let refreshing = {
            let index = Arc::clone(&index);
            std::thread::spawn(move || index.refresh(&notes, None, Dates::Forget))
        };
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        let finished = {
            let index = Arc::clone(&index);
            std::thread::spawn(move || allow_in_background(&index, vec![documents]))
                .join()
                .unwrap()
        };
        std::thread::sleep(Duration::from_millis(200));
        let before_the_watcher = index.with(Names::generation).unwrap();
        release.send(()).unwrap();
        let refreshed = refreshing.join();
        watch.obey();
        assert!(refreshed.is_ok_and(|changed| changed));
        assert_eq!(before_the_watcher, generation);
        assert!(finished.recv_timeout(Duration::from_secs(5)).is_ok());
        let new = index.search("new.md", 10).unwrap();
        let paths: Vec<&str> = new.hits.iter().map(|hit| hit.path.as_str()).collect();
        assert_eq!(paths, [format!("{home}/Notes/new.md")]);
        assert_eq!(found_in(&index, "old.md"), 1);
        assert_eq!(index.search("doc", 100).unwrap().hits.len(), count + 1);
        assert!(
            index.with(Names::generation).unwrap() > generation,
            "the allow did not compact the index"
        );
    }

    #[test]
    fn a_search_never_waits_for_a_refresh_reading_the_disk_or_an_allow_waiting_its_turn() {
        let scratch = Scratch::new("slow-listing");
        scratch.file("Notes/old-note.md");
        scratch.file("Documents/plan.txt");
        let home = scratch.home();
        let documents = PathBuf::from(format!("{home}/Documents"));
        let notes = PathBuf::from(format!("{home}/Notes"));
        let mut watch = watch(&home);
        let index = Arc::clone(&watch.index);
        index.set(Some(Names::build_withholding(
            &home,
            std::slice::from_ref(&documents),
        )));
        scratch.file("Notes/new-note.md");
        let (entered, release) = pause_listing(&index, notes.clone());
        let refreshing = {
            let index = Arc::clone(&index);
            std::thread::spawn(move || index.refresh(&notes, None, Dates::Forget))
        };
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        let unlocked = index.names.try_write().is_ok();
        let asked = Instant::now();
        let finished = allow_in_background(&index, vec![documents]);
        let allow_took = asked.elapsed();
        std::thread::sleep(Duration::from_millis(100));
        let (answer, answered) = std::sync::mpsc::channel();
        {
            let index = Arc::clone(&index);
            std::thread::spawn(move || {
                let _ = answer.send(found_in(&index, "old-note"));
            });
        }
        let searched = answered.recv_timeout(Duration::from_secs(1));
        release.send(()).unwrap();
        refreshing.join().unwrap();
        assert!(
            unlocked,
            "the refresh held the index while reading the disk"
        );
        assert!(allow_took < Duration::from_millis(100), "{allow_took:?}");
        assert_eq!(searched, Ok(1), "the search waited");
        watch.obey();
        assert!(finished.recv_timeout(Duration::from_secs(5)).is_ok());
        assert_eq!(found_in(&index, "new-note"), 1);
        assert_eq!(found_in(&index, "plan.txt"), 1);
    }

    #[test]
    fn a_folder_withheld_while_a_read_has_its_subfolders_queued_is_never_read_again() {
        let scratch = Scratch::new("withhold-queued");
        for folder in ["A", "B", "C"] {
            scratch.file(&format!("Documents/{folder}/Deep/secret.txt"));
        }
        scratch.file("Code/kept.txt");
        let home = scratch.home();
        let documents = PathBuf::from(format!("{home}/Documents"));
        let mut watch = watch(&home);
        watch.drive_watched = false;
        watch.index.set(Some(Names::build(&home)));
        watch.slice = Duration::ZERO;
        watch.read_again(Reading::ChangedSince(SystemTime::UNIX_EPOCH));
        while !watch.pass.as_ref().is_some_and(|pass| {
            pass.waiting
                .iter()
                .any(|path| path.parent() == Some(&documents))
        }) {
            watch.read_a_slice();
        }
        watch.held[Root::Home.at()].insert(documents.join("A"), SystemTime::UNIX_EPOCH);
        let reads = raiden_core::reads::Watch::new(&documents);
        watch.index.withhold(&documents);
        watch.obey();
        watch.caught_up_at = [None; 2];
        read_through(&mut watch);
        watch.catch_up(Root::Home);
        while watch.index.used.busy() {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(reads.reads(), 0, "something inside Documents was read");
        assert_eq!(found(&watch, "secret"), 0);
        assert_eq!(found(&watch, "kept"), 1);
    }

    #[test]
    fn stopping_the_index_waits_for_the_save_in_flight() {
        let scratch = Scratch::new("stop-saving");
        scratch.file("Notes/a.md");
        let home = scratch.home();
        let mut watch = watch(&home);
        watch.saved_to = scratch.state().join("names.idx");
        watch.index.set(Some(Names::build(&home)));
        watch.save(None);
        assert!(watch.saving.is_some());
        let stopping = {
            let index = Arc::clone(&watch.index);
            std::thread::spawn(move || index.stop(Duration::from_secs(5)))
        };
        while watch.index.orders().waiting.is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
        watch.obey();
        stopping.join().unwrap();
        assert!(watch.saving.is_none(), "the save was still running");
        assert!(watch.saved_to.exists());
        assert!(watch.index.search("a.md", 10).is_none());
        let started = Instant::now();
        watch.index.stop(Duration::from_secs(5));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn a_running_index_stops_when_asked() {
        let scratch = Scratch::new("stop-running");
        scratch.file("Notes/a.md");
        let index = start(&scratch.home(), &scratch.state());
        eventually(&index, "a.md", true);
        let started = Instant::now();
        index.stop(Duration::from_secs(10));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(index.search("a.md", 10).is_none());
    }

    #[test]
    fn a_folder_allowed_and_withheld_in_one_batch_is_only_withheld_and_never_read() {
        let scratch = Scratch::new("allow-then-withhold");
        scratch.file("Documents/Taxes/secret.pdf");
        scratch.file("Code/kept.txt");
        let home = scratch.home();
        let documents = PathBuf::from(format!("{home}/Documents"));
        let mut watch = watch(&home);
        watch.index.set(Some(Names::build_withholding(
            &home,
            std::slice::from_ref(&documents),
        )));
        let reads = raiden_core::reads::Watch::new(&documents);
        let finished = allow_in_background(&watch.index, vec![documents.clone()]);
        watch.index.withhold(&documents);
        watch.obey();
        assert!(finished.recv_timeout(Duration::from_secs(5)).is_ok());
        while watch.index.used.busy() {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(reads.reads(), 0, "something inside Documents was read");
        assert_eq!(watch.index.withheld(), std::slice::from_ref(&documents));
        assert_eq!(found(&watch, "secret"), 0);
        let finished = allow_in_background(&watch.index, vec![documents]);
        watch.obey();
        assert!(finished.recv_timeout(Duration::from_secs(5)).is_ok());
        assert_eq!(found(&watch, "secret"), 1);
    }

    #[test]
    fn a_folder_withheld_from_another_thread_leaves_answers_at_once_and_only_the_watcher_drops_it()
    {
        let scratch = Scratch::new("withhold-order");
        scratch.file("Documents/secret-plan.txt");
        scratch.file("Code/kept.txt");
        let home = scratch.home();
        let documents = PathBuf::from(format!("{home}/Documents"));
        let mut watch = watch(&home);
        let index = Arc::clone(&watch.index);
        index.set(Some(Names::build(&home)));
        {
            let index = Arc::clone(&index);
            let documents = documents.clone();
            std::thread::spawn(move || index.withhold(&documents))
                .join()
                .unwrap();
        }
        assert!(index.applied_withheld().is_empty());
        let found = index.search("secret-plan", 10).unwrap();
        assert!(found.hits.is_empty());
        assert_eq!(*found.blocked, [documents.to_str().unwrap()]);
        assert_eq!(index.withheld(), [documents.as_path()]);
        watch.obey();
        assert_eq!(index.applied_withheld(), [documents.as_path()]);
        assert!(index.withholding().is_empty());
        assert_eq!(index.withheld(), [documents]);
        assert_eq!(found_in(&index, "secret-plan"), 0);
        assert_eq!(found_in(&index, "kept"), 1);
    }

    #[test]
    fn asking_an_index_that_is_off_never_waits() {
        let index = Index::default();
        index.set(Some(Names::new("/Users/me")));
        index.off();
        let finished = allow_in_background(&index, vec![PathBuf::from("/Users/me/Documents")]);
        assert_eq!(
            finished.recv_timeout(Duration::from_secs(1)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        );
        index.withhold(Path::new("/Users/me/Desktop"));
        assert!(index.withheld().is_empty());
        assert!(index.take_orders().is_empty());
    }

    #[test]
    fn a_full_read_of_unchanged_folders_reads_no_last_used_dates_again() {
        let scratch = Scratch::new("dates-kept");
        scratch.file("A/Deep/a.txt");
        scratch.file("B/b.txt");
        scratch.file("C/c.txt");
        let home = scratch.home();
        let mut watch = watch(&home);
        watch.saved_to = scratch.state().join("names.idx");
        watch.index.set(Some(Names::build(&home)));
        let before = watch.index.used.reads_queued();
        watch.read_again(Reading::Everything);
        read_through(&mut watch);
        assert_eq!(watch.index.used.reads_queued(), before);
        scratch.file("B/new.txt");
        watch.read_again(Reading::Everything);
        read_through(&mut watch);
        assert_eq!(watch.index.used.reads_queued(), before + 1);
        assert_eq!(found(&watch, "new.txt"), 1);
    }

    #[test]
    fn a_quiet_stream_counts_as_settled_once_its_replay_is_done() {
        let mut watch = watch("/Users/me");
        let long_ago = SystemTime::now() - Duration::from_secs(3600);
        watch.stamp.at = seconds(long_ago);
        watch.heard_at = [SystemTime::now(), long_ago];
        let checked = SystemTime::now();
        assert!(watch.settled_at() >= checked - Duration::from_secs(1));
        watch.replaying[Root::Drive.at()] = true;
        assert_eq!(seconds(watch.settled_at()), seconds(long_ago));
    }

    #[test]
    fn withheld_folders_are_left_out_before_hidden_ones() {
        let home = std::env::temp_dir().join(format!("raiden-left-first-{}", std::process::id()));
        std::fs::create_dir_all(home.join("Library")).unwrap();
        for at in 0..12 {
            std::fs::create_dir_all(home.join(format!(".hidden-{at}"))).unwrap();
        }
        let home_text = home.to_str().unwrap();
        let documents = format!("{home_text}/Documents");
        let left = left_out(home_text, std::slice::from_ref(&documents));
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(left.len(), MOST_EXCLUDED);
        assert_eq!(left[..2], [format!("{home_text}/Library"), documents]);
    }

    #[test]
    fn withheld_folders_are_left_out_of_the_streams_until_they_are_allowed() {
        let scratch = Scratch::new("streams");
        let drive_files = "Library/Mobile Documents/com~apple~CloudDocs";
        scratch.file("Documents/a.txt");
        scratch.file("Code/b.txt");
        scratch.file(&format!("{drive_files}/in-the-drive.txt"));
        let home = scratch.home();
        let documents = PathBuf::from(format!("{home}/Documents"));
        let drive = PathBuf::from(files::icloud_drive(&home));
        let mut watch = watch(&home);
        watch.index.set(Some(Names::build_withholding(
            &home,
            &[documents.clone(), drive.clone()],
        )));
        assert!(watch.begin());
        assert_eq!(watch.excluded, [documents.to_str().unwrap()]);
        assert!(watch.streams[Root::Drive.at()].is_null());
        let first = watch.streams[Root::Home.at()];
        assert!(!first.is_null());
        let finished = allow_in_background(&watch.index, vec![drive.clone(), documents.clone()]);
        watch.obey();
        assert!(finished.recv_timeout(Duration::from_secs(5)).is_ok());
        assert!(watch.excluded.is_empty());
        assert_ne!(watch.streams[Root::Home.at()], first);
        assert!(!watch.streams[Root::Drive.at()].is_null());
        assert!(watch.drive_watched);
        assert_eq!(found(&watch, "in-the-drive"), 1);
        watch.index.withhold(&drive);
        watch.index.withhold(&documents);
        watch.obey();
        assert!(watch.streams[Root::Drive.at()].is_null());
        assert!(!watch.drive_watched);
        assert_eq!(watch.excluded, [documents.to_str().unwrap()]);
        assert_eq!(found(&watch, "in-the-drive"), 0);
    }

    fn watch(home: &str) -> Watch {
        let stamp = Stamp {
            home: 100,
            drive: 100,
            at: 1,
            history: String::new(),
        };
        let mut watch = Watch::new(
            Arc::default(),
            home,
            PathBuf::from("/nonexistent/names.idx"),
            stamp,
        );
        watch.heard_at = [SystemTime::now(); 2];
        watch.replaying = [false; 2];
        watch.hour_of = |_| 12;
        watch
    }

    fn read_through(watch: &mut Watch) {
        while watch.pass.is_some() {
            watch.turn();
        }
        watch.saved();
    }

    #[test]
    fn each_stream_remembers_only_its_own_progress() {
        let mut watch = watch("/Users/me");
        watch.took_in(Root::Home, &[("/Users/me/Documents".to_owned(), 0, 500)]);
        assert_eq!((watch.stamp.home, watch.stamp.drive), (500, 100));
        let drive = files::icloud_drive("/Users/me");
        watch.took_in(Root::Drive, &[(drive, 0, 450)]);
        assert_eq!((watch.stamp.home, watch.stamp.drive), (500, 450));
    }

    #[test]
    fn progress_follows_the_stream_even_when_its_ids_wrap_or_the_change_is_ignored() {
        let mut watch = watch("/Users/me");
        watch.took_in(Root::Home, &[("/Users/me/.cache".to_owned(), 0, 900)]);
        assert_eq!(watch.stamp.home, 900);
        watch.took_in(Root::Home, &[("/Users/me".to_owned(), IDS_WRAPPED, 3)]);
        assert_eq!(watch.stamp.home, 3);
        watch.took_in(Root::Home, &[(String::new(), HISTORY_DONE, 0)]);
        assert_eq!(watch.stamp.home, 3);
    }

    #[test]
    fn a_batch_refreshes_each_folder_once_and_keeps_folders_reported_beside_a_deep_check() {
        let lost = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let events = [
            ("/Users/me/Downloads".to_owned(), 0, 1),
            ("/Users/me/Downloads/".to_owned(), 0, 2),
            ("/Users/me/Code/app/src".to_owned(), 0, 3),
            ("/Users/me/Code".to_owned(), MUST_SCAN_SUBDIRS, 4),
            ("/Users/me/Code/app".to_owned(), 0, 5),
            ("/Users/me/.cache/x".to_owned(), MUST_SCAN_SUBDIRS, 6),
            (String::new(), HISTORY_DONE, 0),
        ];
        let mut wanted = merged(&events, "/Users/me", "/Users/me", lost);
        wanted.sort();
        assert_eq!(
            wanted,
            [
                (PathBuf::from("/Users/me/Code"), Some(lost)),
                (PathBuf::from("/Users/me/Code/app"), None),
                (PathBuf::from("/Users/me/Code/app/src"), None),
                (PathBuf::from("/Users/me/Downloads"), None),
            ]
        );
    }

    #[test]
    fn a_changed_icloud_root_is_read_again_whole() {
        let drive = files::icloud_drive("/Users/me");
        let wanted = merged(
            &[(drive.clone(), ROOT_CHANGED, 0)],
            "/Users/me",
            &drive,
            SystemTime::now(),
        );
        assert_eq!(
            wanted,
            [(PathBuf::from(&drive), Some(SystemTime::UNIX_EPOCH))]
        );
        let mut watch = watch("/Users/me");
        watch.took_in(Root::Drive, &[(drive, ROOT_CHANGED, 0)]);
        assert_eq!(watch.stamp.drive, 100);
    }

    #[test]
    fn a_saved_index_rechecks_protected_folders_before_it_is_used() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new("recheck");
        scratch.file("Documents/secret.txt");
        let home = scratch.home();
        let mut names = Names::build(&home);
        let documents = scratch.0.join("home/Documents");
        std::fs::set_permissions(&documents, std::fs::Permissions::from_mode(0o000)).unwrap();
        recheck_access(&mut names, &home);
        std::fs::set_permissions(&documents, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(names.blocked(), [documents.to_str().unwrap()]);
    }

    #[test]
    fn at_most_eight_folders_are_left_out_and_library_is_always_one() {
        let home = std::env::temp_dir().join(format!("raiden-many-hidden-{}", std::process::id()));
        std::fs::create_dir_all(home.join("Library")).unwrap();
        for at in 0..12 {
            std::fs::create_dir_all(home.join(format!(".hidden-{at}"))).unwrap();
        }
        let home_text = home.to_str().unwrap();
        let left = left_out(home_text, &[]);
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(left.len(), MOST_EXCLUDED);
        assert_eq!(left[0], format!("{home_text}/Library"));
    }

    #[test]
    fn saving_replaces_the_index_whole_and_leaves_nothing_half_written() {
        let scratch = Scratch::new("save");
        scratch.file("Documents/a.txt");
        let home = scratch.home();
        let saved = scratch.state().join("names.idx");
        let stamp = Stamp {
            home: 1,
            drive: 1,
            at: 1,
            history: "A".to_owned(),
        };
        write(&Names::build(&home), &stamp, &saved).unwrap();
        scratch.file("Documents/b.txt");
        write(&Names::build(&home), &stamp, &saved).unwrap();
        let (names, _) = read(&saved, &home, "A", u64::MAX).unwrap();
        assert_eq!(names.search("b.txt", 10, &[]).len(), 1);
        let left: Vec<_> = std::fs::read_dir(scratch.state())
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(left, ["names.idx"]);
    }

    #[test]
    fn a_lost_track_event_during_replay_reads_again_everything_since_the_saved_index() {
        let scratch = Scratch::new("replay-lost");
        scratch.file("Code/app/src/old.rs");
        let home = scratch.home();
        let mut watch = watch(&home);
        watch.index.set(Some(Names::build(&home)));
        scratch.file("Code/app/src/added-while-closed.rs");
        watch.stamp.at = seconds(SystemTime::now()) - 3600;
        watch.heard_at = [SystemTime::now() + Duration::from_secs(3600); 2];
        watch.replaying = [true; 2];
        let code = format!("{home}/Code");
        watch.took_in(Root::Home, &[(code, MUST_SCAN_SUBDIRS, 500)]);
        let found = watch.index.search("added-while-closed", 10).unwrap();
        assert_eq!(found.hits.len(), 1);
    }

    #[test]
    fn the_end_of_a_replay_is_remembered_per_stream() {
        let mut watch = watch("/Users/me");
        watch.replaying = [true; 2];
        watch.took_in(Root::Drive, &[(String::new(), HISTORY_DONE, 0)]);
        assert_eq!(watch.replaying, [true, false]);
    }

    #[test]
    fn a_saved_index_from_an_unknown_event_history_is_never_used() {
        let scratch = Scratch::new("no-history");
        let home = scratch.home();
        let saved = scratch.state().join("names.idx");
        let stamp = Stamp {
            home: 1,
            drive: 1,
            at: 1,
            history: String::new(),
        };
        write(&Names::build(&home), &stamp, &saved).unwrap();
        assert!(read(&saved, &home, "", u64::MAX).is_none());
    }

    #[test]
    fn every_folder_raiden_cannot_read_is_left_to_spotlight() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new("protected");
        scratch.file("Documents/Taxes/a.pdf");
        scratch.file("Code/pgdata/x");
        let home = scratch.home();
        let mut names = Names::build(&home);
        for folder in ["Documents/Taxes", "Code/pgdata"] {
            let path = scratch.0.join("home").join(folder);
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
            names.refresh(&path, None);
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let index = Index::default();
        index.set(Some(names));
        let mut blocked = index.search("anything", 1).unwrap().blocked.to_vec();
        blocked.sort();
        assert_eq!(
            blocked,
            [
                format!("{home}/Code/pgdata"),
                format!("{home}/Documents/Taxes")
            ]
        );
    }

    #[test]
    fn dropped_events_reported_above_a_stream_read_its_whole_root_again() {
        let lost = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let drive = files::icloud_drive("/Users/me");
        for above in ["/", "/Users", "/Users/me/Library"] {
            let wanted = merged(
                &[(above.to_owned(), KERNEL_DROPPED | MUST_SCAN_SUBDIRS, 9)],
                "/Users/me",
                &drive,
                lost,
            );
            assert_eq!(wanted, [(PathBuf::from(&drive), Some(lost))], "{above}");
        }
        let home = merged(
            &[("/".to_owned(), USER_DROPPED, 9)],
            "/Users/me",
            "/Users/me",
            lost,
        );
        assert_eq!(home, [(PathBuf::from("/Users/me"), Some(lost))]);
        assert!(merged(&[("/".to_owned(), 0, 9)], "/Users/me", "/Users/me", lost).is_empty());
        assert!(
            merged(
                &[("/Users/meg".to_owned(), MUST_SCAN_SUBDIRS, 9)],
                "/Users/me",
                "/Users/me",
                lost
            )
            .is_empty()
        );
    }

    #[test]
    fn twenty_thousand_events_in_one_batch_merge_quickly() {
        let events: Vec<(String, u32, u64)> = (0..20_000)
            .map(|at| (format!("/Users/me/Code/app/node/{}/{at}", at % 50), 0, at))
            .collect();
        let started = Instant::now();
        let wanted = merged(&events, "/Users/me", "/Users/me", SystemTime::now());
        assert_eq!(wanted.len(), 20_000);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn the_saved_index_is_readable_only_by_its_owner() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new("owner-only");
        let saved = scratch.state().join("names.idx");
        let stamp = Stamp {
            home: 1,
            drive: 1,
            at: 1,
            history: "A".to_owned(),
        };
        write(&Names::build(&scratch.home()), &stamp, &saved).unwrap();
        let mode = std::fs::metadata(&saved).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn each_process_saves_through_its_own_unfinished_file() {
        let scratch = Scratch::new("own-unfinished");
        let saved = scratch.state().join("names.idx");
        std::fs::create_dir_all(saved.with_extension("writing")).unwrap();
        put(b"index", &saved).unwrap();
        assert_eq!(std::fs::read(&saved).unwrap(), b"index");
        let left: Vec<String> = std::fs::read_dir(scratch.state())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left.len(), 2, "{left:?}");
    }

    #[test]
    fn stale_names_in_any_unreadable_folder_are_left_out_of_answers() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new("stale-unreadable");
        scratch.file("Code/private/old-secret.txt");
        let home = scratch.home();
        let index = Index::default();
        index.set(Some(Names::build(&home)));
        let private = scratch.0.join("home/Code/private");
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o000)).unwrap();
        index.refresh(&private, None, Dates::Forget);
        let found = index.search("old-secret", 10).unwrap();
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(found.hits.is_empty());
        assert_eq!(*found.blocked, [private.to_string_lossy()]);
    }

    #[test]
    fn a_folder_restored_with_an_old_date_is_read_when_reported_beside_a_deep_check() {
        let scratch = Scratch::new("restored");
        scratch.file("Code/app/src/old.rs");
        let home = scratch.home();
        let mut watch = watch(&home);
        watch.index.set(Some(Names::build(&home)));
        scratch.file("Code/app/src/restored.rs");
        let src = scratch.0.join("home/Code/app/src");
        let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        File::open(&src).unwrap().set_modified(long_ago).unwrap();
        watch.took_in(
            Root::Home,
            &[
                (src.to_str().unwrap().to_owned(), 0, 10),
                (format!("{home}/Code"), MUST_SCAN_SUBDIRS, 11),
            ],
        );
        let found = watch.index.search("restored", 10).unwrap();
        assert_eq!(found.hits.len(), 1);
    }

    #[test]
    fn a_saved_index_dated_in_the_far_future_is_never_used() {
        let scratch = Scratch::new("future");
        let home = scratch.home();
        let saved = scratch.state().join("names.idx");
        let stamp = Stamp {
            home: 1,
            drive: 1,
            at: u64::MAX,
            history: "A".to_owned(),
        };
        write(&Names::build(&home), &stamp, &saved).unwrap();
        assert!(read(&saved, &home, "A", u64::MAX).is_none());
    }

    unsafe extern "C" {
        fn getiopolicy_np(kind: c_int, scope: c_int) -> c_int;
    }

    fn found(watch: &Watch, query: &str) -> usize {
        watch
            .index
            .search(query, 10)
            .map_or(0, |found| found.hits.len())
    }

    #[test]
    fn the_file_index_thread_never_downloads_icloud_files() {
        let policy = || unsafe { getiopolicy_np(MATERIALIZE_DATALESS_FILES, THIS_THREAD) };
        let before = std::thread::spawn(policy).join().unwrap();
        let after = reading_thread("reading", policy).unwrap().join().unwrap();
        assert_ne!(before, MATERIALIZE_OFF);
        assert_eq!(after, MATERIALIZE_OFF);
    }

    #[test]
    fn no_thread_that_reads_the_home_can_download_icloud_files() {
        let scratch = Scratch::new("no-downloads");
        scratch.file("Documents/plan.txt");
        scratch.file("Code/app/main.rs");
        let home = scratch.home();
        let reads = raiden_core::reads::Watch::new(Path::new(&home));
        let index = start(&home, &scratch.state());
        eventually(&index, "main.rs", true);
        scratch.file("Code/app/written-later.rs");
        eventually(&index, "written-later", true);
        let started = Instant::now();
        while index.used.busy() && started.elapsed() < Duration::from_secs(15) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(reads.reads() > 0);
        assert_eq!(reads.reads_that_may_download(), 0);
    }

    #[test]
    fn a_second_lost_track_within_thirty_seconds_waits_but_plain_changes_do_not() {
        let scratch = Scratch::new("held");
        scratch.file("Code/app/src/old.rs");
        scratch.file("Notes/old.md");
        let home = scratch.home();
        let mut watch = watch(&home);
        watch.index.set(Some(Names::build(&home)));
        let code = format!("{home}/Code");
        scratch.file("Code/app/src/first.rs");
        watch.took_in(Root::Home, &[(code.clone(), MUST_SCAN_SUBDIRS, 10)]);
        assert_eq!(found(&watch, "first.rs"), 1);
        scratch.file("Code/app/src/second.rs");
        scratch.file("Notes/plain.md");
        watch.took_in(
            Root::Home,
            &[
                (code, MUST_SCAN_SUBDIRS, 11),
                (format!("{home}/Notes"), 0, 12),
            ],
        );
        assert_eq!(found(&watch, "plain.md"), 1);
        assert_eq!(found(&watch, "second.rs"), 0);
        assert!(watch.wait() > Duration::from_secs(25));
        assert!(watch.wait() <= CAUGHT_UP_AT_MOST_EVERY);
        watch.turn();
        assert_eq!(found(&watch, "second.rs"), 0);
        watch.caught_up_at[Root::Home.at()] = Some(Instant::now() - CAUGHT_UP_AT_MOST_EVERY);
        assert_eq!(watch.wait(), Duration::ZERO);
        watch.turn();
        assert_eq!(found(&watch, "second.rs"), 1);
        assert!(watch.held[Root::Home.at()].is_empty());
        assert_eq!(watch.wait(), LOOKED_AT_EVERY);
    }

    #[test]
    fn held_catch_ups_keep_the_earliest_time_and_every_folder() {
        let mut watch = watch("/Users/me");
        watch.caught_up_at = [Some(Instant::now()); 2];
        let long_ago = SystemTime::now() - Duration::from_secs(100);
        watch.heard_at = [long_ago; 2];
        watch.took_in(
            Root::Home,
            &[("/Users/me/Code".to_owned(), MUST_SCAN_SUBDIRS, 10)],
        );
        watch.took_in(
            Root::Home,
            &[
                ("/Users/me/Code".to_owned(), MUST_SCAN_SUBDIRS, 11),
                ("/Users/me/Notes".to_owned(), USER_DROPPED, 12),
            ],
        );
        let held = &watch.held[Root::Home.at()];
        assert_eq!(held.len(), 2);
        assert_eq!(held[Path::new("/Users/me/Code")], long_ago - SLACK);
        assert!(held[Path::new("/Users/me/Notes")] > long_ago);
        assert!(watch.held[Root::Drive.at()].is_empty());
        assert_eq!(watch.settled_at(), long_ago - SLACK);
    }

    #[test]
    fn a_panic_while_taking_in_changes_hands_file_search_to_spotlight_and_stops() {
        let mut watch = watch("/Users/me");
        watch.index.set(Some(Names::new("/Users/me")));
        guarded(&mut watch, |_| {
            std::panic::resume_unwind(Box::new("a broken batch"))
        });
        assert!(watch.stopped);
        assert!(watch.index.search("anything", 10).is_none());
        let mut ran = false;
        guarded(&mut watch, |_| ran = true);
        assert!(!ran);
    }

    #[test]
    fn only_the_file_index_threads_survive_their_own_panics() {
        assert!(!on_index_thread());
        for (name, survives) in [
            ("file index", true),
            ("file index save", true),
            ("ai", false),
        ] {
            let named = std::thread::Builder::new().name(name.to_owned());
            assert_eq!(
                named.spawn(on_index_thread).unwrap().join().unwrap(),
                survives
            );
        }
    }

    #[test]
    fn a_panic_while_reading_the_index_at_launch_hands_file_search_to_spotlight() {
        let index = Index::default();
        index.set(Some(Names::new("/Users/me")));
        or_spotlight(&index, || {
            std::panic::resume_unwind(Box::new("a broken read"))
        });
        assert!(index.search("anything", 10).is_none());
    }

    #[test]
    fn both_streams_deliver_a_lone_change_without_waiting() {
        assert_ne!(Root::Home.flags() & NO_DEFER, 0);
        assert_eq!(Root::Drive.flags(), NO_DEFER | WATCH_ROOT);
    }

    #[test]
    fn the_weekly_read_goes_a_slice_at_a_time_and_notes_itself_only_when_saved() {
        let scratch = Scratch::new("slices");
        for folder in ["A", "B", "C", "D"] {
            scratch.file(&format!("{folder}/Deep/kept.txt"));
        }
        scratch.file("D/Deep/missed.txt");
        let home = scratch.home();
        let mut watch = watch(&home);
        watch.saved_to = scratch.state().join("names.idx");
        watch.index.set(Some(Names::build(&home)));
        std::fs::remove_file(scratch.0.join("home/D/Deep/missed.txt")).unwrap();
        watch.slice = Duration::ZERO;
        watch.swept_at = SystemTime::now() - SWEPT_EVERY;
        watch.took_in(Root::Home, &[]);
        assert!(watch.pass.is_some());
        assert_eq!(watch.wait(), BETWEEN_SLICES);
        let mut turns = 0;
        while watch.pass.is_some() {
            assert!(!swept_marker(&watch.saved_to).exists());
            watch.turn();
            turns += 1;
        }
        watch.saved();
        assert!(turns > 5, "{turns}");
        assert_eq!(found(&watch, "missed"), 0);
        assert!(!due(swept_at(&watch.saved_to), SystemTime::now(), 12));

        std::fs::remove_file(&watch.saved_to).unwrap();
        std::fs::remove_file(swept_marker(&watch.saved_to)).unwrap();
        std::fs::create_dir_all(&watch.saved_to).unwrap();
        watch.swept_at = SystemTime::now() - SWEPT_EVERY;
        watch.took_in(Root::Home, &[]);
        read_through(&mut watch);
        assert!(!swept_marker(&watch.saved_to).exists());
    }

    #[test]
    fn a_change_heard_during_the_weekly_read_is_taken_in_at_once() {
        let scratch = Scratch::new("slices-live");
        scratch.file("A/old.txt");
        scratch.file("Z/old.txt");
        let home = scratch.home();
        let mut watch = watch(&home);
        watch.index.set(Some(Names::build(&home)));
        watch.slice = Duration::ZERO;
        watch.swept_at = SystemTime::now() - SWEPT_EVERY;
        watch.took_in(Root::Home, &[]);
        scratch.file("Z/new-during-the-read.txt");
        watch.took_in(Root::Home, &[(format!("{home}/Z"), 0, 10)]);
        assert!(watch.pass.is_some());
        assert_eq!(found(&watch, "new-during-the-read"), 1);
    }

    #[test]
    fn after_its_replay_a_saved_index_rereads_folders_changed_since_it_was_saved() {
        let scratch = Scratch::new("launch-check");
        scratch.file("Documents/old.txt");
        scratch.file("Elsewhere/Deep/stale.txt");
        let home = scratch.home();
        let mut watch = watch(&home);
        watch.saved_to = scratch.state().join("names.idx");
        watch.index.set(Some(Names::build(&home)));
        std::fs::remove_file(scratch.0.join("home/Elsewhere/Deep/stale.txt")).unwrap();
        File::open(scratch.0.join("home/Elsewhere/Deep"))
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000))
            .unwrap();
        let saved_at = SystemTime::now() - Duration::from_secs(60);
        scratch.file("Documents/missed-by-events.txt");
        watch.launched_from = Some(saved_at);
        watch.replaying = [true; 2];
        watch.took_in(Root::Drive, &[(String::new(), HISTORY_DONE, 0)]);
        assert!(watch.pass.is_none());
        watch.took_in(Root::Home, &[(String::new(), HISTORY_DONE, 0)]);
        assert_eq!(
            watch.pass.as_ref().map(|pass| pass.reading),
            Some(Reading::ChangedSince(saved_at - SLACK))
        );
        read_through(&mut watch);
        assert_eq!(found(&watch, "missed-by-events"), 1);
        assert_eq!(found(&watch, "stale"), 1);
        assert!(watch.saved_to.exists());
    }

    #[test]
    fn after_its_replay_a_saved_index_a_week_old_is_read_whole() {
        let mut watch = watch("/Users/me");
        watch.launched_from = Some(SystemTime::now() - SWEPT_EVERY);
        watch.swept_at = SystemTime::now() - SWEPT_EVERY;
        watch.replaying = [true; 2];
        watch.took_in(Root::Home, &[(String::new(), HISTORY_DONE, 0)]);
        assert_eq!(
            watch.pass.as_ref().map(|pass| pass.reading),
            Some(Reading::Everything)
        );
    }

    #[test]
    fn a_saved_index_ahead_of_the_volume_event_history_is_never_used() {
        let scratch = Scratch::new("ahead");
        let home = scratch.home();
        let saved = scratch.state().join("names.idx");
        let stamp = Stamp {
            home: 42,
            drive: 40,
            at: 1,
            history: "A".to_owned(),
        };
        write(&Names::build(&home), &stamp, &saved).unwrap();
        assert!(read(&saved, &home, "A", 42).is_some());
        assert!(read(&saved, &home, "A", 41).is_none());
    }

    #[test]
    fn missed_changes_bring_the_full_read_forward_to_that_night() {
        let scratch = Scratch::new("tonight");
        let mut watch = watch(&scratch.home());
        watch.saved_to = scratch.state().join("names.idx");
        std::fs::create_dir_all(scratch.state()).unwrap();
        watch.took_in(Root::Home, &[(scratch.home(), KERNEL_DROPPED, 10)]);
        let now = SystemTime::now();
        for at in [watch.swept_at, swept_at(&watch.saved_to)] {
            assert!(!due(at, now, 22));
            assert!(due(at, now, 3));
            assert!(due(at, now + Duration::from_secs(24 * 60 * 60), 15));
        }
        assert!(watch.pass.is_none());
        watch.hour_of = |_| 3;
        watch.took_in(Root::Home, &[]);
        assert_eq!(
            watch.pass.as_ref().map(|pass| pass.reading),
            Some(Reading::Everything)
        );
    }

    #[test]
    fn a_week_since_the_last_full_read_is_due_at_any_hour_and_six_days_only_at_night() {
        let now = SystemTime::now();
        let six_days = now - SWEPT_AT_NIGHT_AFTER;
        assert!(due(now - SWEPT_EVERY, now, 15));
        assert!(!due(six_days, now, 15));
        assert!(!due(six_days, now, 1));
        assert!(due(six_days, now, 2));
        assert!(due(six_days, now, 4));
        assert!(!due(six_days, now, 5));
        assert!(!due(now, now, 3));
    }

    #[test]
    fn changes_are_saved_at_most_once_an_hour() {
        let scratch = Scratch::new("hourly");
        scratch.file("Notes/a.md");
        let home = scratch.home();
        let mut watch = watch(&home);
        watch.saved_to = scratch.state().join("names.idx");
        watch.index.set(Some(Names::build(&home)));
        scratch.file("Notes/b.md");
        watch.saved_at = Instant::now() - Duration::from_secs(11 * 60);
        watch.took_in(Root::Home, &[(format!("{home}/Notes"), 0, 10)]);
        assert!(watch.changed);
        watch.saved();
        assert!(!watch.saved_to.exists());
        watch.saved_at = Instant::now() - SAVED_AT_MOST_EVERY;
        watch.turn();
        watch.saved();
        assert!(!watch.changed);
        assert!(watch.saved_to.exists());
    }
}
