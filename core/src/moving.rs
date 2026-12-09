use std::path::{Path, PathBuf};

pub const DECLINED: &str = "declined-move-to-applications";
pub const TITLE: &str = "Move Raiden to Applications?";
pub const MOVE: &str = "Move to Applications";
pub const NOT_NOW: &str = "Not Now";
pub const NAME: &str = "Raiden.app";
const TRANSLOCATED: &str = "/AppTranslocation/";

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

pub fn translocated(bundle: &Path) -> bool {
    bundle.to_string_lossy().contains(TRANSLOCATED)
}

pub fn temporary(bundle: &Path, read_only_volume: bool) -> bool {
    read_only_volume || bundle.starts_with("/Volumes") || translocated(bundle)
}

pub fn installed(bundle: &Path, home: &Path) -> bool {
    applications(home)
        .iter()
        .any(|folder| bundle.starts_with(folder))
}

pub fn declined_key(bundle: &Path) -> String {
    if translocated(bundle) {
        TRANSLOCATED.to_owned()
    } else {
        bundle.to_string_lossy().into_owned()
    }
}

pub fn should_offer(bundle: &Path, home: &Path, declined: Option<&str>) -> bool {
    !installed(bundle, home) && declined != Some(declined_key(bundle).as_str())
}

pub fn destination(home: &Path, system_writable: bool, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let [system, own] = applications(home).map(|folder| folder.join(NAME));
    if system_writable && exists(&system) {
        system
    } else if exists(&own) || !system_writable {
        own
    } else {
        system
    }
}

pub fn message(bundle: &Path, home: &Path, read_only_volume: bool) -> String {
    if translocated(bundle) {
        "Raiden is running from a temporary copy macOS made of your download. Moved to \
         Applications, it opens at login and stays put."
            .to_owned()
    } else if read_only_volume {
        "Raiden is running from the disk image. Moved to Applications, it opens at login and keeps \
         working after you eject the disk."
            .to_owned()
    } else {
        let parent = bundle.parent().filter(|parent| *parent != home);
        let folder = parent.and_then(Path::file_name).map_or_else(
            || "your home folder".to_owned(),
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
    fn not_now_sticks_for_every_temporary_copy_macos_makes() {
        let home = Path::new(HOME);
        let first = Path::new("/private/var/folders/x/T/AppTranslocation/1111/d/Raiden.app");
        let next = Path::new("/private/var/folders/x/T/AppTranslocation/2222/d/Raiden.app");
        let declined = declined_key(first);
        assert!(!should_offer(next, home, Some(&declined)));
        assert!(temporary(next, false));
        assert!(!temporary(
            Path::new("/Users/me/Downloads/Raiden.app"),
            false
        ));
        assert!(temporary(
            Path::new("/Volumes/SSD/Applications/Raiden.app"),
            false
        ));
        assert!(temporary(Path::new("/Volumes/Raiden/Raiden.app"), true));
    }

    #[test]
    fn it_moves_to_the_shared_folder_when_it_can_write_there() {
        let home = Path::new(HOME);
        let nothing = |_: &Path| false;
        assert_eq!(
            destination(home, true, nothing),
            PathBuf::from("/Applications/Raiden.app")
        );
        assert_eq!(
            destination(home, false, nothing),
            PathBuf::from("/Users/me/Applications/Raiden.app")
        );
    }

    #[test]
    fn it_replaces_the_copy_already_installed() {
        let home = Path::new(HOME);
        let own = |path: &Path| path == Path::new("/Users/me/Applications/Raiden.app");
        assert_eq!(
            destination(home, true, own),
            PathBuf::from("/Users/me/Applications/Raiden.app")
        );
        let shared = |path: &Path| path == Path::new("/Applications/Raiden.app");
        assert_eq!(
            destination(home, true, shared),
            PathBuf::from("/Applications/Raiden.app")
        );
        assert_eq!(
            destination(home, false, shared),
            PathBuf::from("/Users/me/Applications/Raiden.app")
        );
    }

    #[test]
    fn the_message_names_where_it_runs_from() {
        let home = Path::new(HOME);
        let says = |bundle: &str, read_only: bool| message(Path::new(bundle), home, read_only);
        assert!(says("/Volumes/Raiden/Raiden.app", true).contains("disk image"));
        assert!(
            says(
                "/private/var/folders/x/T/AppTranslocation/1234/d/Raiden.app",
                true
            )
            .contains("temporary copy")
        );
        assert!(says("/Users/me/Downloads/Raiden.app", false).contains("from Downloads."));
        assert!(says("/Users/me/Raiden.app", false).contains("from your home folder."));
        assert!(says("/Volumes/SSD/Raiden.app", false).contains("from SSD."));
    }

    #[test]
    fn only_a_copy_in_applications_counts_as_installed() {
        let home = Path::new(HOME);
        assert!(installed(Path::new("/Applications/Raiden.app"), home));
        assert!(installed(
            Path::new("/Users/me/Applications/Raiden.app"),
            home
        ));
        assert!(!installed(
            Path::new("/Users/me/Downloads/Raiden.app"),
            home
        ));
        assert!(!installed(Path::new("/Users/me/Desktop/Raiden.app"), home));
    }
}
