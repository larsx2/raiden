use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use raiden_core::upgrade::{self, Note, Release};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager, State};

mod cache;
mod exchange;

use crate::hud::{self, Look};
use crate::moving;

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const CURL: &str = "/usr/bin/curl";
const CODESIGN: &str = "/usr/bin/codesign";
const SPCTL: &str = "/usr/sbin/spctl";
const HDIUTIL: &str = "/usr/bin/hdiutil";
const DITTO: &str = "/usr/bin/ditto";
const LISTING_SECONDS: u64 = 20;
const DOWNLOAD_SECONDS: u64 = 900;
const CHECK_LIMIT: Duration = Duration::from_secs(300);
const SHORT_LIMIT: Duration = Duration::from_secs(120);
const FIRST_CHECK: Duration = Duration::from_secs(30);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const RETRY: Duration = Duration::from_secs(30 * 60);
const MAX_OUTPUT: u64 = 2 * 1024 * 1024;
const UNREACHABLE: &str = "Raiden couldn't reach GitHub to look for a new version.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Built,
    Checking,
    Latest,
    Available,
    Working,
    Failed,
}

#[derive(Clone)]
struct Own {
    bundle: PathBuf,
    identity: exchange::Identity,
    team: String,
    id: String,
}

struct Inner {
    phase: Phase,
    own: Option<Own>,
    release: Option<Release>,
    due: SystemTime,
    step: usize,
    percent: u8,
    problem: Option<String>,
    refresh_error: Option<String>,
    looking: bool,
    installing: bool,
}

impl Inner {
    fn restore(&mut self, cached: Option<cache::Cached>, now: SystemTime) {
        self.due = now + FIRST_CHECK;
        if let Some(cached) = cached {
            if cached.due > now {
                self.due = cached.due;
            }
            if let Some(release) = cached.release {
                self.settle(Ok(release));
            } else {
                self.phase = Phase::Latest;
            }
            self.problem = cached.problem;
        }
    }

    fn refreshing(&self) -> bool {
        self.looking || self.due == SystemTime::UNIX_EPOCH
    }

    fn confirmed(&self, version: &str) -> Result<&Release, String> {
        if self.refreshing() {
            return Err(
                "Raiden is checking for a newer release. Try again when the check finishes."
                    .to_owned(),
            );
        }
        let release = self
            .release
            .as_ref()
            .filter(|release| upgrade::newer(CURRENT, &release.version))
            .ok_or("There's no newer version to install.")?;
        if release.version != version {
            return Err(
                "The available version changed. Review the new release notes before upgrading."
                    .to_owned(),
            );
        }
        Ok(release)
    }

    fn begin_retry(&mut self, version: &str) -> Result<bool, String> {
        if self.phase != Phase::Failed || self.installing {
            return Ok(false);
        }
        self.confirmed(version)?;
        self.looking = true;
        Ok(true)
    }

    fn after_check(&self, version: &str) -> Result<&Release, String> {
        if let Some(error) = &self.refresh_error {
            return Err(error.clone());
        }
        self.confirmed(version)
    }

    fn request(&mut self, manual: bool) -> bool {
        if self.installing
            || self.looking
            || self.phase == Phase::Built
            || (!manual && self.phase != Phase::Checking)
            || self.due == SystemTime::UNIX_EPOCH
        {
            return false;
        }
        self.due = SystemTime::UNIX_EPOCH;
        if self.phase == Phase::Latest {
            self.phase = Phase::Checking;
            self.problem = None;
        }
        true
    }

    fn wait(&self, now: SystemTime) -> Option<Duration> {
        if self.installing || self.looking {
            return None;
        }
        let delay = self.due.duration_since(now).unwrap_or_default();
        Some(if delay > EVERY { Duration::ZERO } else { delay })
    }

    fn begin(&mut self, now: SystemTime) -> bool {
        if self.wait(now) != Some(Duration::ZERO) {
            return false;
        }
        self.looking = true;
        if self.phase == Phase::Latest {
            self.phase = Phase::Checking;
            self.problem = None;
        }
        true
    }

    fn complete(&mut self, now: SystemTime, interval: Duration, found: Result<Release, String>) {
        self.due = now + interval;
        self.settle(found);
    }

