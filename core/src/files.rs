use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::{search, usage};

pub const SHORTEST: usize = 3;
pub const SHOWN: usize = 8;
pub const GATHERED: usize = 5000;
const CLOSENESS_STEP: f32 = 2.5;

const PACKAGES: [&str; 12] = [
    "app",
    "appex",
    "bundle",
    "framework",
    "kext",
    "musiclibrary",
    "photoslibrary",
    "plugin",
    "xcarchive",
    "xcodeproj",
    "xcworkspace",
    "xpc",
];
const NOISE: [&str; 8] = [
    "node_modules",
    "__pycache__",
    "site-packages",
    "dist-packages",
    "Caches",
    "DerivedData",
    "Pods",
    "target",
];
const ICLOUD_DRIVE: &str = "Library/Mobile Documents/com~apple~CloudDocs/";
const LEFT_OUT_AT_HOME: [&str; 2] = ["Library", "Applications"];
pub const ANY_ITEM: &str = "public.item";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    File,
    Folder,
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub path: String,
    pub used_at: Option<f64>,
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FileRow {
    pub name: String,
    pub path: String,
    pub folder: String,
    pub icon: String,
}

fn words(query: &str) -> Vec<&str> {
    query.split_whitespace().collect()
}

/// ```
/// assert!(!raiden_core::files::searchable("ab"));
/// assert!(!raiden_core::files::searchable(" a b "));
/// assert!(raiden_core::files::searchable("abc"));
/// ```
pub fn searchable(query: &str) -> bool {
    words(query)
        .iter()
        .any(|word| word.chars().count() >= SHORTEST)
}

fn escaped(word: &str) -> String {
    word.chars()
        .flat_map(|letter| match letter {
            '\\' | '"' | '*' | '?' => vec!['\\', letter],
            other if other.is_control() => vec![' '],
            other => vec![other],
        })
        .collect()
}

/// ```
/// use raiden_core::files::spotlight_query;
/// assert_eq!(
///     spotlight_query("AGENTS.md").as_deref(),
///     Some(r#"kMDItemFSName == "*AGENTS.md*"cd"#),
/// );
/// assert_eq!(spotlight_query("ab"), None);
/// ```
pub fn spotlight_query(query: &str) -> Option<String> {
    if !searchable(query) {
        return None;
    }
    let parts: Vec<String> = words(query)
        .into_iter()
        .map(|word| format!("kMDItemFSName == \"*{}*\"cd", escaped(word)))
        .collect();
    Some(parts.join(" && "))
}

fn inside_home<'a>(path: &'a str, home: &str) -> Option<&'a str> {
    let home = home.trim_end_matches('/');
    if home.is_empty() {
        return None;
    }
    path.strip_prefix(home)?
        .strip_prefix('/')
        .filter(|rest| !rest.is_empty())
}

fn is_package(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(stem, extension)| !stem.is_empty() && PACKAGES.contains(&extension))
}

/// ```
/// use raiden_core::files::listed;
/// assert!(listed("notes.md", false));
/// assert!(!listed(".git", false));
/// assert!(!listed("Library", true));
/// assert!(listed("Library", false));
/// ```
pub fn listed(name: &str, at_home: bool) -> bool {
    !name.is_empty() && !name.starts_with('.') && !(at_home && LEFT_OUT_AT_HOME.contains(&name))
}

/// ```
/// use raiden_core::files::opened;
/// assert!(opened("src"));
/// assert!(!opened("node_modules"));
/// assert!(!opened("site-packages"));
/// assert!(!opened("Raiden.app"));
/// assert!(!opened("Private.noindex"));
/// ```
pub fn opened(folder: &str) -> bool {
    !NOISE.contains(&folder) && !is_package(folder) && !folder.ends_with(".noindex")
}

pub fn icloud_drive(home: &str) -> String {
    format!(
        "{}/{}",
        home.trim_end_matches('/'),
        ICLOUD_DRIVE.trim_end_matches('/')
    )
}

