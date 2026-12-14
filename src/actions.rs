use std::path::{Path, PathBuf};
use std::process::Command;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSPasteboard, NSPasteboardTypeString, NSRunningApplication, NSWorkspace,
    NSWorkspaceOpenConfiguration,
};
use objc2_foundation::{NSArray, NSError, NSString, NSURL};
use tauri::{AppHandle, State};

use crate::files::Files;

fn copy(text: &str) -> bool {
    let board = NSPasteboard::generalPasteboard();
    board.clearContents();
    unsafe { board.setString_forType(&NSString::from_str(text), NSPasteboardTypeString) }
}

#[tauri::command]
pub fn copy_path(path: String) -> Result<(), String> {
    if copy(&path) {
        Ok(())
    } else {
        Err(format!("macOS did not take {path} onto the clipboard."))
    }
}

#[tauri::command]
pub fn copy_text(text: String) -> Result<(), String> {
    if copy(&crate::paste::answer_text(&text)) {
        Ok(())
    } else {
        Err("macOS did not take the answer onto the clipboard.".to_owned())
    }
}

pub fn web_link(url: &str) -> Result<&str, String> {
    let link = url.trim();
    let web = link.split_once("://").is_some_and(|(scheme, rest)| {
        matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") && !rest.is_empty()
    });
    if web && !link.chars().any(|c| c.is_whitespace() || c.is_control()) {
        Ok(link)
    } else {
        Err(format!(
            "Raiden opens only web links, and {url} is not one."
        ))
    }
}

fn is_web(url: &NSURL) -> bool {
    url.scheme().is_some_and(|scheme| {
        matches!(
            scheme.to_string().to_ascii_lowercase().as_str(),
            "http" | "https"
        )
    })
}

#[tauri::command]
pub async fn open_link(app: AppHandle, url: String) -> Result<(), String> {
    let link = web_link(&url)?.to_owned();
    let web = move || NSURL::URLWithString(&NSString::from_str(&link)).filter(|url| is_web(url));
    if open_url(&app, Open::Url, web).await? {
        Ok(())
    } else {
        Err(format!("macOS did not open {url}."))
    }
}

#[derive(Clone, Copy)]
pub enum Open {
    App,
    Url,
}

fn start_opening(url: &NSURL, how: Open, done: impl FnOnce(bool) + Send + 'static) {
    let done = std::sync::Mutex::new(Some(done));
    let finished = RcBlock::new(move |_: *mut NSRunningApplication, error: *mut NSError| {
        let done = done
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(done) = done {
            done(error.is_null());
        }
    });
    let workspace = NSWorkspace::sharedWorkspace();
    let configuration = NSWorkspaceOpenConfiguration::configuration();
    match how {
        Open::App => workspace.openApplicationAtURL_configuration_completionHandler(
            url,
            &configuration,
            Some(&finished),
        ),
        Open::Url => {
            workspace.openURL_configuration_completionHandler(url, &configuration, Some(&finished));
        }
    }
}

pub async fn open_url(
    app: &AppHandle,
    how: Open,
    url: impl FnOnce() -> Option<Retained<NSURL>> + Send + 'static,
) -> Result<bool, String> {
    crate::hide_panel(app);
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || match url() {
        Some(url) => start_opening(&url, how, move |opened| {
            let _ = sender.send(opened);
        }),
        None => {
            let _ = sender.send(false);
        }
    })
    .map_err(|error| error.to_string())?;
    Ok(receiver.await == Ok(true))
}

fn is_app_folder(path: &str) -> bool {
    let target = Path::new(path);
    target.is_absolute() && path.ends_with(".app") && target.is_dir()
}

fn is_found_file(path: &str) -> bool {
    is_found_under(
        path,
        &crate::names::real_home(&std::env::var("HOME").unwrap_or_default()),
    )
}

fn is_found_under(path: &str, home: &str) -> bool {
    Path::new(path).is_absolute()
        && raiden_core::files::kept(path, home)
        && std::fs::symlink_metadata(path).is_ok()
}

pub fn was_found(files: &Files, path: &str) -> bool {
    files.showed(path) && is_found_file(path)
}

#[tauri::command]
pub async fn open_file(
    app: AppHandle,
    files: State<'_, Files>,
    path: String,
    query: String,
    row: usize,
) -> Result<(), String> {
    if !was_found(&files, &path) {
        return Err(format!(
            "Raiden opens only files that file search found, and {path} is not one."
        ));
    }
    let target = path.clone();
    let file = move || Some(NSURL::fileURLWithPath(&NSString::from_str(&target)));
    if !open_url(&app, Open::Url, file).await? {
        return Err(format!("macOS did not open {path}."));
    }
    files.picked(&path, query, row);
    Ok(())
}

#[tauri::command]
pub fn show_in_finder(app: AppHandle, files: State<'_, Files>, path: String) -> Result<(), String> {
    if !is_app_folder(&path) && !was_found(&files, &path) {
        return Err(format!(
            "Raiden shows only apps and the files it finds in Finder, and {path} is neither."
        ));
    }
    crate::hide_panel(&app);
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path));
    NSWorkspace::sharedWorkspace()
        .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[url]));
    Ok(())
}

fn editor_for(file: &Path) -> Option<PathBuf> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(file.to_str()?));
    let app = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&url)?;
    Some(PathBuf::from(app.path()?.to_string()))
}