    fn settle(&mut self, found: Result<Release, String>) {
        self.looking = false;
        if self.installing {
            return;
        }
        self.refresh_error = None;
        match found {
            Ok(release) => {
                let same_version = self
                    .release
                    .as_ref()
                    .is_some_and(|old| old.version == release.version);
                self.release = Some(release);
                if self.phase == Phase::Failed && same_version {
                    return;
                }
                self.problem = None;
            }
            Err(why) if self.phase == Phase::Failed => {
                self.refresh_error = Some(why);
                return;
            }
            Err(why) => self.problem = Some(why),
        }
        self.phase = if self
            .release
            .as_ref()
            .is_some_and(|release| upgrade::newer(CURRENT, &release.version))
        {
            Phase::Available
        } else {
            Phase::Latest
        };
    }
}

pub struct Upgrade {
    inner: Mutex<Inner>,
    state: PathBuf,
    worker: OnceLock<thread::Thread>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    phase: Phase,
    refreshing: bool,
    app: String,
    current: &'static str,
    latest: Option<String>,
    published: String,
    notes: Vec<Note>,
    step: usize,
    percent: u8,
    problem: Option<String>,
}

impl Upgrade {
    pub fn new(state: &Path) -> Self {
        Self {
            inner: Mutex::new(Inner {
                phase: Phase::Checking,
                own: None,
                release: None,
                due: SystemTime::UNIX_EPOCH,
                step: 0,
                percent: 0,
                problem: None,
                refresh_error: None,
                looking: false,
                installing: false,
            }),
            state: state.to_path_buf(),
            worker: OnceLock::new(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn view(&self) -> View {
        let inner = self.lock();
        View {
            phase: inner.phase,
            refreshing: matches!(inner.phase, Phase::Available | Phase::Failed)
                && inner.refreshing(),
            app: match &inner.own {
                Some(own) => own.bundle.to_string_lossy().into_owned(),
                _ => String::new(),
            },
            current: CURRENT,
            latest: inner
                .release
                .as_ref()
                .map(|release| release.version.clone()),
            published: inner
                .release
                .as_ref()
                .map(|release| release.published.clone())
                .unwrap_or_default(),
            notes: inner
                .release
                .as_ref()
                .map(|release| release.notes.clone())
                .unwrap_or_default(),
            step: inner.step,
            percent: inner.percent,
            problem: match (&inner.problem, &inner.refresh_error) {
                (Some(failure), Some(refresh)) => Some(format!("{failure} Check Again: {refresh}")),
                _ => inner.problem.clone(),
            },
        }
    }

    pub fn available(&self) -> Option<String> {
        let inner = self.lock();
        (inner.phase == Phase::Available)
            .then(|| {
                inner
                    .release
                    .as_ref()
                    .map(|release| release.version.clone())
            })
            .flatten()
    }

    pub fn wake(&self) {
        if let Some(worker) = self.worker.get() {
            worker.unpark();
        }
    }

    fn notify(&self, app: &AppHandle) {
        let _ = app.emit_to(
            crate::PANEL,
            "upgrade-availability",
            serde_json::json!({
                "current": CURRENT,
                "latest": self.available(),
            }),
        );
    }

    fn check(&self, app: &AppHandle) {
        let before = self.available();
        let answer = run(
            Path::new(CURL),
            &upgrade::listing_arguments(LISTING_SECONDS),
            SHORT_LIMIT,
            |_| {},
        );
        let (found, interval) = match answer.as_deref() {
            Ok(text) => (
                upgrade::latest(text, &upgrade::asset_name(std::env::consts::ARCH))
                    .map(|release| (release, text)),
                EVERY,
            ),
            Err(code) => (Err(UNREACHABLE.to_owned()), check_interval(*code)),
        };
        let now = SystemTime::now();
        let listing = found
            .as_ref()
            .map(|(_, text)| *text)
            .map_err(String::as_str);
        cache::save(&self.state, now, listing, interval);
        self.lock()
            .complete(now, interval, found.map(|(release, _)| release));
        if self.available() != before {
            self.notify(app);
        }
    }

    fn schedule(&self, app: &AppHandle) {
        let _ = self.worker.set(thread::current());
        let own = match own_copy() {
            Ok(own) => own,
            Err(why) => {
                let mut inner = self.lock();
                inner.phase = Phase::Built;
                inner.problem = Some(why);
                return;
            }
        };
        if exchange::finish(&self.state, &own.bundle, CURRENT) {
            hud::show(
                app,
                Look::Done,
                format!("Raiden is up to date: {CURRENT}"),
                false,
            );
        }
        let now = SystemTime::now();
        let cached = cache::load(&self.state, now);
        {
            let mut inner = self.lock();
            inner.own = Some(own);
            inner.restore(cached, now);
        }
        if self.available().is_some() {
            self.notify(app);
        }
        loop {
            let wait = {
                let mut inner = self.lock();
                let now = SystemTime::now();
                if inner.begin(now) {
                    drop(inner);
                    self.check(app);
                    continue;
                }
                inner.wait(now)
            };
            match wait {
                Some(delay) => thread::park_timeout(delay),
                None => thread::park(),
            }
        }
    }

    fn step(&self, step: usize, percent: u8) {
        let mut inner = self.lock();
        inner.step = step;
        inner.percent = percent;
    }
}

fn check_interval(exit: Option<i32>) -> Duration {
    match exit {
        Some(5 | 6 | 7 | 18 | 28 | 52 | 55 | 56) => RETRY,
        _ => EVERY,
    }
}

fn own_copy() -> Result<Own, String> {
    let built = "This copy was built on this Mac, so it can't upgrade itself. Install Raiden from its GitHub release to get upgrades.";
    if cfg!(debug_assertions) {
        return Err(built.to_owned());
    }
    let bundle = moving::current_bundle().ok_or_else(|| {
        "Raiden isn't running from an app, so it can't upgrade itself.".to_owned()
    })?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    if !raiden_core::moving::installed(&bundle, &home) {
        return Err("Move Raiden to Applications first, then it can upgrade itself.".to_owned());
    }
    let folder = bundle.parent().unwrap_or(&bundle);
    if !moving::writable(folder) {
        return Err(format!(
            "Raiden can't replace itself in {}. Download the new version from GitHub instead.",
            folder.display()
        ));
    }
    let team = team_of(&bundle).ok_or_else(|| built.to_owned())?;
    let id = info(&bundle, "CFBundleIdentifier").ok_or_else(|| built.to_owned())?;
    let identity = exchange::Identity::running(&bundle, CURRENT)?;
    Ok(Own {
        bundle,
        identity,
        team,
        id,
    })
}

fn team_of(app: &Path) -> Option<String> {
    let details = run(
        Path::new(CODESIGN),
        &[
            "-d".to_owned(),
            "--verbose=2".to_owned(),
            app.to_string_lossy().into_owned(),
        ],
        SHORT_LIMIT,
        |_| {},
    )
    .ok()?;
    upgrade::team(&details)
}

fn info(app: &Path, key: &str) -> Option<String> {
    plist::Value::from_file(app.join("Contents/Info.plist"))
        .ok()?
        .as_dictionary()?
        .get(key)?
        .as_string()
        .map(str::to_owned)
}

#[tauri::command]
pub async fn upgrade_view(upgrade: State<'_, Arc<Upgrade>>) -> Result<View, ()> {
    if upgrade.lock().request(false) {
        upgrade.wake();
    }
    Ok(upgrade.view())
}

#[tauri::command]
pub async fn check_upgrade(upgrade: State<'_, Arc<Upgrade>>) -> Result<View, ()> {
    if upgrade.lock().request(true) {
        upgrade.wake();
    }
    Ok(upgrade.view())
}

#[tauri::command]
pub async fn start_upgrade(
    app: AppHandle,
    upgrade: State<'_, Arc<Upgrade>>,
    version: String,
) -> Result<(), String> {
    let upgrade = upgrade.inner().clone();
    let retry = upgrade.lock().begin_retry(&version)?;
    if retry {
        let worker = Arc::clone(&upgrade);
        let handle = app.clone();
        tauri::async_runtime::spawn_blocking(move || worker.check(&handle))
            .await
            .map_err(|_| "Raiden couldn't refresh the release before retrying.")?;
        upgrade.wake();
    }
    let (own, release) = {
        let mut inner = upgrade.lock();
        if inner.installing {
            return Ok(());
        }
        let release = inner.after_check(&version)?.clone();
        let own = inner.own.clone().ok_or("Raiden is still starting.")?;
        inner.installing = true;
        inner.phase = Phase::Working;
        inner.step = 0;
        inner.percent = 0;
        inner.problem = None;
        inner.refresh_error = None;
        (own, release)
    };
    upgrade.notify(&app);
    std::thread::spawn(move || {
        let (failure, swapped) = match install(&upgrade, &own, &release) {
            Ok(()) => (moving::relaunch(&own.bundle), true),
            Err(why) => (why, false),
        };
        let mut inner = upgrade.lock();
        inner.phase = Phase::Failed;
        inner.problem = Some(failure);
        inner.installing = swapped;
        drop(inner);
        let message = if swapped {
            "Upgrade installed. Reopen Raiden to finish."
        } else {
            "Upgrade failed. Open Upgrade Raiden for details."
        };
        hud::show(&app, Look::Problem, message, false);
        upgrade.wake();
    });
    Ok(())
}

fn install(upgrade: &Upgrade, own: &Own, release: &Release) -> Result<(), String> {
    let attempt = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let work = upgrade
        .state
        .join(format!("upgrade-{}", attempt.as_nanos()));
    std::fs::create_dir(&work)
        .map_err(|error| format!("Raiden couldn't make a folder for the download: {error}"))?;
    let result = install_in(upgrade, own, release, &work);
    detach(&work.join("mount"));
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn install_in(upgrade: &Upgrade, own: &Own, release: &Release, work: &Path) -> Result<(), String> {
    let download = work.join("Raiden.dmg");
    let size = release.size;
    run(
        Path::new(CURL),
        &upgrade::download_arguments(release, &download.to_string_lossy(), DOWNLOAD_SECONDS),
        Duration::from_secs(DOWNLOAD_SECONDS + 30),
        |_| {
            let got = std::fs::metadata(&download)
                .map(|found| found.len())
                .unwrap_or(0);
            upgrade.step(0, (got.saturating_mul(100) / size.max(1)).min(100) as u8);
        },
    )
    .map_err(|_| "Raiden couldn't download the new version. Your copy is untouched.".to_owned())?;
    upgrade.step(1, 100);
    if sha256_file(&download).as_deref() != Some(release.sha256.as_str())
        || std::fs::metadata(&download).map(|found| found.len()).ok() != Some(size)
    {
        return Err("The download doesn't match the release, so it may have been changed on the way. Your copy is untouched.".to_owned());
    }
    upgrade.step(2, 100);
    let staging = exchange::Staging::new(&own.bundle)?;
    let mount = work.join("mount");
    std::fs::create_dir_all(&mount)
        .map_err(|error| format!("Raiden couldn't open the download: {error}"))?;
    run(
        Path::new(HDIUTIL),
        &words(&[
            "attach",
            "-nobrowse",
            "-readonly",
            "-noautoopen",
            "-quiet",
            "-mountpoint",
        ])
        .into_iter()
        .chain([
            mount.to_string_lossy().into_owned(),
            download.to_string_lossy().into_owned(),
        ])
        .collect::<Vec<_>>(),
        SHORT_LIMIT,
        |_| {},
    )
    .map_err(|_| "Raiden couldn't open the download. Your copy is untouched.".to_owned())?;
    let copied = check_and_copy(
        own,
        release,
        &mount.join(raiden_core::moving::NAME),
        staging.path(),
    );
    detach(&mount);
    copied?;
    upgrade.step(3, 100);
    staging.replace(&own.bundle, &own.identity, &upgrade.state, &release.version)?;
    upgrade.step(4, 100);
    Ok(())
}

fn check_and_copy(own: &Own, release: &Release, app: &Path, staging: &Path) -> Result<(), String> {
    let refused = |what: &str| format!("{what} Your copy is untouched.");
    let is_app = std::fs::symlink_metadata(app).is_ok_and(|found| found.is_dir());
    if !is_app {
        return Err(refused("The download has no Raiden app in it."));
    }
    verify(app, own)
        .map_err(|()| refused("The new version isn't signed by Raiden's developer."))?;
    run(
        Path::new(SPCTL),
        &[
            "--assess".to_owned(),
            "--type".to_owned(),
            "execute".to_owned(),
            app.to_string_lossy().into_owned(),
        ],
        CHECK_LIMIT,
        |_| {},
    )
    .map_err(|_| refused("Apple hasn't approved the new version."))?;
    if info(app, "CFBundleIdentifier").as_deref() != Some(own.id.as_str()) {
        return Err(refused("The download isn't Raiden."));
    }
    if info(app, "CFBundleShortVersionString").as_deref() != Some(release.version.as_str()) {
        return Err(refused("The download isn't the version the release names."));
    }
    run(
        Path::new(DITTO),
        &[
            app.to_string_lossy().into_owned(),
            staging.to_string_lossy().into_owned(),
        ],
        CHECK_LIMIT,
        |_| {},
    )
    .map_err(|_| refused("Raiden couldn't copy the new version."))?;
    verify(staging, own).map_err(|()| refused("The copied version doesn't check out."))
}

fn verify(app: &Path, own: &Own) -> Result<(), ()> {
    let rule = upgrade::requirement(&own.team, &own.id).ok_or(())?;
    run(
        Path::new(CODESIGN),
        &[
            "--verify".to_owned(),
            "--deep".to_owned(),
            "--strict".to_owned(),
            format!("-R{rule}"),
            app.to_string_lossy().into_owned(),
        ],
        CHECK_LIMIT,
        |_| {},
    )
    .map(drop)
    .map_err(drop)
}

fn detach(mount: &Path) {
    if mount.is_dir() {
        let _ = run(
            Path::new(HDIUTIL),
            &[
                "detach".to_owned(),
                "-quiet".to_owned(),
                "-force".to_owned(),
                mount.to_string_lossy().into_owned(),
            ],
            SHORT_LIMIT,
            |_| {},
        );
    }
}

fn sha256_file(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut chunk = vec![0u8; 1024 * 1024];
    loop {
        let read = file.read(&mut chunk).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&chunk[..read]);
    }
    Some(
        hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|word| (*word).to_owned()).collect()
}

fn run(
    program: &Path,
    arguments: &[String],
    limit: Duration,
    mut tick: impl FnMut(Duration),
) -> Result<String, Option<i32>> {
    let home = std::env::var_os("HOME").unwrap_or_default();
    let mut child = Command::new(program)
        .args(arguments)
        .env_clear()
        .env("HOME", home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|_| None)?;
    let out = capped(child.stdout.take());
    let err = capped(child.stderr.take());
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < limit => {
                tick(started.elapsed());
                std::thread::sleep(Duration::from_millis(150));
            }
            _ => break None,
        }
    };
    let Some(status) = status else {
        if let Ok(group) = i32::try_from(child.id()) {
            unsafe {
                libc::killpg(group, libc::SIGKILL);
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        return Err(None);
    };
    let out = out.join().unwrap_or_default();
    let err = err.join().unwrap_or_default();
    if !status.success() {
        return Err(status.code());
    }
    let mut text = String::from_utf8_lossy(&out).into_owned();
    text.push_str(&String::from_utf8_lossy(&err));
    Ok(text)
}

fn capped<R: Read + Send + 'static>(stream: Option<R>) -> JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(stream) = stream {
            let _ = stream.take(MAX_OUTPUT).read_to_end(&mut bytes);
        }
        bytes
    })
}

