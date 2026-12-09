use std::path::{Path, PathBuf};

pub const DECLINED: &str = "declined-move-to-applications";
pub const TITLE: &str = "Move Raiden to Applications?";
pub const MOVE: &str = "Move to Applications";
pub const NOT_NOW: &str = "Not Now";

/// ```
/// use std::path::Path;
/// use raiden_core::moving::bundle_of;
/// let exe = Path::new("/Volumes/Raiden/Raiden.app/Contents/MacOS/raiden");
/// assert_eq!(bundle_of(exe), Some(Path::new("/Volumes/Raiden/Raiden.app").to_path_buf()));
/// assert_eq!(bundle_of(Path::new("/Users/me/raiden/target/release/raiden")), None);
/// ```
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let shaped = macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && bundle.extension()? == "app";
    shaped.then(|| bundle.to_path_buf())
}

fn applications(home: &Path) -> [PathBuf; 2] {
    [PathBuf::from("/Applications"), home.join("Applications")]
}

pub fn should_offer(bundle: &Path, home: &Path, declined: Option<&str>) -> bool {
    let installed = applications(home)
        .iter()
        .any(|folder| bundle.starts_with(folder));
    !installed && declined != bundle.to_str()
}

pub fn destination(
    bundle: &Path,
    home: &Path,
    system_writable: bool,
    exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let name = bundle.file_name()?;
    let [system, own] = applications(home).map(|folder| folder.join(name));
    let installed = [&system, &own].into_iter().find(|path| exists(path));
    let chosen = installed.unwrap_or(if system_writable { &system } else { &own });
    Some(chosen.clone())
}

pub fn read_only(bundle: &Path) -> bool {
    bundle.starts_with("/Volumes") || bundle.to_string_lossy().contains("/AppTranslocation/")
}

pub fn message(bundle: &Path) -> String {
    if read_only(bundle) {
        "Raiden is running from the disk image. Moved to Applications, it opens at login and keeps \
         working after you eject the disk."
            .to_owned()
    } else {
        let folder = bundle.parent().and_then(Path::file_name).map_or_else(
            || "this folder".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        format!(
            "Raiden is running from {folder}. Moved to Applications, it opens at login and stays \
             where macOS expects it."
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/Users/me";

    #[test]
    fn a_copy_in_applications_is_left_alone() {
        let home = Path::new(HOME);
        assert!(!should_offer(
            Path::new("/Applications/Raiden.app"),
            home,
            None
        ));
        assert!(!should_offer(
            Path::new("/Users/me/Applications/Raiden.app"),
            home,
            None
        ));
        assert!(!should_offer(
            Path::new("/Applications/Tools/Raiden.app"),
            home,
            None
        ));
    }

    #[test]
    fn a_copy_elsewhere_is_offered_the_move_until_declined_there() {
        let home = Path::new(HOME);
        let disk = Path::new("/Volumes/Raiden/Raiden.app");
        assert!(should_offer(disk, home, None));
        assert!(!should_offer(
            disk,
            home,
            Some("/Volumes/Raiden/Raiden.app")
        ));
        assert!(should_offer(
            Path::new("/Users/me/Downloads/Raiden.app"),
            home,
            Some("/Volumes/Raiden/Raiden.app")
        ));
        assert!(should_offer(
            Path::new("/Applications Old/Raiden.app"),
            home,
            None
        ));
    }

    #[test]
    fn it_moves_to_the_shared_folder_when_it_can_write_there() {
        let home = Path::new(HOME);
        let disk = Path::new("/Volumes/Raiden/Raiden.app");
        let nothing = |_: &Path| false;
        assert_eq!(
            destination(disk, home, true, nothing),
            Some(PathBuf::from("/Applications/Raiden.app"))
        );
        assert_eq!(
            destination(disk, home, false, nothing),
            Some(PathBuf::from("/Users/me/Applications/Raiden.app"))
        );
    }

    #[test]
    fn it_replaces_the_copy_already_installed() {
        let home = Path::new(HOME);
        let disk = Path::new("/Volumes/Raiden/Raiden.app");
        let own = |path: &Path| path == Path::new("/Users/me/Applications/Raiden.app");
        assert_eq!(
            destination(disk, home, true, own),
            Some(PathBuf::from("/Users/me/Applications/Raiden.app"))
        );
        let shared = |path: &Path| path == Path::new("/Applications/Raiden.app");
        assert_eq!(
            destination(disk, home, false, shared),
            Some(PathBuf::from("/Applications/Raiden.app"))
        );
    }

    #[test]
    fn the_message_names_where_it_runs_from() {
        assert!(message(Path::new("/Volumes/Raiden/Raiden.app")).contains("disk image"));
        assert!(
            message(Path::new(
                "/private/var/folders/x/T/AppTranslocation/1234/d/Raiden.app"
            ))
            .contains("disk image")
        );
        assert!(message(Path::new("/Users/me/Downloads/Raiden.app")).contains("from Downloads."));
    }
}
