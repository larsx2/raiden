use serde::Serialize;
use serde_json::Value;

pub const VIEW_ID: &str = "raiden:upgrade";
pub const TITLE: &str = "Upgrade Raiden";
pub const LATEST: &str = "https://api.github.com/repos/larsx2/raiden/releases/latest";
pub const PUBLISHER: &str = "github-actions[bot]";
pub const MAX_LISTING: u64 = 1024 * 1024;
pub const MAX_DOWNLOAD: u64 = 256 * 1024 * 1024;
pub const MARKER: &str = "upgraded-to";
const DOWNLOADS: &str = "https://github.com/larsx2/raiden/releases/download/";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    New,
    Fixed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Note {
    pub kind: Kind,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub link: String,
    pub sha256: String,
    pub size: u64,
    pub published: String,
    pub notes: Vec<Note>,
}

/// ```
/// use raiden_core::upgrade::asset_name;
/// assert_eq!(asset_name("aarch64"), "Raiden-arm64.dmg");
/// assert_eq!(asset_name("x86_64"), "Raiden-x86_64.dmg");
/// ```
pub fn asset_name(arch: &str) -> String {
    let arch = if arch == "aarch64" { "arm64" } else { arch };
    format!("Raiden-{arch}.dmg")
}

/// ```
/// use raiden_core::upgrade::version;
/// assert_eq!(version("0.3.0"), Some((0, 3, 0)));
/// assert_eq!(version("v1.12.4"), None);
/// assert_eq!(version("0.3.0-beta.1"), None);
/// assert_eq!(version("0.3"), None);
/// ```
pub fn version(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.split('.');
    let mut next = || {
        parts
            .next()
            .filter(|part| {
                !part.is_empty() && part.len() <= 9 && part.bytes().all(|b| b.is_ascii_digit())
            })?
            .parse()
            .ok()
    };
    let found = (next()?, next()?, next()?);
    parts.next().is_none().then_some(found)
}

/// ```
/// use raiden_core::upgrade::newer;
/// assert!(newer("0.3.0", "0.4.0"));
/// assert!(newer("0.9.0", "0.10.0"));
/// assert!(!newer("0.3.0", "0.3.0"));
/// assert!(!newer("0.4.0", "0.3.9"));
/// assert!(!newer("0.3.0", "nonsense"));
/// ```
pub fn newer(current: &str, candidate: &str) -> bool {
    matches!((version(current), version(candidate)), (Some(now), Some(next)) if next > now)
}

pub fn notes(body: &str) -> Vec<Note> {
    let mut kind = None;
    let mut found = Vec::new();
    for line in body.lines() {
        let line = line.trim();
        if let Some(heading) = line.strip_prefix("## ") {
            kind = match heading.trim() {
                "New" => Some(Kind::New),
                "Fixed" => Some(Kind::Fixed),
                _ => None,
            };
            continue;
        }
        let (Some(kind), Some(text)) = (kind, line.strip_prefix("- ")) else {
            continue;
        };
        let text = without_number(text.trim());
        if !text.is_empty() {
            found.push(Note {
                kind,
                text: text.chars().take(200).collect(),
            });
        }
    }
    found.truncate(12);
    found
}

fn without_number(text: &str) -> &str {
    let Some(open) = text.rfind(" (#") else {
        return text;
    };
    let tail = &text[open + 3..];
    let number = tail.strip_suffix(')').unwrap_or_default();
    if !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) {
        &text[..open]
    } else {
        text
    }
}

fn sha256_of(digest: &str) -> Option<String> {
    let hex = digest.strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| hex.to_ascii_lowercase())
}

