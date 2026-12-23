use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use raiden_core::{moving::NAME, upgrade::MARKER};
use serde::{Deserialize, Serialize};

const CHANGED: &str = "Raiden changed since launch. Restart Raiden and try again.";

type Node = (u64, u64);

fn directory(path: &Path) -> io::Result<Node> {
    let meta = path.symlink_metadata()?;
    if !meta.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    Ok((meta.dev(), meta.ino()))
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct Identity {
    bundle: Node,
    plist: Node,
    version: String,
}

impl Identity {
    pub(super) fn running(bundle: &Path, current: &str) -> Result<Self, String> {
        let identity = Self::read(bundle)?;
        if identity.version != current {
            return Err(CHANGED.into());
        }
        Ok(identity)
    }

    pub(super) fn read(bundle: &Path) -> Result<Self, String> {
        let invalid = "Raiden couldn't identify the app. Your copy is untouched.";
        let node = directory(bundle).map_err(|_| invalid)?;
        let contents = bundle.join("Contents");
        directory(&contents).map_err(|_| invalid)?;
        let plist = contents
            .join("Info.plist")
            .symlink_metadata()
            .map_err(|_| invalid)?;
        if !plist.is_file() {
            return Err(invalid.into());
        }
        Ok(Self {
            bundle: node,
            plist: (plist.dev(), plist.ino()),
            version: super::info(bundle, "CFBundleShortVersionString").ok_or(invalid)?,
        })
    }
}

#[derive(Deserialize, Serialize)]
struct Transaction {
    id: u64,
    folder: Node,
    bundle: PathBuf,
    previous: Identity,
    installed: Identity,
}

impl Transaction {
    fn save(&self, folder: &Path, marker: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec(self)?;
        File::create_new(folder.join(MARKER))?.write_all(&bytes)?;
        let temp = marker.with_file_name(format!("{MARKER}.{:016x}.tmp", self.id));
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .and_then(|_| fs::rename(&temp, marker))
            .inspect_err(|_| {
                let _ = fs::remove_file(&temp);
            })
    }
}

fn sibling(bundle: &Path, id: u64) -> PathBuf {
    bundle.with_file_name(format!(".Raiden-upgrade-{id:016x}"))
}

pub(super) struct Staging {
    id: u64,
    folder: Node,
    path: PathBuf,
    swapped: bool,
}

impl Staging {
    pub(super) fn new(bundle: &Path) -> Result<Self, String> {
        let failed =
            |e| format!("Raiden couldn't prepare the upgrade: {e}. Your copy is untouched.");
        let mut bytes = [0; 8];
        File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(&mut bytes))
            .map_err(failed)?;
        let id = u64::from_ne_bytes(bytes);
        let folder = sibling(bundle, id);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&folder)
            .map_err(failed)?;
        Ok(Self {
            id,
            folder: directory(&folder).map_err(failed)?,
            path: folder.join(NAME),
            swapped: false,
        })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn replace(
        mut self,
        bundle: &Path,
        original: &Identity,
        state: &Path,
        version: &str,
    ) -> Result<(), String> {
        let folder = sibling(bundle, self.id);
        let installed = Identity::read(self.path())?;
        if installed.version != version || directory(&folder).ok() != Some(self.folder) {
            return Err("The staged update changed. Your copy is untouched.".into());
        }
        let receipt = Transaction {
            id: self.id,
            folder: self.folder,
            bundle: bundle.to_owned(),
            previous: original.clone(),
            installed,
        };
        let marker = state.join(MARKER);
        let failed =
            |e| format!("Raiden couldn't record the upgrade: {e}. Your copy is untouched.");
        fs::create_dir_all(state).map_err(failed)?;
        let lock = File::open(state).map_err(failed)?;
        lock.try_lock().map_err(|e| failed(e.into()))?;
        if Identity::read(bundle)? != *original {
            return Err(CHANGED.into());
        }
        receipt.save(&folder, &marker).map_err(failed)?;
        if let Err(error) = swap(bundle, original, self.path()) {
            let _ = fs::remove_file(marker);
            return Err(error);
        }
        self.swapped = true;
        Ok(())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.swapped
            && let Some(folder) = self.path.parent()
            && directory(folder).ok() == Some(self.folder)
        {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

fn swap(bundle: &Path, original: &Identity, staged: &Path) -> Result<(), String> {
    let path = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(|e| e.to_string());
    let from = path(staged)?;
    let to = path(bundle)?;
    if Identity::read(bundle)? != *original {
        return Err(CHANGED.into());
    }
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) } != 0 {
        let error = io::Error::last_os_error();
        return Err(format!(
            "Raiden couldn't put the new version in place: {error}. Your copy is untouched."
        ));
    }
    Ok(())
}

fn read_marker(path: &Path) -> Option<Vec<u8>> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.len() > 4096 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

pub(super) fn finish(state: &Path, bundle: &Path, current: &str) -> bool {
    let marker = state.join(MARKER);
    let Ok(lock) = File::open(state) else {
        return false;
    };
    if lock.try_lock().is_err() {
        return false;
    }
    let Some(bytes) = read_marker(&marker) else {
        return false;
    };
    let Ok(tx) = serde_json::from_slice::<Transaction>(&bytes) else {
        return false;
    };
    if tx.bundle != bundle {
        return false;
    }
    let swapped = tx.installed.version == current;
    let (running, staged) = if swapped {
        (tx.installed, tx.previous)
    } else if tx.previous.version == current {
        (tx.previous, tx.installed)
    } else {
        return false;
    };
    let folder = sibling(bundle, tx.id);
    let receipt = folder.join(MARKER);
    let backup = folder.join(NAME);
    if directory(&folder).ok() != Some(tx.folder)
        || read_marker(&receipt).as_ref() != Some(&bytes)
        || Identity::read(bundle).ok() != Some(running)
        || Identity::read(&backup).ok() != Some(staged)
        || fs::remove_dir_all(backup).is_err()
    {
        return false;
    }
    let _ = fs::remove_file(receipt);
    let _ = fs::remove_dir(folder);
    fs::remove_file(marker).is_ok() && swapped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;
    use std::os::unix::fs::symlink;

    fn app(path: &Path, version: &str) -> Identity {
        fs::create_dir_all(path.join("Contents")).unwrap();
        let mut info = plist::Dictionary::new();
        info.insert("CFBundleShortVersionString".into(), version.into());
        plist::to_file_xml(path.join("Contents/Info.plist"), &info).unwrap();
        Identity::read(path).unwrap()
    }

    #[test]
    fn only_the_installed_update_can_retire_the_previous_copy() {
        let scratch = Scratch::with_state("exchange-success");
        let bundle = scratch.at(NAME);
        let original = app(&bundle, "1");
        let stage = Staging::new(&bundle).unwrap();
        let backup = stage.path().to_owned();
        assert!(!backup.exists());
        let update = app(&backup, "2");
        let state = scratch.state();
        stage.replace(&bundle, &original, &state, "2").unwrap();
        assert_eq!(Identity::read(&bundle).unwrap(), update);
        assert!(!finish(&state, &bundle, "1"));
        let moved = scratch.at("Moved.app");
        fs::rename(&bundle, &moved).unwrap();
        app(&bundle, "2");
        assert!(!finish(&state, &moved, "2"));
        assert!(!finish(&state, &bundle, "2"));
        assert_eq!(Identity::read(&backup).unwrap(), original);
        fs::remove_dir_all(&bundle).unwrap();
        fs::rename(moved, &bundle).unwrap();
        assert!(finish(&state, &bundle, "2"));
        assert!(!backup.parent().unwrap().exists());
        assert!(!state.join(MARKER).exists());
    }

    #[test]
    fn an_interrupted_exchange_cleans_only_the_verified_uninstalled_copy() {
        let scratch = Scratch::with_state("exchange-interrupted");
        let bundle = scratch.at(NAME);
        let original = app(&bundle, "2");
        assert!(Identity::running(&bundle, "1").is_err());
        let stage = Staging::new(&bundle).unwrap();
        let staged = stage.path().to_owned();
        let update = app(&staged, "3");
        let state = scratch.state();
        stage.replace(&bundle, &original, &state, "3").unwrap();
        swap(&bundle, &update, &staged).unwrap();
        assert!(!finish(&state, &bundle, "2"));
        assert_eq!(Identity::read(&bundle).unwrap(), original);
        assert!(!staged.exists());
        assert!(!state.join(MARKER).exists());
    }

    #[test]
    fn missing_staging_leaves_the_installation_alone() {
        let scratch = Scratch::with_state("exchange-missing");
        let bundle = scratch.at(NAME);
        let original = app(&bundle, "1");
        let stage = Staging::new(&bundle).unwrap();
        let folder = stage.path().parent().unwrap().to_owned();
        assert!(
            stage
                .replace(&bundle, &original, &scratch.state(), "2")
                .is_err()
        );
        assert!(!folder.exists());
        assert_eq!(Identity::read(&bundle).unwrap(), original);
    }

    #[test]
    fn a_replacement_since_startup_is_not_overwritten() {
        let scratch = Scratch::with_state("exchange-replaced");
        let bundle = scratch.at(NAME);
        let original = app(&bundle, "1");
        let stage = Staging::new(&bundle).unwrap();
        app(stage.path(), "2");
        fs::rename(&bundle, scratch.at("Moved.app")).unwrap();
        let replacement = app(&bundle, "1");
        assert!(
            stage
                .replace(&bundle, &original, &scratch.state(), "2")
                .is_err()
        );
        assert_eq!(Identity::read(&bundle).unwrap(), replacement);
        assert!(!scratch.state().join(MARKER).exists());
    }

    #[test]
    fn a_stale_marker_does_not_block_an_upgrade_or_cost_the_earlier_backup() {
        let scratch = Scratch::with_state("exchange-preserved");
        let bundle = scratch.at(NAME);
        let original = app(&bundle, "1");
        let stage = Staging::new(&bundle).unwrap();
        let backup = stage.path().to_owned();
        let update = app(&backup, "2");
        let state = scratch.state();
        fs::write(state.join(MARKER), b"{").unwrap();
        stage.replace(&bundle, &original, &state, "2").unwrap();
        let next = Staging::new(&bundle).unwrap();
        app(next.path(), "3");
        next.replace(&bundle, &update, &state, "3").unwrap();
        assert!(finish(&state, &bundle, "3"));
        assert_eq!(Identity::read(&backup).unwrap(), original);
    }

    #[test]
    fn replacing_a_marker_does_not_follow_a_symlink() {
        let scratch = Scratch::with_state("exchange-marker-link");
        let bundle = scratch.at(NAME);
        let original = app(&bundle, "1");
        let stage = Staging::new(&bundle).unwrap();
        app(stage.path(), "2");
        let state = scratch.state();
        let outside = scratch.outside("other");
        fs::write(&outside, "unrelated").unwrap();
        symlink(&outside, state.join(MARKER)).unwrap();
        stage.replace(&bundle, &original, &state, "2").unwrap();
        assert!(finish(&state, &bundle, "2"));
        assert_eq!(fs::read_to_string(outside).unwrap(), "unrelated");
    }

    #[test]
    fn invalid_marker_or_substituted_backup_never_authorizes_deletion() {
        let scratch = Scratch::with_state("exchange-invalid");
        let bundle = scratch.at(NAME);
        let original = app(&bundle, "1");
        let stage = Staging::new(&bundle).unwrap();
        let backup = stage.path().to_owned();
        app(&backup, "2");
        let state = scratch.state();
        stage.replace(&bundle, &original, &state, "2").unwrap();
        let marker = state.join(MARKER);
        let valid = fs::read(&marker).unwrap();
        fs::write(&marker, "../home").unwrap();
        assert!(!finish(&state, &bundle, "2"));
        assert_eq!(Identity::read(&backup).unwrap(), original);
        fs::write(marker, valid).unwrap();
        let moved = scratch.at("Moved.app");
        fs::rename(&backup, &moved).unwrap();
        symlink(&moved, &backup).unwrap();
        assert!(!finish(&state, &bundle, "2"));
        assert_eq!(Identity::read(&moved).unwrap(), original);
        assert!(backup.is_symlink());
    }
}
