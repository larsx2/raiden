use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, SystemTime};

use raiden_core::upgrade::{self, Release};
use serde::{Deserialize, Serialize};

use super::{EVERY, RETRY};

const FILE: &str = "upgrade-check.json";
const MAX_BYTES: u64 = 2 * upgrade::MAX_LISTING + 4096;

pub(super) struct Cached {
    pub(super) due: SystemTime,
    pub(super) release: Option<Release>,
    pub(super) problem: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Check<S> {
    checked: SystemTime,
    interval: Duration,
    listing: Option<S>,
    problem: Option<S>,
}

fn read(state: &Path, now: SystemTime) -> Option<(Cached, Option<String>)> {
    let file = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(state.join(FILE))
        .ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let check: Check<String> = serde_json::from_slice(&bytes).ok()?;
    let interval = check.interval;
    if !(interval == EVERY || (interval == RETRY && check.problem.is_some()))
        || (check.listing.is_none() && check.problem.is_none())
    {
        return None;
    }
    let release = match &check.listing {
        Some(raw) if raw.len() as u64 <= upgrade::MAX_LISTING => {
            Some(upgrade::latest(raw, &upgrade::asset_name(std::env::consts::ARCH)).ok()?)
        }
        Some(_) => return None,
        None => None,
    };
    let cached = Cached {
        due: if check.checked > now {
            now
        } else {
            check.checked.checked_add(interval)?
        },
        release,
        problem: check.problem,
    };
    Some((cached, check.listing))
}

pub(super) fn load(state: &Path, now: SystemTime) -> Option<Cached> {
    read(state, now).map(|(cached, _)| cached)
}

pub(super) fn save(state: &Path, now: SystemTime, listing: Result<&str, &str>, interval: Duration) {
    let previous;
    let (listing, problem) = match listing {
        Ok(raw) => (Some(raw), None),
        Err(why) => {
            previous = read(state, now).and_then(|(_, raw)| raw);
            (previous.as_deref(), Some(why))
        }
    };
    let check = Check {
        checked: now,
        interval,
        listing,
        problem,
    };
    let Ok(bytes) = serde_json::to_vec(&check) else {
        return;
    };
    if bytes.len() as u64 > MAX_BYTES || fs::create_dir_all(state).is_err() {
        return;
    }
    let temp = state.join(format!("{FILE}.{}.tmp", std::process::id()));
    let Ok(mut file) = fs::File::create_new(&temp) else {
        return;
    };
    if file
        .write_all(&bytes)
        .and_then(|_| fs::rename(&temp, state.join(FILE)))
        .is_err()
    {
        let _ = fs::remove_file(temp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;
    use std::time::UNIX_EPOCH;

    fn listing() -> String {
        let name = upgrade::asset_name(std::env::consts::ARCH);
        let url = format!("https://github.com/larsx2/raiden/releases/download/v1.2.3/{name}");
        serde_json::json!({
            "tag_name": "v1.2.3", "immutable": true, "draft": false, "prerelease": false,
            "author": { "login": upgrade::PUBLISHER },
            "assets": [{
                "name": name, "browser_download_url": url, "state": "uploaded",
                "size": 1024, "digest": format!("sha256:{}", "a".repeat(64))
            }]
        })
        .to_string()
    }

    #[test]
    fn restarting_keeps_the_deadline_and_the_last_release_even_offline() {
        let scratch = Scratch::with_state("upgrade-cache-restart");
        let state = scratch.state();
        let checked = UNIX_EPOCH + Duration::from_secs(100);
        save(&state, checked, Ok(&listing()), EVERY);
        let cached = load(&state, checked + Duration::from_secs(1)).unwrap();
        assert_eq!(cached.due, checked + EVERY);
        assert_eq!(cached.release.unwrap().version, "1.2.3");
        assert!(cached.problem.is_none());

        let offline = checked + EVERY;
        save(&state, offline, Err("offline"), RETRY);
        let cached = load(&state, offline + RETRY).unwrap();
        assert_eq!(cached.due, offline + RETRY);
        assert_eq!(cached.release.unwrap().version, "1.2.3");
        assert_eq!(cached.problem.as_deref(), Some("offline"));

        save(&state, offline + RETRY, Err("invalid release"), EVERY);
        let cached = load(&state, offline + RETRY).unwrap();
        assert_eq!(cached.due, offline + RETRY + EVERY);
        assert_eq!(cached.release.unwrap().version, "1.2.3");
    }

    #[test]
    fn the_first_failed_check_also_backs_off() {
        let scratch = Scratch::with_state("upgrade-cache-offline");
        let state = scratch.state();
        save(&state, UNIX_EPOCH, Err("offline"), RETRY);
        let cached = load(&state, UNIX_EPOCH).unwrap();
        assert_eq!(cached.due, UNIX_EPOCH + RETRY);
        assert!(cached.release.is_none());
        assert_eq!(cached.problem.as_deref(), Some("offline"));
    }

    #[test]
    fn invalid_data_and_clock_rollback_cannot_postpone_a_check() {
        let scratch = Scratch::with_state("upgrade-cache-invalid");
        let state = scratch.state();
        let now = UNIX_EPOCH + EVERY;
        let path = state.join(FILE);
        assert!(load(&state, now).is_none());
        fs::write(&path, "{").unwrap();
        assert!(load(&state, now).is_none());
        save(&state, now, Ok(&listing()), EVERY);
        let rolled_back = load(&state, UNIX_EPOCH).unwrap();
        assert_eq!(rolled_back.due, UNIX_EPOCH);
        assert_eq!(rolled_back.release.unwrap().version, "1.2.3");
        save(&state, now, Ok(&listing()), EVERY * 2);
        assert!(load(&state, now).is_none());
        save(&state, now, Ok(&listing()), EVERY);
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replace("github.com", "example.com")).unwrap();
        assert!(load(&state, now).is_none());
        save(&state, now, Err("offline"), RETRY);
        assert!(load(&state, now).unwrap().release.is_none());
    }
}