pub fn start(app: &AppHandle) {
    let upgrade = app.state::<Arc<Upgrade>>().inner().clone();
    let app = app.clone();
    thread::spawn(move || upgrade.schedule(&app));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("raiden-upgrade-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("made");
        folder
    }

    fn inner(phase: Phase) -> Inner {
        Inner {
            phase,
            own: None,
            release: None,
            due: SystemTime::UNIX_EPOCH,
            step: 0,
            percent: 0,
            problem: None,
            refresh_error: None,
            looking: false,
            installing: false,
        }
    }

    fn release(version: &str) -> Release {
        Release {
            version: version.to_owned(),
            link: String::new(),
            sha256: String::new(),
            size: 1,
            published: String::new(),
            notes: Vec::new(),
        }
    }

    #[test]
    fn a_check_that_ends_during_an_upgrade_leaves_it_alone() {
        let mut found = inner(Phase::Working);
        found.installing = true;
        found.looking = true;
        assert!(!found.request(true));
        found.settle(Ok(release("99.0.0")));
        assert_eq!(found.phase, Phase::Working);
        assert!(found.release.is_none());
        assert!(!found.looking);
    }

    #[test]
    fn startup_and_wake_check_only_when_due_and_never_overlap() {
        let now = SystemTime::now();
        let mut found = inner(Phase::Checking);
        found.restore(None, now);
        assert_eq!(found.wait(now), Some(Duration::from_secs(30)));
        assert!(!found.begin(now));
        assert!(found.begin(now + FIRST_CHECK));
        assert!(!found.request(true));
        assert!(!found.begin(now + FIRST_CHECK));
        found.complete(now + FIRST_CHECK, EVERY, Ok(release(CURRENT)));
        assert!(!found.begin(now + Duration::from_secs(3600)));
        assert!(found.begin(now + Duration::from_secs(3600 * 12)));
        assert!(!found.begin(now + Duration::from_secs(3600 * 12)));
    }

    #[test]
    fn manual_check_resets_the_deadline_and_polling_does_not_override_it() {
        let now = SystemTime::now();
        let mut found = inner(Phase::Checking);
        found.restore(None, now);
        assert!(found.request(false));
        assert!(found.begin(now));
        found.complete(now, RETRY, Err(UNREACHABLE.to_owned()));
        assert!(!found.request(false));
        assert!(!found.begin(now + RETRY - Duration::from_secs(1)));
        assert!(found.begin(now + RETRY));
        found.complete(now + RETRY, EVERY, Ok(release(CURRENT)));
        let manual = now + RETRY * 2;
        assert!(found.request(true));
        assert!(found.begin(manual));
        found.complete(manual, EVERY, Ok(release(CURRENT)));
        assert!(!found.begin(now + RETRY + EVERY));
        assert!(found.begin(manual + EVERY));
    }

    #[test]
    fn restores_a_pending_upgrade_and_keeps_it_visible_during_refresh() {
        let now = SystemTime::now();
        let mut found = inner(Phase::Checking);
        found.restore(
            Some(cache::Cached {
                due: now + RETRY,
                release: Some(release("99.0.0")),
                problem: Some(UNREACHABLE.to_owned()),
            }),
            now,
        );
        assert_eq!(found.phase, Phase::Available);
        assert!(!found.request(false));
        assert_eq!(found.wait(now), Some(Duration::from_secs(1800)));
        assert!(found.request(true));
        assert!(!found.request(true));
        assert!(found.begin(now));
        assert_eq!(found.phase, Phase::Available);
        found.settle(Err(UNREACHABLE.to_owned()));
        assert_eq!(found.phase, Phase::Available);
    }

    #[test]
    fn installed_version_is_not_offered_again_and_overdue_startup_waits() {
        let now = SystemTime::now();
        let mut found = inner(Phase::Checking);
        found.restore(
            Some(cache::Cached {
                due: now - EVERY,
                release: Some(release(CURRENT)),
                problem: None,
            }),
            now,
        );
        assert_eq!(found.phase, Phase::Latest);
        assert!(!found.request(false));
        assert_eq!(found.wait(now), Some(FIRST_CHECK));
        assert!(found.request(true));
        assert!(found.begin(now));
    }

    #[test]
    fn retries_connection_failures_but_not_http_or_validation_errors() {
        for code in [6, 7, 28, 56] {
            assert_eq!(check_interval(Some(code)), Duration::from_secs(1800));
        }
        assert_eq!(check_interval(Some(22)), EVERY);
        assert_eq!(check_interval(None), Duration::from_secs(21600));
    }

    #[test]
    fn offers_only_a_newer_version_and_says_why_a_look_failed() {
        let mut found = inner(Phase::Checking);
        found.settle(Ok(release("99.0.0")));
        assert_eq!(found.phase, Phase::Available);
        found.settle(Err(UNREACHABLE.to_owned()));
        assert_eq!(found.phase, Phase::Available);
        assert_eq!(found.problem.as_deref(), Some(UNREACHABLE));
        let mut same = inner(Phase::Checking);
        same.settle(Ok(release(CURRENT)));
        assert_eq!(same.phase, Phase::Latest);
        let mut lost = inner(Phase::Checking);
        lost.settle(Err(UNREACHABLE.to_owned()));
        assert_eq!(lost.phase, Phase::Latest);
        assert_eq!(lost.problem.as_deref(), Some(UNREACHABLE));
    }

    #[test]
    fn a_failed_upgrade_stays_until_a_different_version_comes_out() {
        let mut found = inner(Phase::Failed);
        found.release = Some(release("99.0.0"));
        found.problem = Some("Apple hasn't approved the new version.".to_owned());
        let mut refreshed = release("99.0.0");
        refreshed.sha256 = "a".repeat(64);
        found.settle(Ok(refreshed.clone()));
        assert_eq!(found.release, Some(refreshed));
        assert_eq!(found.phase, Phase::Failed);
        found.settle(Err(UNREACHABLE.to_owned()));
        assert_eq!(found.refresh_error.as_deref(), Some(UNREACHABLE));
        assert_eq!(found.phase, Phase::Failed);
        assert_eq!(
            found.problem.as_deref(),
            Some("Apple hasn't approved the new version.")
        );
        found.settle(Ok(release("99.0.1")));
        assert_eq!(found.phase, Phase::Available);
        assert!(found.refresh_error.is_none());
        assert_eq!(
            found.release.map(|release| release.version).as_deref(),
            Some("99.0.1")
        );
    }

    #[test]
    fn retry_requires_a_fresh_listing_for_the_confirmed_version() {
        let mut found = inner(Phase::Failed);
        found.release = Some(release("99.0.0"));
        found.due = SystemTime::now() + EVERY;
        assert!(found.begin_retry("99.0.0").unwrap());
        assert!(found.after_check("99.0.0").is_err());
        found.settle(Err(UNREACHABLE.to_owned()));
        assert!(found.after_check("99.0.0").is_err());
        assert!(found.begin_retry("99.0.0").unwrap());
        let mut refreshed = release("99.0.0");
        refreshed.size = 42;
        found.settle(Ok(refreshed));
        assert_eq!(found.after_check("99.0.0").unwrap().size, 42);
        assert!(found.begin_retry("99.0.0").unwrap());
        found.settle(Ok(release("99.0.1")));
        assert!(found.after_check("99.0.0").is_err());
        assert_eq!(found.phase, Phase::Available);
    }

    #[test]
    fn rejects_confirmation_for_a_release_replaced_during_refresh() {
        let mut found = inner(Phase::Available);
        found.settle(Ok(release("99.0.0")));
        assert!(found.begin(SystemTime::now()));
        assert!(found.confirmed("99.0.0").is_err());
        found.complete(SystemTime::now(), EVERY, Ok(release("99.0.1")));
        assert!(found.confirmed("99.0.0").is_err());
        assert_eq!(found.confirmed("99.0.1").unwrap().version, "99.0.1");
        found.settle(Ok(release(CURRENT)));
        assert!(found.confirmed(CURRENT).is_err());
    }

    #[test]
    fn hashes_a_file_the_way_the_release_lists_it() {
        let folder = folder("hash");
        let file = folder.join("tide.dmg");
        std::fs::write(&file, "password").expect("written");
        assert_eq!(
            sha256_file(&file).as_deref(),
            Some("5e884898da28047151d0e56f8dc6292773603d0d6aabbdd62a11ef721d1542d8")
        );
        assert_eq!(sha256_file(&folder.join("missing")), None);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn stops_a_program_that_runs_too_long_and_starts_it_with_only_home() {
        let started = Instant::now();
        assert!(
            run(
                Path::new("/bin/sleep"),
                &["5".to_owned()],
                Duration::from_millis(300),
                |_| {}
            )
            .is_err()
        );
        assert!(started.elapsed() < Duration::from_secs(3));
        let said = run(Path::new("/usr/bin/env"), &[], SHORT_LIMIT, |_| {}).expect("ran");
        let names: Vec<&str> = said
            .lines()
            .filter_map(|line| line.split('=').next())
            .collect();
        assert_eq!(names, ["HOME"]);
    }
}