pub fn latest(answer: &str, wanted: &str) -> Result<Release, String> {
    let found: Value = serde_json::from_str(answer)
        .map_err(|_| "GitHub's answer was not a release.".to_owned())?;
    if found["draft"] != false || found["prerelease"] != false {
        return Err("The newest release is not a finished one.".to_owned());
    }
    if found["immutable"] != true {
        return Err("The newest release is not locked, so Raiden won't install it.".to_owned());
    }
    if found["author"]["login"] != PUBLISHER {
        return Err("The newest release was not made by Raiden's release workflow.".to_owned());
    }
    let tag = found["tag_name"].as_str().unwrap_or_default();
    let version = tag
        .strip_prefix('v')
        .filter(|number| self::version(number).is_some())
        .ok_or_else(|| "The newest release has no version number Raiden can read.".to_owned())?;
    let asset = found["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|asset| asset["name"] == wanted)
        .ok_or_else(|| format!("The newest release has no {wanted}."))?;
    let link = format!("{DOWNLOADS}{tag}/{wanted}");
    let sha256 = asset["digest"].as_str().and_then(sha256_of);
    let size = asset["size"]
        .as_u64()
        .filter(|size| (1..=MAX_DOWNLOAD).contains(size));
    match (
        asset["state"].as_str(),
        asset["browser_download_url"].as_str(),
        sha256,
        size,
    ) {
        (Some("uploaded"), Some(given), Some(sha256), Some(size)) if given == link => Ok(Release {
            version: version.to_owned(),
            link,
            sha256,
            size,
            published: found["published_at"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            notes: notes(found["body"].as_str().unwrap_or_default()),
        }),
        _ => Err(format!(
            "The newest release's {wanted} is not one Raiden can check."
        )),
    }
}

/// ```
/// use raiden_core::upgrade::team;
/// assert_eq!(team("Identifier=dev.raiden\nTeamIdentifier=AB12CD34EF\n"), Some("AB12CD34EF".to_owned()));
/// assert_eq!(team("TeamIdentifier=not set\n"), None);
/// assert_eq!(team("Signature=adhoc\n"), None);
/// assert_eq!(team("TeamIdentifier=AB12CD34EF\nTeamIdentifier=ZZ99\n"), None);
/// ```
pub fn team(details: &str) -> Option<String> {
    let mut found = details
        .lines()
        .filter_map(|line| line.strip_prefix("TeamIdentifier="));
    let team = found.next()?;
    (found.next().is_none() && is_team(team)).then(|| team.to_owned())
}

fn is_team(text: &str) -> bool {
    (1..=20).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn is_bundle_id(text: &str) -> bool {
    (1..=200).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-')
}

/// ```
/// use raiden_core::upgrade::requirement;
/// let rule = requirement("AB12CD34EF", "dev.raiden").expect("a rule");
/// assert!(rule.contains("certificate leaf[subject.OU] = \"AB12CD34EF\""));
/// assert!(rule.contains("identifier \"dev.raiden\""));
/// assert_eq!(requirement("AB\" or true", "dev.raiden"), None);
/// assert_eq!(requirement("AB12CD34EF", "dev.raiden\" or anchor"), None);
/// ```
pub fn requirement(team: &str, id: &str) -> Option<String> {
    (is_team(team) && is_bundle_id(id)).then(|| {
        format!(
            "=anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists and certificate leaf[subject.OU] = \"{team}\" and identifier \"{id}\""
        )
    })
}

pub fn listing_arguments(seconds: u64) -> Vec<String> {
    curl(&[
        "--max-redirs",
        "0",
        "--max-time",
        &seconds.to_string(),
        "--max-filesize",
        &MAX_LISTING.to_string(),
        "--header",
        "Accept: application/vnd.github+json",
        "--header",
        "X-GitHub-Api-Version: 2022-11-28",
        "--output",
        "-",
        "--url",
        LATEST,
    ])
}

pub fn download_arguments(release: &Release, into: &str, seconds: u64) -> Vec<String> {
    curl(&[
        "--location",
        "--max-redirs",
        "3",
        "--max-time",
        &seconds.to_string(),
        "--max-filesize",
        &release.size.to_string(),
        "--output",
        into,
        "--url",
        &release.link,
    ])
}

fn curl(more: &[&str]) -> Vec<String> {
    [
        "--disable",
        "--silent",
        "--show-error",
        "--fail",
        "--globoff",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--connect-timeout",
        "10",
        "--user-agent",
        "Raiden",
    ]
    .iter()
    .chain(more)
    .map(|word| (*word).to_owned())
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    type Change = Box<dyn Fn(&mut Value)>;

    const DIGEST: &str = "sha256:5e884898da28047151d0e56f8dc6292773603d0d6aabbdd62a11ef721d1542d8";

    fn release(change: impl Fn(&mut Value)) -> String {
        let mut found = serde_json::json!({
            "tag_name": "v0.4.0",
            "draft": false,
            "prerelease": false,
            "immutable": true,
            "author": { "login": PUBLISHER },
            "published_at": "2027-01-04T10:00:00Z",
            "body": "## New\n\n- Upgrade Raiden from Raiden itself (#45)\n- Lanterns light the harbor\n\n## Fixed\n\n- The tide table opens at once (#41)\n\nEvery change: https://github.com/larsx2/raiden/compare/v0.3.0...v0.4.0\n",
            "assets": [
                {
                    "name": "Raiden-arm64.dmg",
                    "state": "uploaded",
                    "size": 8_000_000,
                    "digest": DIGEST,
                    "browser_download_url": "https://github.com/larsx2/raiden/releases/download/v0.4.0/Raiden-arm64.dmg"
                },
                {
                    "name": "Raiden-arm64.dmg.sha256",
                    "state": "uploaded",
                    "size": 83,
                    "digest": DIGEST,
                    "browser_download_url": "https://github.com/larsx2/raiden/releases/download/v0.4.0/Raiden-arm64.dmg.sha256"
                }
            ]
        });
        change(&mut found);
        found.to_string()
    }

    #[test]
    fn reads_a_locked_release_made_by_the_workflow() {
        let found = latest(&release(|_| {}), "Raiden-arm64.dmg").expect("a release");
        assert_eq!(found.version, "0.4.0");
        assert_eq!(
            found.link,
            "https://github.com/larsx2/raiden/releases/download/v0.4.0/Raiden-arm64.dmg"
        );
        assert_eq!(found.sha256, &DIGEST[7..]);
        assert_eq!(found.size, 8_000_000);
        assert_eq!(found.published, "2027-01-04T10:00:00Z");
        assert_eq!(
            found.notes,
            [
                Note {
                    kind: Kind::New,
                    text: "Upgrade Raiden from Raiden itself".to_owned()
                },
                Note {
                    kind: Kind::New,
                    text: "Lanterns light the harbor".to_owned()
                },
                Note {
                    kind: Kind::Fixed,
                    text: "The tide table opens at once".to_owned()
                },
            ]
        );
    }

    #[test]
    fn refuses_a_release_it_cannot_trust() {
        let refused: [(&str, Change); 12] = [
            ("draft", Box::new(|found| found["draft"] = true.into())),
            (
                "prerelease",
                Box::new(|found| found["prerelease"] = true.into()),
            ),
            (
                "unlocked",
                Box::new(|found| found["immutable"] = false.into()),
            ),
            (
                "no lock flag",
                Box::new(|found| found["immutable"] = Value::Null),
            ),
            (
                "someone else",
                Box::new(|found| found["author"]["login"] = "harbor-pilot".into()),
            ),
            (
                "bad tag",
                Box::new(|found| found["tag_name"] = "latest".into()),
            ),
            (
                "no file",
                Box::new(|found| found["assets"][0]["name"] = "Other.dmg".into()),
            ),
            (
                "still uploading",
                Box::new(|found| found["assets"][0]["state"] = "starter".into()),
            ),
            (
                "no digest",
                Box::new(|found| found["assets"][0]["digest"] = Value::Null),
            ),
            (
                "short digest",
                Box::new(|found| found["assets"][0]["digest"] = "sha256:abc".into()),
            ),
            (
                "too big",
                Box::new(|found| found["assets"][0]["size"] = (MAX_DOWNLOAD + 1).into()),
            ),
            (
                "elsewhere",
                Box::new(|found| {
                    found["assets"][0]["browser_download_url"] =
                        "https://example.com/v0.4.0/Raiden-arm64.dmg".into();
                }),
            ),
        ];
        for (why, change) in refused {
            assert!(
                latest(&release(change), "Raiden-arm64.dmg").is_err(),
                "{why}"
            );
        }
        assert!(latest("not json", "Raiden-arm64.dmg").is_err());
        assert!(latest(&release(|_| {}), "Raiden-x86_64.dmg").is_err());
    }

    #[test]
    fn keeps_only_the_new_and_fixed_lines_without_their_numbers() {
        let found = notes(
            "## New\n\n- Tide (#1)\n- Keeps (draft) as is\n\n## Other\n\n- Skipped\n\n## Fixed\n- Harbor (#22)\nEvery change: x\n",
        );
        let texts: Vec<&str> = found.iter().map(|note| note.text.as_str()).collect();
        assert_eq!(texts, ["Tide", "Keeps (draft) as is", "Harbor"]);
        assert_eq!(notes("").len(), 0);
        let many = (0..20)
            .map(|at| format!("- Line {at}\n"))
            .collect::<String>();
        assert_eq!(notes(&format!("## New\n{many}")).len(), 12);
    }

    #[test]
    fn asks_github_and_downloads_over_https_only_with_limits() {
        let asked = listing_arguments(20);
        assert!(asked.windows(2).any(|pair| pair == ["--proto", "=https"]));
        assert!(asked.windows(2).any(|pair| pair == ["--max-redirs", "0"]));
        assert_eq!(asked.last().map(String::as_str), Some(LATEST));
        let found = latest(&release(|_| {}), "Raiden-arm64.dmg").expect("a release");
        let download = download_arguments(&found, "/tmp/harbor/Raiden.dmg", 600);
        assert!(
            download
                .windows(2)
                .any(|pair| pair == ["--proto-redir", "=https"])
        );
        assert!(
            download
                .windows(2)
                .any(|pair| pair == ["--max-filesize", "8000000"])
        );
        assert!(
            download
                .windows(2)
                .any(|pair| pair == ["--output", "/tmp/harbor/Raiden.dmg"])
        );
        assert_eq!(download.last(), Some(&found.link));
    }
}
