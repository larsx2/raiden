use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSApplication};
use objc2_foundation::{NSFileManager, NSString, NSURL};
use raiden_core::moving;

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

pub fn current_bundle() -> Option<PathBuf> {
    std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .ok()
        .and_then(|exe| moving::bundle_of(&exe))
}

fn read_only_volume(path: &Path) -> bool {
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    let mut volume = std::mem::MaybeUninit::<libc::statfs>::uninit();
    let found = unsafe { libc::statfs(path.as_ptr(), volume.as_mut_ptr()) } == 0;
    found && unsafe { volume.assume_init() }.f_flags & libc::MNT_RDONLY as u32 != 0
}

pub fn temporary() -> bool {
    current_bundle().is_some_and(|bundle| moving::temporary(&bundle, read_only_volume(&bundle)))
}

pub fn installed() -> bool {
    current_bundle().is_some_and(|bundle| moving::installed(&bundle, &home()))
}

pub fn writable(folder: &Path) -> bool {
    std::ffi::CString::new(folder.as_os_str().as_encoded_bytes())
        .is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0)
}

pub fn offer(development: bool) {
    if development {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let Some(bundle) = current_bundle() else {
        return;
    };
    let home = home();
    let record = crate::folders(development).1.join(moving::DECLINED);
    let declined = std::fs::read_to_string(&record).ok();
    if !moving::should_offer(&bundle, &home, declined.as_deref()) {
        return;
    }
    if !ask(
        mtm,
        &moving::message(&bundle, &home, read_only_volume(&bundle)),
    ) {
        let written = record
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&record, moving::declined_key(&bundle)));
        if let Err(error) = written {
            eprintln!("Raiden could not write {}: {error}", record.display());
        }
        return;
    }
    let failure = match move_to_applications(&bundle, &home) {
        Ok(target) => relaunch(&target),
        Err(error) => error,
    };
    eprintln!("Raiden could not finish moving to Applications: {failure}");
    tell(
        mtm,
        "Raiden could not finish moving to Applications",
        &failure,
    );
}

fn alert(mtm: MainThreadMarker, title: &str, text: &str) -> objc2::rc::Retained<NSAlert> {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(text));
    #[allow(deprecated)]
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    alert
}

fn ask(mtm: MainThreadMarker, text: &str) -> bool {
    let alert = alert(mtm, moving::TITLE, text);
    alert.addButtonWithTitle(&NSString::from_str(moving::MOVE));
    alert
        .addButtonWithTitle(&NSString::from_str(moving::NOT_NOW))
        .setKeyEquivalent(&NSString::from_str("\u{1b}"));
    alert.runModal() == NSAlertFirstButtonReturn
}

fn tell(mtm: MainThreadMarker, title: &str, text: &str) {
    alert(mtm, title, text).runModal();
}

fn trash(path: &Path) -> Result<(), String> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|error| {
            format!(
                "could not move {} to the Trash: {}",
                path.display(),
                error.localizedDescription()
            )
        })
}

fn move_to_applications(bundle: &Path, home: &Path) -> Result<PathBuf, String> {
    let target = moving::destination(home, writable(Path::new("/Applications")), Path::exists);
    if std::fs::canonicalize(&target).is_ok_and(|installed| installed == bundle) {
        return Err(format!("Raiden is already in {}.", target.display()));
    }
    let folder = target.parent().unwrap_or(home);
    std::fs::create_dir_all(folder)
        .map_err(|error| format!("could not make {}: {error}", folder.display()))?;
    let staging = folder.join(".Raiden.app.moving");
    let _ = std::fs::remove_dir_all(&staging);
    let copied = Command::new("/usr/bin/ditto")
        .arg(bundle)
        .arg(&staging)
        .stdout(Stdio::null())
        .output()
        .map_err(|error| format!("could not run ditto: {error}"))?;
    if !copied.status.success() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!(
            "ditto refused: {}",
            String::from_utf8_lossy(&copied.stderr).trim()
        ));
    }
    let _ = Command::new("/usr/bin/xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(&staging)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let replaced = target.exists();
    if replaced && let Err(error) = trash(&target) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error);
    }
    if let Err(error) = std::fs::rename(&staging, &target) {
        let _ = std::fs::remove_dir_all(&staging);
        let old = if replaced {
            " The copy it replaced is in the Trash."
        } else {
            ""
        };
        return Err(format!(
            "could not put Raiden in {}: {error}.{old}",
            folder.display()
        ));
    }
    let original = bundle.parent().unwrap_or(bundle);
    if !moving::translocated(bundle) && writable(original) {
        let _ = trash(bundle);
    }
    Ok(target)
}

pub fn relaunch(target: &Path) -> String {
    let spawned = Command::new("/bin/sh")
        .process_group(0)
        .args([
            "-c",
            r#"while /bin/kill -0 "$1" 2>/dev/null; do /bin/sleep 0.2; done; exec /usr/bin/open "$2""#,
            "sh",
            &std::process::id().to_string(),
        ])
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match spawned {
        Ok(_) => std::process::exit(0),
        Err(error) => format!(
            "Raiden is now in {}, but could not restart from there: {error}. Open it from there.",
            target.display()
        ),
    }
}