pub fn open_in_editor(file: &Path) -> Result<(), String> {
    let mut open = Command::new("/usr/bin/open");
    match editor_for(file) {
        Some(editor) => open.arg("-a").arg(editor),
        None => open.arg("-e"),
    };
    let opened = open
        .arg(file)
        .output()
        .map_err(|error| format!("Raiden could not run open: {error}"))?;
    if opened.status.success() {
        return Ok(());
    }
    Err(format!(
        "macOS did not open {}: {}",
        file.display(),
        String::from_utf8_lossy(&opened.stderr).trim()
    ))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use objc2_foundation::{NSString, NSURL};

    use crate::scratch::Scratch;

    use super::{Open, is_app_folder, is_found_file, is_found_under, start_opening, web_link};

    const STARTS_IN: Duration = Duration::from_secs(2);
    const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

    fn slow_app(folder: &Path) -> PathBuf {
        let bundle = folder.join("Slow.app");
        let contents = bundle.join("Contents");
        std::fs::create_dir_all(contents.join("MacOS")).unwrap();
        std::fs::write(
            contents.join("Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Slow</string>
<key>CFBundleIdentifier</key><string>test.raiden.slow</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSUIElement</key><true/>
</dict></plist>"#,
        )
        .unwrap();
        let program = contents.join("MacOS/Slow");
        std::fs::write(
            &program,
            format!("#!/bin/sh\nsleep {}\n", STARTS_IN.as_secs()),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        bundle
    }

    struct Registered(PathBuf);

    impl Drop for Registered {
        fn drop(&mut self) {
            let _ = std::process::Command::new(LSREGISTER)
                .arg("-u")
                .arg(&self.0)
                .status();
        }
    }

    fn open(path: &Path, how: Open) -> (Duration, bool) {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str().unwrap()));
        let (sender, receiver) = mpsc::channel();
        let asked = Instant::now();
        start_opening(&url, how, move |opened| sender.send(opened).unwrap());
        let returned = asked.elapsed();
        (returned, receiver.recv_timeout(STARTS_IN * 5).unwrap())
    }

    #[test]
    fn opening_never_waits_for_the_app_to_start() {
        let scratch = Scratch::new("slow-app");
        let app = Registered(slow_app(&scratch.0));
        let opened = [Open::App, Open::Url].map(|how| open(&app.0, how));
        let missing = [Open::App, Open::Url].map(|how| open(&scratch.0.join("Missing.app"), how));
        for (returned, worked) in opened {
            assert!(worked);
            assert!(returned < STARTS_IN / 4, "waited {returned:?} for the app");
        }
        for (_, worked) in missing {
            assert!(!worked);
        }
    }

    #[test]
    fn opens_only_web_links() {
        assert_eq!(
            web_link(" https://a.example/x_(y) "),
            Ok("https://a.example/x_(y)")
        );
        assert_eq!(web_link("HTTP://a.example"), Ok("HTTP://a.example"));
        for refused in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "data:text/html,hi",
            "x-apple.systempreferences:com.apple.Displays-Settings.extension",
            "ftp://a.example",
            "/Applications/Safari.app",
            "https://",
            "https://a.example/\nfile:///x",
            "https://a.example/ x",
        ] {
            assert!(web_link(refused).is_err(), "{refused} should be refused");
        }
    }

    #[test]
    fn a_file_found_under_a_home_reached_through_a_link_can_be_opened() {
        let base = std::env::temp_dir().join(format!("raiden-linked-home-{}", std::process::id()));
        let real = base.join("real");
        std::fs::create_dir_all(real.join("Documents")).unwrap();
        let real = real.canonicalize().unwrap();
        let file = real.join("Documents/plan.txt");
        std::fs::write(&file, "").unwrap();
        let link = base.join("link");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let link = link.to_str().unwrap();
        let file = file.to_str().unwrap();
        let through_link = is_found_under(file, &crate::names::real_home(link));
        let raw = is_found_under(file, link);
        let _ = std::fs::remove_dir_all(&base);
        assert!(through_link);
        assert!(!raw);
    }

    #[test]
    fn shows_only_absolute_app_folders() {
        let folder = std::env::temp_dir().join(format!("raiden-{}.app", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.with_extension("txt");
        std::fs::write(&file, "").unwrap();
        let shown = is_app_folder(folder.to_str().unwrap());
        let plain_file = is_app_folder(file.to_str().unwrap());
        std::fs::remove_dir(&folder).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(shown);
        assert!(!plain_file);
        assert!(!is_app_folder("Safari.app"));
        assert!(!is_app_folder("/Applications"));
        assert!(!is_app_folder("/nowhere/Missing.app"));
    }

    #[test]
    fn shows_and_opens_only_files_that_search_would_find() {
        let home = std::env::var("HOME").unwrap();
        let folder =
            std::path::Path::new(&home).join(format!("raiden-actions-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("found.txt");
        std::fs::write(&file, "").unwrap();
        let found = is_found_file(file.to_str().unwrap());
        let missing = is_found_file(folder.join("missing.txt").to_str().unwrap());
        let climbing = is_found_file(&format!(
            "{}/../{}/found.txt",
            folder.display(),
            folder.file_name().unwrap().to_str().unwrap()
        ));
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(found);
        assert!(!missing);
        assert!(!climbing);
        assert!(!is_found_file(&format!("{home}/Library/Preferences")));
        assert!(!is_found_file("/etc/hosts"));
        assert!(!is_found_file("found.txt"));
    }
}