/// ```
/// use raiden_core::files::kept;
/// assert!(kept("/Users/me/Code/lantern/AGENTS.md", "/Users/me"));
/// assert!(!kept("/Users/me/Library/Caches/x.md", "/Users/me"));
/// assert!(!kept("/Users/me/Code/app/node_modules/x/README.md", "/Users/me"));
/// assert!(!kept("/System/Library/x.md", "/Users/me"));
/// ```
pub fn kept(path: &str, home: &str) -> bool {
    let Some(rest) = inside_home(path, home) else {
        return false;
    };
    let in_icloud = rest.strip_prefix(ICLOUD_DRIVE);
    let mut parts = in_icloud.unwrap_or(rest).split('/').peekable();
    if in_icloud.is_none()
        && parts
            .peek()
            .is_some_and(|first| LEFT_OUT_AT_HOME.contains(first))
    {
        return false;
    }
    while let Some(part) = parts.next() {
        let folder = parts.peek().is_some();
        if part.is_empty() || part.starts_with('.') || (folder && !opened(part)) {
            return false;
        }
    }
    true
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// ```
/// use raiden_core::files::folder_label;
/// assert_eq!(folder_label("/Users/me/Code/lantern/AGENTS.md", "/Users/me"), "~/Code/lantern");
/// assert_eq!(folder_label("/Users/me/notes.md", "/Users/me"), "~");
/// ```
pub fn folder_label(path: &str, home: &str) -> String {
    let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
    match inside_home(parent, home) {
        Some(rest) if format!("{rest}/") == ICLOUD_DRIVE => "iCloud Drive".to_owned(),
        Some(rest) => match rest.strip_prefix(ICLOUD_DRIVE) {
            Some(inside) => format!("iCloud Drive/{inside}"),
            None => format!("~/{rest}"),
        },
        None if parent == home.trim_end_matches('/') => "~".to_owned(),
        None if parent.is_empty() => "/".to_owned(),
        None => parent.to_owned(),
    }
}

/// ```
/// use raiden_core::files::{icon_key, Shape};
/// assert_eq!(icon_key("/Users/me/notes.MD", Shape::File), ".md");
/// assert_eq!(icon_key("/Users/me/Projects", Shape::Folder), "/Users/me/Projects");
/// assert_eq!(icon_key("/Users/me/Makefile", Shape::File), "/Users/me/Makefile");
/// assert_eq!(icon_key("/Users/me/notes link.md", Shape::Other), ".md");
/// assert_eq!(icon_key("/Users/me/Projects link", Shape::Other), "public.item");
/// ```
pub fn icon_key(path: &str, shape: Shape) -> String {
    let extension = name_of(path)
        .rsplit_once('.')
        .filter(|(stem, extension)| !stem.is_empty() && !extension.is_empty());
    match (extension, shape) {
        (Some((_, extension)), Shape::File | Shape::Other) => {
            format!(".{}", extension.to_lowercase())
        }
        (None, Shape::Other) => ANY_ITEM.to_owned(),
        _ => path.to_owned(),
    }
}

fn starts_word(name: &str, at: usize) -> bool {
    name[..at]
        .chars()
        .next_back()
        .is_none_or(|before| !before.is_alphanumeric())
}

/// ```
/// assert_eq!(raiden_core::files::fold("Canción FINAL"), "cancion final");
/// ```
pub fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    text.to_lowercase()
        .nfd()
        .filter(|letter| !is_combining_mark(*letter))
        .collect()
}

pub fn closeness(name: &str, query: &str) -> u8 {
    closeness_of_folded(&fold(name), &fold(query))
}

pub fn closeness_at_most(name: &[u8], query: &str) -> u8 {
    let query = query.trim().as_bytes();
    if name == query {
        4
    } else if name.starts_with(query) {
        3
    } else {
        2
    }
}

pub fn closeness_of_folded(name: &str, query: &str) -> u8 {
    let at_most = closeness_at_most(name.as_bytes(), query);
    if at_most > 2 {
        return at_most;
    }
    let mut all_words_start = true;
    for word in query.split_whitespace() {
        match starts_a_word(name, word) {
            None => return 0,
            Some(starts) => all_words_start &= starts,
        }
    }
    if all_words_start { 2 } else { 1 }
}

fn starts_a_word(name: &str, word: &str) -> Option<bool> {
    let mut from = 0;
    let mut found = false;
    while let Some(at) = memchr::memmem::find(&name.as_bytes()[from..], word.as_bytes()) {
        if starts_word(name, from + at) {
            return Some(true);
        }
        found = true;
        from += at + 1;
    }
    found.then_some(false)
}

fn depth(path: &str) -> usize {
    path.matches('/').count()
}

#[derive(Debug, Default)]
pub struct Picks {
    home: String,
    by_path: HashMap<String, Picked>,
}

#[derive(Debug)]
struct Picked {
    name: String,
    picks: Vec<usage::Pick>,
}

impl Picks {
    pub fn new(home: &str) -> Self {
        Self {
            home: home.to_owned(),
            by_path: HashMap::new(),
        }
    }

    pub fn add(&mut self, pick: &usage::Pick) {
        if !kept(&pick.path, &self.home) {
            return;
        }
        self.by_path
            .entry(pick.path.clone())
            .or_insert_with(|| Picked {
                name: fold(name_of(&pick.path)),
                picks: Vec::new(),
            })
            .picks
            .push(usage::Pick {
                query: fold(pick.query.trim()),
                ..pick.clone()
            });
    }

    /// ```
    /// use raiden_core::files::Picks;
    /// use raiden_core::usage::Pick;
    /// let mut picks = Picks::new("/Users/me");
    /// for path in ["/Users/me/Plan.md", "/Applications/Plan.app"] {
    ///     picks.add(&Pick { at_seconds: 0, row: 0, query: "plan".into(), path: path.into() });
    /// }
    /// let lifts = picks.lifts("plan", 86_400);
    /// assert_eq!(lifts.keys().collect::<Vec<_>>(), ["/Users/me/Plan.md"]);
    /// assert!(picks.lifts("notes", 86_400).is_empty());
    /// ```
    pub fn lifts(&self, query: &str, now_seconds: u64) -> HashMap<String, f32> {
        let words: Vec<String> = words(query).into_iter().map(fold).collect();
        let typed = fold(query.trim());
        if words.is_empty() {
            return HashMap::new();
        }
        self.by_path
            .iter()
            .filter(|(_, picked)| words.iter().all(|word| picked.name.contains(word.as_str())))
            .map(|(path, picked)| {
                let ages = picked
                    .picks
                    .iter()
                    .map(|pick| (pick.query.as_str(), usage::age_days(pick, now_seconds)));
                (path.clone(), search::learned(ages, &typed))
            })
            .collect()
    }
}

/// ```
/// use std::collections::HashMap;
/// use raiden_core::files::{ranked, Found, Shape};
/// let found = |path: &str| Found { path: path.into(), used_at: None, kind: None };
/// let rows = ranked(
///     vec![found("/Users/me/Code/old-AGENTS.md.bak"), found("/Users/me/Code/lantern/AGENTS.md")],
///     "agents.md",
///     "/Users/me",
///     &HashMap::new(),
///     |_| Shape::File,
/// );
/// assert_eq!(rows[0].path, "/Users/me/Code/lantern/AGENTS.md");
/// assert_eq!(rows[0].folder, "~/Code/lantern");
/// ```
pub fn ranked(
    found: Vec<Found>,
    query: &str,
    home: &str,
    lifts: &HashMap<String, f32>,
    shape: impl Fn(&str) -> Shape,
) -> Vec<FileRow> {
    let query = fold(query);
    let mut scored: Vec<(f32, usize, Found)> = found
        .into_iter()
        .filter(|item| kept(&item.path, home))
        .map(|item| {
            let close = f32::from(closeness_of_folded(&fold(name_of(&item.path)), &query));
            let lift = lifts.get(&item.path).copied().unwrap_or(0.0);
            (close * CLOSENESS_STEP + lift, depth(&item.path), item)
        })
        .collect();
    scored.sort_by(|(a_score, a_depth, a), (b_score, b_depth, b)| {
        b_score
            .total_cmp(a_score)
            .then_with(|| {
                b.used_at
                    .unwrap_or(f64::NEG_INFINITY)
                    .partial_cmp(&a.used_at.unwrap_or(f64::NEG_INFINITY))
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| a_depth.cmp(b_depth))
            .then_with(|| a.path.cmp(&b.path))
    });
    let mut seen = HashSet::new();
    scored
        .into_iter()
        .filter(|(_, _, item)| seen.insert(item.path.clone()))
        .take(SHOWN)
        .map(|(_, _, item)| FileRow {
            name: name_of(&item.path).to_owned(),
            folder: folder_label(&item.path, home),
            icon: item
                .kind
                .unwrap_or_else(|| icon_key(&item.path, shape(&item.path))),
            path: item.path,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/Users/me";

    fn found(path: &str, used_at: Option<f64>) -> Found {
        Found {
            path: path.to_owned(),
            used_at,
            kind: None,
        }
    }

    fn paths(rows: &[FileRow]) -> Vec<&str> {
        rows.iter().map(|row| row.path.as_str()).collect()
    }

    #[test]
    fn each_word_must_be_in_the_name() {
        assert_eq!(
            spotlight_query("  release   notes ").as_deref(),
            Some(r#"kMDItemFSName == "*release*"cd && kMDItemFSName == "*notes*"cd"#)
        );
    }

    #[test]
    fn quotes_wildcards_and_backslashes_are_taken_literally() {
        assert_eq!(
            spotlight_query(r#"a"b*c?\d'e"#).as_deref(),
            Some(r#"kMDItemFSName == "*a\"b\*c\?\\d'e*"cd"#)
        );
        assert_eq!(
            spotlight_query("ab\u{7}c").as_deref(),
            Some(r#"kMDItemFSName == "*ab c*"cd"#)
        );
    }

    #[test]
    fn one_or_two_letters_search_no_files() {
        for short in ["", "a", "ab", " a ", "a b", "a b c", "ab cd", "\t\n"] {
            assert_eq!(spotlight_query(short), None, "{short:?}");
        }
        assert!(spotlight_query("a bcd").is_some());
        assert!(spotlight_query("éé€").is_some());
    }

    #[test]
    fn noise_is_left_out() {
        for noise in [
            "/Users/me/Library/Mobile Documents/notes.md",
            "/Users/me/Applications/Notes.app",
            "/Users/me/.config/notes.md",
            "/Users/me/Code/lantern/.git/notes.md",
            "/Users/me/Code/lantern/.cache/x/AGENTS.md",
            "/Users/me/Code/web/node_modules/notes/index.js",
            "/Users/me/Code/py/__pycache__/notes.pyc",
            "/Users/me/Code/x/Caches/notes",
            "/Users/me/Code/rust/target/debug/notes.d",
            "/Users/me/Code/ios/Pods/notes.h",
            "/Users/me/Code/App.xcodeproj/project.pbxproj",
            "/Users/me/Library/Mobile Documents/com~apple~Pages/notes.pages",
            "/Users/me/Library/Mobile Documents/com~apple~CloudDocs/.hidden/notes.md",
            "/Users/me/Downloads/Raiden.app/Contents/Info.plist",
            "/Users/me/Pictures/Photos Library.photoslibrary/database/notes",
            "/Users/me/Code/Kit.framework/Headers/notes.h",
            "/Users/me/Code/notes/../secret",
            "/Users/me//notes.md",
            "/Users/me",
            "/Users/me/",
            "/Users/meg/notes.md",
            "/Applications/Notes.app",
            "/private/var/notes.md",
            "relative/notes.md",
        ] {
            assert!(!kept(noise, HOME), "{noise} should be left out");
        }
    }

    #[test]
    fn ordinary_files_and_folders_are_kept() {
        for wanted in [
            "/Users/me/notes.md",
            "/Users/me/Documents/Release notes.pdf",
            "/Users/me/Code/lantern",
            "/Users/me/Downloads/Raiden.app",
            "/Users/me/Code/lantern/src/main.rs",
            "/Users/me/Library notes.txt",
            "/Users/me/Library/Mobile Documents/com~apple~CloudDocs/notes.md",
            "/Users/me/Library/Mobile Documents/com~apple~CloudDocs/Work/notes.md",
        ] {
            assert!(kept(wanted, HOME), "{wanted} should be kept");
            assert!(kept(wanted, "/Users/me/"), "{wanted} with a trailing slash");
        }
    }

    #[test]
    fn exact_names_come_first_then_starts_then_word_starts() {
        let rows = ranked(
            vec![
                found("/Users/me/a/myagents.md", Some(50.0)),
                found("/Users/me/b/old agents.md", Some(40.0)),
                found("/Users/me/c/agents.md.bak", Some(30.0)),
                found("/Users/me/d/AGENTS.md", Some(1.0)),
            ],
            "agents.md",
            HOME,
            &HashMap::new(),
            |_| Shape::File,
        );
        assert_eq!(
            paths(&rows),
            [
                "/Users/me/d/AGENTS.md",
                "/Users/me/c/agents.md.bak",
                "/Users/me/b/old agents.md",
                "/Users/me/a/myagents.md",
            ]
        );
    }

    #[test]
    fn ties_go_to_the_recently_used_then_the_shallow() {
        let rows = ranked(
            vec![
                found("/Users/me/x/y/z/notes.md", None),
                found("/Users/me/x/notes.md", None),
                found("/Users/me/old/notes.md", Some(10.0)),
                found("/Users/me/new/notes.md", Some(20.0)),
            ],
            "notes.md",
            HOME,
            &HashMap::new(),
            |_| Shape::File,
        );
        assert_eq!(
            paths(&rows),
            [
                "/Users/me/new/notes.md",
                "/Users/me/old/notes.md",
                "/Users/me/x/notes.md",
                "/Users/me/x/y/z/notes.md",
            ]
        );
    }

    #[test]
    fn ranking_drops_noise_repeats_and_keeps_a_handful() {
        let mut all: Vec<Found> = (0..20)
            .map(|at| found(&format!("/Users/me/notes {at}.md"), None))
            .collect();
        all.push(found("/Users/me/notes 0.md", None));
        all.push(found("/Users/me/Library/notes.md", None));
        let rows = ranked(all, "notes", HOME, &HashMap::new(), |_| Shape::File);
        assert_eq!(rows.len(), SHOWN);
        assert!(rows.iter().all(|row| !row.path.contains("Library")));
        let mut unique = paths(&rows);
        unique.dedup();
        assert_eq!(unique.len(), SHOWN);
    }

    #[test]
    fn a_path_found_twice_with_different_dates_shows_once() {
        let all = vec![
            found("/Users/me/a/plan.md", Some(10.0)),
            found("/Users/me/b/plan.md", Some(5.0)),
            found("/Users/me/a/plan.md", None),
        ];
        let rows = ranked(all, "plan", HOME, &HashMap::new(), |_| Shape::File);
        assert_eq!(paths(&rows), ["/Users/me/a/plan.md", "/Users/me/b/plan.md"]);
    }

    const DAY: u64 = 86_400;

    fn picked(at_seconds: u64, query: &str, path: &str) -> usage::Pick {
        usage::Pick {
            at_seconds,
            row: 0,
            query: query.to_owned(),
            path: path.to_owned(),
        }
    }

    fn ranked_with(picks: &[usage::Pick], query: &str, found: &[&str]) -> Vec<String> {
        let mut store = Picks::new(HOME);
        for pick in picks {
            store.add(pick);
        }
        let found = found.iter().map(|path| self::found(path, None)).collect();
        ranked(found, query, HOME, &store.lifts(query, 100 * DAY), |_| {
            Shape::File
        })
        .into_iter()
        .map(|row| row.path)
        .collect()
    }

    #[test]
    fn a_file_picked_for_the_same_text_comes_first_even_against_an_exact_name() {
        let found = ["/Users/me/plan", "/Users/me/x/myplan.md"];
        assert_eq!(ranked_with(&[], "plan", &found)[0], "/Users/me/plan");
        let picks = [picked(99 * DAY, "plan", "/Users/me/x/myplan.md")];
        assert_eq!(
            ranked_with(&picks, "plan", &found)[0],
            "/Users/me/x/myplan.md"
        );
        let typed_on = [picked(99 * DAY, "Pla", "/Users/me/x/myplan.md")];
        assert_eq!(
            ranked_with(&typed_on, "plan", &found)[0],
            "/Users/me/x/myplan.md"
        );
    }

    #[test]
    fn a_pick_for_other_text_lifts_less() {
        let found = ["/Users/me/plan", "/Users/me/x/old plan.md"];
        let other = [picked(99 * DAY, "old", "/Users/me/x/old plan.md")];
        assert_eq!(ranked_with(&other, "plan", &found)[0], "/Users/me/plan");
        let same = [picked(99 * DAY, "plan", "/Users/me/x/old plan.md")];
        assert_eq!(
            ranked_with(&same, "plan", &found)[0],
            "/Users/me/x/old plan.md"
        );
    }

    #[test]
    fn a_pick_counts_as_the_same_text_whether_typed_with_accents_or_without() {
        let path = "/Users/me/Résumé 2026.pdf";
        let lift = |picked_for: &str, typed: &str| {
            let mut store = Picks::new(HOME);
            store.add(&picked(99 * DAY, picked_for, path));
            store.lifts(typed, 100 * DAY)[path]
        };
        let same = lift("resume", "resume");
        assert!(same > lift("other", "resume"));
        assert_eq!(lift("résumé", "resume"), same);
        assert_eq!(lift("resume", "Résumé"), same);
    }

    #[test]
    fn file_picks_fade_with_time() {
        let found = ["/Users/me/plan", "/Users/me/x/myplan.md"];
        let old = [picked(0, "plan", "/Users/me/x/myplan.md")];
        assert_eq!(ranked_with(&old, "plan", &found)[0], "/Users/me/plan");
    }

    #[test]
    fn only_picked_files_whose_name_holds_every_word_are_lifted() {
        let mut picks = Picks::new(HOME);
        for path in [
            "/Users/me/Résumé final.pdf",
            "/Users/me/x/notes.md",
            "/Users/me/Library/plan.md",
            "/Applications/Résumé.app",
            "raiden:settings",
        ] {
            picks.add(&picked(DAY, "res", path));
        }
        let mut lifted: Vec<String> = picks.lifts("RESUME fin", DAY).into_keys().collect();
        lifted.sort();
        assert_eq!(lifted, ["/Users/me/Résumé final.pdf"]);
        assert!(picks.lifts("x", DAY).is_empty());
        assert!(picks.lifts("  ", DAY).is_empty());
    }

    #[test]
    fn a_find_whose_kind_spotlight_gave_is_drawn_from_that_kind_without_asking_the_disk() {
        let rows = ranked(
            vec![
                Found {
                    kind: Some("public.folder".into()),
                    ..found("/Users/me/Desktop/Agents", None)
                },
                Found {
                    kind: Some("com.adobe.pdf".into()),
                    ..found("/Users/me/Desktop/agents.pdf", None)
                },
            ],
            "agents",
            HOME,
            &HashMap::new(),
            |path| panic!("{path} was looked up on disk"),
        );
        let icons: Vec<&str> = rows.iter().map(|row| row.icon.as_str()).collect();
        assert_eq!(icons, ["public.folder", "com.adobe.pdf"]);
    }

    #[test]
    fn rows_carry_name_folder_and_icon() {
        let rows = ranked(
            vec![
                found("/Users/me/Code/lantern/AGENTS.md", None),
                found("/Users/me/Code/agents", None),
            ],
            "agents",
            HOME,
            &HashMap::new(),
            |path| {
                if path.ends_with(".md") {
                    Shape::File
                } else {
                    Shape::Folder
                }
            },
        );
        assert_eq!(
            rows,
            [
                FileRow {
                    name: "agents".into(),
                    path: "/Users/me/Code/agents".into(),
                    folder: "~/Code".into(),
                    icon: "/Users/me/Code/agents".into(),
                },
                FileRow {
                    name: "AGENTS.md".into(),
                    path: "/Users/me/Code/lantern/AGENTS.md".into(),
                    folder: "~/Code/lantern".into(),
                    icon: ".md".into(),
                },
            ]
        );
    }

    #[test]
    fn accented_names_score_like_their_plain_spelling() {
        assert_eq!(closeness("Résumé.pdf", "resume"), 3);
        assert_eq!(closeness("résumé", "RESUME"), 4);
        assert_eq!(closeness("İstanbul.pdf", "istanbul"), 3);
    }

    #[test]
    fn a_name_missing_a_word_comes_after_names_holding_every_word() {
        assert_eq!(closeness("README.md", "raiden readme"), 0);
        let rows = ranked(
            vec![
                found("/Users/me/Code/raiden/README.md", Some(50.0)),
                found("/Users/me/Notes/a/b/oldraidenreadme.txt", None),
            ],
            "raiden readme",
            HOME,
            &HashMap::new(),
            |_| Shape::File,
        );
        assert_eq!(
            paths(&rows),
            [
                "/Users/me/Notes/a/b/oldraidenreadme.txt",
                "/Users/me/Code/raiden/README.md",
            ]
        );
    }

    #[test]
    fn an_empty_home_keeps_nothing() {
        assert!(!kept("/etc/hosts", ""));
        assert!(!kept("/etc/hosts", "/"));
    }

    #[test]
    fn icloud_drive_is_named_as_finder_names_it() {
        let drive = "/Users/me/Library/Mobile Documents/com~apple~CloudDocs";
        assert_eq!(
            folder_label(&format!("{drive}/notes.md"), HOME),
            "iCloud Drive"
        );
        assert_eq!(
            folder_label(&format!("{drive}/Work/Q4/notes.md"), HOME),
            "iCloud Drive/Work/Q4"
        );
    }

    #[test]
    fn folders_outside_home_keep_their_full_path() {
        assert_eq!(folder_label("/Volumes/USB/notes.md", HOME), "/Volumes/USB");
        assert_eq!(folder_label("/notes.md", HOME), "/");
    }

    #[test]
    fn hidden_files_and_dotted_names_get_no_extension_key() {
        assert_eq!(
            icon_key("/Users/me/.zshrc", Shape::File),
            "/Users/me/.zshrc"
        );
        assert_eq!(
            icon_key("/Users/me/notes.", Shape::File),
            "/Users/me/notes."
        );
        assert_eq!(
            icon_key("/Users/me/Kit.app", Shape::Folder),
            "/Users/me/Kit.app"
        );
        assert_eq!(icon_key("/Users/me/.zshrc", Shape::Other), ANY_ITEM);
    }
}
