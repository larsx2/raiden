use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use crate::control::Reply;
use crate::speed;

pub const HELP: &str = "Measure Raiden on this Mac.

Usage: raiden probe speed
       raiden probe files [--quick]

speed checks the last 100 opens, keystrokes and scrolling frames, the first opens after the last
10 wakes from sleep, and idle memory, against their limits.

files starts the file index for this home in its own process, as Raiden does, from a copy of the
saved index that it never writes back, then checks how fast file search answers, how soon a change
shows, that the index matches the disk, and its idle work and memory, against their limits.
--quick skips the 30 s idle check.

Search times are Raiden's search alone, without drawing rows, over 100 different queries: a dozen
fixed ones and pieces of names found in the index. Memory is this probe's own process, not the
running app; raiden probe speed measures the app's idle memory.
";

pub struct Outcome {
    pub output: String,
    pub code: i32,
}

pub const MEMORY_LIMIT_MB: f64 = 150.0;

pub const IDLE: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    pub bytes: u64,
    pub processes: usize,
}

pub struct Host<'a> {
    pub hidden_for: &'a dyn Fn() -> Reply,
    pub memory: &'a dyn Fn() -> Option<Memory>,
    pub files: &'a dyn Fn(bool) -> Measured,
}

pub const SEARCHES: usize = 100;
pub const FIXED_QUERIES: [&str; 12] = [
    "doc",
    "app",
    "read",
    "test",
    "png",
    "notes",
    "screenshot",
    "read me",
    "project plan",
    "résumé",
    "canción",
    "qzxjvwk",
];
pub const SEARCH_LIMIT_MS: f64 = 8.0;
pub const FRESH_LIMIT: Duration = Duration::from_secs(2);
pub const IDLE_CPU_LIMIT_PERCENT: f64 = 1.0;
pub const PEAK_LIMIT_MB: f64 = 300.0;
pub const SECOND_LOOK: Duration = Duration::from_secs(3);
const EXAMPLES: usize = 10;
const INDENT: &str = "           ";

#[derive(Debug, Clone, PartialEq)]
pub struct Ready {
    pub built: bool,
    pub took: Duration,
    pub caught_up: Duration,
    pub peak: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Drift {
    pub missing: Vec<String>,
    pub extra: Vec<String>,
    pub entries: usize,
    pub cleared: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Idle {
    pub cpu: Duration,
    pub over: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Dates {
    pub took: Duration,
    pub cpu: Duration,
    pub bytes: usize,
    pub count: usize,
    pub sampled: usize,
    pub differing: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Measured {
    pub ready: Result<Ready, String>,
    pub searches: Vec<(String, f64)>,
    pub complete: Vec<(String, f64)>,
    pub reordered: usize,
    pub dates: Option<Dates>,
    pub spotlight: Vec<String>,
    pub changes: Vec<(String, Result<Duration, String>)>,
    pub drift: Option<Drift>,
    pub idle: Option<Idle>,
    pub index_bytes: usize,
    pub footprint: Option<u64>,
}

impl Measured {
    pub fn not_ready(why: String) -> Self {
        Self {
            ready: Err(why),
            searches: Vec::new(),
            complete: Vec::new(),
            reordered: 0,
            dates: None,
            spotlight: Vec::new(),
            changes: Vec::new(),
            drift: None,
            idle: None,
            index_bytes: 0,
            footprint: None,
        }
    }
}

pub fn run(args: &[String], logs: &Path, host: &Host<'_>) -> Outcome {
    match args.first().map(String::as_str) {
        Some("speed") => speed(logs, idle_memory(host)),
        Some("files") => match quick(&args[1..]) {
            Ok(quick) => files(&(host.files)(quick)),
            Err(other) => Outcome {
                output: format!("raiden probe files has no option {other:?}.\n\n{HELP}"),
                code: 2,
            },
        },
        Some("--help" | "-h" | "help") => Outcome {
            output: HELP.to_owned(),
            code: 0,
        },
        Some(other) => Outcome {
            output: format!("raiden probe has no command {other:?}.\n\n{HELP}"),
            code: 2,
        },
        None => Outcome {
            output: HELP.to_owned(),
            code: 2,
        },
    }
}

/// ```
/// use raiden_core::probe::{memory_line, Memory};
/// let (line, passed) = memory_line(Some(Memory { bytes: 100 * 1024 * 1024, processes: 4 }));
/// assert!(passed);
/// assert!(line.contains("100.0 MB"));
/// assert!(!memory_line(None).1);
/// ```
pub fn memory_line(memory: Option<Memory>) -> (String, bool) {
    let Some(memory) = memory else {
        return (
            "memory     Raiden's processes could not be read, so idle memory was not measured: \
             fail\n"
                .to_owned(),
            false,
        );
    };
    if memory.processes < 2 {
        return (
            "memory     found Raiden but not its web view helpers; measure the installed copy \
             opened from Finder (a copy started from a terminal can't be measured): fail\n"
                .to_owned(),
            false,
        );
    }
    let megabytes = memory.bytes as f64 / (1024.0 * 1024.0);
    let passed = megabytes <= MEMORY_LIMIT_MB;
    let result = if passed { "pass" } else { "too much" };
    (
        format!(
            "memory     {megabytes:.1} MB across {} processes (limit {MEMORY_LIMIT_MB} MB): {result}\n",
            memory.processes
        ),
        passed,
    )
}

fn idle_memory(host: &Host<'_>) -> Result<Option<Memory>, String> {
    let reply = (host.hidden_for)();
    if !reply.ok {
        return Err(format!(
            "memory     not measured: {}: fail\n",
            reply.text.trim_end_matches('.')
        ));
    }
    let seconds: u64 = reply.text.trim().parse().unwrap_or(0);
    if seconds < IDLE.as_secs() {
        return Err(format!(
            "memory     not measured: the panel has been hidden for {seconds} s, and idle memory \
             needs {} s: fail\n",
            IDLE.as_secs()
        ));
    }
    Ok((host.memory)())
}

fn speed(logs: &Path, memory: Result<Option<Memory>, String>) -> Outcome {
    let path = logs.join(speed::LOG);
    let log = std::fs::read_to_string(&path).unwrap_or_default();
    let verdicts = speed::judge(&log);
    let (memory, memory_passed) = match memory {
        Ok(memory) => memory_line(memory),
        Err(line) => (line, false),
    };
    let passed = memory_passed && verdicts.iter().all(speed::Verdict::passed);
    Outcome {
        output: format!("{}\n{}{memory}", path.display(), speed::report(&verdicts)),
        code: i32::from(!passed),
    }
}

fn quick(options: &[String]) -> Result<bool, String> {
    match options {
        [] => Ok(false),
        [only] if only == "--quick" => Ok(true),
        _ => Err(options.join(" ")),
    }
}

fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn verdict(passed: bool, failed: &str) -> &str {
    if passed { "pass" } else { failed }
}

pub fn build_line(ready: &Ready) -> (String, bool) {
    let how = if ready.built {
        "built the index"
    } else {
        "read the saved index"
    };
    let (peak, passed) = match ready.peak {
        Some(peak) => {
            let peak = megabytes(peak);
            (
                format!("peak {peak:.1} MB (limit {PEAK_LIMIT_MB} MB)"),
                peak <= PEAK_LIMIT_MB,
            )
        }
        None => ("peak memory could not be read".to_owned(), true),
    };
    (
        format!(
            "build      {how} in {:.1} s and caught up in {:.1} s, {peak}: {}\n",
            ready.took.as_secs_f64(),
            ready.caught_up.as_secs_f64(),
            verdict(passed, "too much")
        ),
        passed,
    )
}

fn slowest(searches: &[(String, f64)]) -> String {
    searches
        .iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(query, ms)| format!("{ms:.1} ms for {query:?}"))
        .unwrap_or_default()
}

fn piece(name: &str) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let stem = name
        .rsplit_once('.')
        .map_or(name, |(stem, _)| if stem.is_empty() { name } else { stem })
        .to_lowercase();
    let words: Vec<&str> = stem
        .split(|letter: char| !letter.is_alphanumeric())
        .filter(|word| word.chars().count() >= 3 && word.chars().any(char::is_alphabetic))
        .collect();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut hasher);
    let mixed = usize::try_from(hasher.finish() % 1_000_003).unwrap_or(0);
    let word = words.get(mixed % words.len().max(1))?;
    Some(word.chars().take(3 + mixed / 7 % 5).collect())
}

/// ```
/// use raiden_core::probe::{queries, FIXED_QUERIES, SEARCHES};
/// let names = ["Quarterly Report.pdf", "IMG_2041.HEIC", "main.rs", ".zshrc", "a.b"];
/// let asked = queries(&names);
/// assert_eq!(asked.len(), SEARCHES);
/// assert_eq!(asked[..FIXED_QUERIES.len()], FIXED_QUERIES);
/// let pieces = &asked[FIXED_QUERIES.len()..FIXED_QUERIES.len() + 4];
/// assert!(pieces.iter().all(|piece| piece.len() >= 3
///     && names.iter().any(|name| name.to_lowercase().contains(piece.as_str()))));
/// ```
pub fn queries(names: &[&str]) -> Vec<String> {
    let mut asked: Vec<String> = FIXED_QUERIES
        .iter()
        .map(|&query| query.to_owned())
        .collect();
    for name in names {
        if asked.len() == SEARCHES {
            break;
        }
        if let Some(piece) = piece(name)
            && !asked.contains(&piece)
        {
            asked.push(piece);
        }
    }
    let fixed = asked.len();
    for at in fixed..SEARCHES {
        asked.push(asked[at % fixed].clone());
    }
    asked
}

pub fn search_line(searches: &[(String, f64)]) -> (String, bool) {
    let timings: Vec<f64> = searches.iter().map(|(_, ms)| *ms).collect();
    let (Some(p50), Some(p95)) = (
        speed::percentile(&timings, 50),
        speed::percentile_95(&timings),
    ) else {
        return (
            "search     no searches were timed: fail\n".to_owned(),
            false,
        );
    };
    let slowest = slowest(searches);
    let enough = searches.len() >= SEARCHES;
    let passed = enough && p95 < SEARCH_LIMIT_MS;
    let failed = if enough {
        "too slow"
    } else {
        "not enough searches"
    };
    let line = format!(
        "search     search alone, without drawing rows: 95% within {p95:.1} ms, half within \
         {p50:.1} ms, slowest {slowest}, over {} searches (limit {SEARCH_LIMIT_MS} ms): {}\n",
        searches.len(),
        verdict(passed, failed)
    );
    (line, passed)
}

pub fn dates_line(dates: Option<&Dates>) -> (String, bool) {
    let Some(dates) = dates else {
        return (
            "dates      Spotlight gave no last-used dates, so searches read them as they go (no \
             limit)\n"
                .to_owned(),
            true,
        );
    };
    let mut line = format!(
        "dates      Spotlight gave {} last-used dates in {:.2} s using {:.2} s of CPU, keeping {:.1} \
         KB; {} of {} sampled match the file's own date within 1 s (no limit)\n",
        dates.count,
        dates.took.as_secs_f64(),
        dates.cpu.as_secs_f64(),
        dates.bytes as f64 / 1024.0,
        dates.sampled - dates.differing.len(),
        dates.sampled
    );
    for differing in dates.differing.iter().take(EXAMPLES) {
        let _ = writeln!(line, "{INDENT}{differing}");
    }
    (line, true)
}

pub fn complete_line(
    complete: &[(String, f64)],
    reordered: usize,
    spotlight: &[String],
) -> (String, bool) {
    let timings: Vec<f64> = complete.iter().map(|(_, ms)| *ms).collect();
    let mut line = match (
        speed::percentile(&timings, 50),
        speed::percentile_95(&timings),
    ) {
        (Some(p50), Some(p95)) => format!(
            "complete   whole answers, Spotlight's part included, came 95% within {p95:.1} ms, \
             half within {p50:.1} ms, slowest {}, over {} searches that had more, of which \
             {reordered} reordered the first answer's rows (no limit)\n",
            slowest(complete),
            complete.len()
        ),
        _ => "complete   every first answer was already whole\n".to_owned(),
    };
    if !spotlight.is_empty() {
        let _ = writeln!(
            line,
            "{INDENT}Spotlight searched what this process can't read: {}",
            spotlight.join(", ")
        );
    }
    (line, true)
}

pub fn freshness_line(changes: &[(String, Result<Duration, String>)]) -> (String, bool) {
    if changes.is_empty() {
        return ("freshness  no changes were made: fail\n".to_owned(), false);
    }
    let passed = changes
        .iter()
        .all(|(_, took)| took.as_ref().is_ok_and(|took| *took < FRESH_LIMIT));
    let each: Vec<String> = changes
        .iter()
        .map(|(change, took)| match took {
            Ok(took) => format!("{change} {:.2} s", took.as_secs_f64()),
            Err(why) => format!("{change} {why}"),
        })
        .collect();
    (
        format!(
            "freshness  {} (limit {} s each): {}\n",
            each.join(", "),
            FRESH_LIMIT.as_secs(),
            verdict(passed, "too slow")
        ),
        passed,
    )
}

pub fn drift_line(drift: Option<&Drift>, second_look: Duration) -> (String, bool) {
    let Some(drift) = drift else {
        return (
            "drift      the index was gone before it could be compared: fail\n".to_owned(),
            false,
        );
    };
    let passed = drift.missing.is_empty() && drift.extra.is_empty();
    let mut line = format!(
        "drift      {} missing and {} extra among {} entries, after checking each difference on \
         disk again {} s later, which cleared {} (limit 0): {}\n",
        drift.missing.len(),
        drift.extra.len(),
        drift.entries,
        second_look.as_secs(),
        drift.cleared,
        verdict(passed, "fail")
    );
    for (label, paths) in [("missing", &drift.missing), ("extra  ", &drift.extra)] {
        for path in paths.iter().take(EXAMPLES) {
            let _ = writeln!(line, "{INDENT}{label} {path}");
        }
    }
    (line, passed)
}

pub fn idle_line(idle: Option<Idle>) -> (String, bool) {
    let Some(idle) = idle else {
        return ("idle       skipped with --quick\n".to_owned(), true);
    };
    let over = idle.over.as_secs_f64();
    let percent = if over > 0.0 {
        idle.cpu.as_secs_f64() / over * 100.0
    } else {
        f64::INFINITY
    };
    let passed = percent < IDLE_CPU_LIMIT_PERCENT;
    (
        format!(
            "idle       {percent:.2}% of one core over {over:.1} s (limit \
             {IDLE_CPU_LIMIT_PERCENT}%): {}\n",
            verdict(passed, "too busy")
        ),
        passed,
    )
}

pub fn files_memory_line(index_bytes: usize, footprint: Option<u64>) -> (String, bool) {
    let index = megabytes(index_bytes as u64);
    let Some(footprint) = footprint else {
        return (
            format!(
                "memory     index {index:.1} MB, but this probe process's memory could not be read: \
                 fail\n"
            ),
            false,
        );
    };
    let footprint = megabytes(footprint);
    let passed = footprint <= MEMORY_LIMIT_MB;
    (
        format!(
            "memory     index {index:.1} MB, this probe process {footprint:.1} MB, not the running \
             app (limit {MEMORY_LIMIT_MB} MB): {}\n",
            verdict(passed, "too much")
        ),
        passed,
    )
}

pub fn files(measured: &Measured) -> Outcome {
    let ready = match &measured.ready {
        Ok(ready) => ready,
        Err(why) => {
            return Outcome {
                output: format!("build      {why}: fail\n"),
                code: 1,
            };
        }
    };
    let lines = [
        build_line(ready),
        search_line(&measured.searches),
        dates_line(measured.dates.as_ref()),
        complete_line(&measured.complete, measured.reordered, &measured.spotlight),
        freshness_line(&measured.changes),
        drift_line(measured.drift.as_ref(), SECOND_LOOK),
        idle_line(measured.idle),
        files_memory_line(measured.index_bytes, measured.footprint),
    ];
    let passed = lines.iter().all(|(_, passed)| *passed);
    Outcome {
        output: lines.into_iter().map(|(line, _)| line).collect(),
        code: i32::from(!passed),
    }
}

impl Drift {
    pub fn is_clear(&self) -> bool {
        self.missing.is_empty() && self.extra.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::speed::{Measure, SAMPLES, line};

    fn folder_with(name: &str, log: &str) -> std::path::PathBuf {
        let folder =
            std::env::temp_dir().join(format!("raiden-probe-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("temporary folder");
        std::fs::write(folder.join(speed::LOG), log).expect("temporary log");
        folder
    }

    fn idle_app() -> Reply {
        Reply::ok("120")
    }

    fn small() -> Option<Memory> {
        Some(Memory {
            bytes: 90 * 1024 * 1024,
            processes: 4,
        })
    }

    fn host<'a>(hidden_for: &'a dyn Fn() -> Reply) -> Host<'a> {
        Host {
            hidden_for,
            memory: &small,
            files: &healthy,
        }
    }

    fn healthy(quick: bool) -> Measured {
        Measured {
            ready: Ok(Ready {
                built: true,
                took: Duration::from_secs(12),
                caught_up: Duration::from_secs(13),
                peak: Some(200 * 1024 * 1024),
            }),
            searches: (0..SEARCHES)
                .map(|at| (format!("query {at}"), 1.0 + at as f64 / 100.0))
                .collect(),
            complete: Vec::new(),
            reordered: 0,
            dates: None,
            spotlight: Vec::new(),
            changes: ["new file", "rename", "delete", "new folder"]
                .into_iter()
                .map(|change| (change.to_owned(), Ok(Duration::from_millis(700))))
                .collect(),
            drift: Some(Drift {
                entries: 1000,
                ..Drift::default()
            }),
            idle: (!quick).then_some(Idle {
                cpu: Duration::from_millis(30),
                over: Duration::from_secs(30),
            }),
            index_bytes: 40 * 1024 * 1024,
            footprint: Some(90 * 1024 * 1024),
        }
    }

    fn log_with(slow_opens: usize) -> String {
        (0..SAMPLES)
            .map(|index| {
                let open = if index < slow_opens { 60.0 } else { 10.0 };
                line(Measure::Open, open)
                    + &line(Measure::Keystroke, 2.0)
                    + &line(Measure::Frame, 8.3)
            })
            .chain(std::iter::repeat_n(line(Measure::Wake, 20.0), speed::WAKES))
            .collect()
    }

    #[test]
    fn speed_exits_0_with_one_slow_open_and_1_with_ten() {
        let one = folder_with("one", &log_with(1));
        let ten = folder_with("ten", &log_with(10));
        let codes = (
            run(&["speed".into()], &one, &host(&idle_app)).code,
            run(&["speed".into()], &ten, &host(&idle_app)).code,
        );
        let _ = std::fs::remove_dir_all(one);
        let _ = std::fs::remove_dir_all(ten);
        assert_eq!(codes, (0, 1));
    }

    #[test]
    fn too_much_idle_memory_fails_speed() {
        let folder = folder_with("memory", &log_with(0));
        let big = || {
            Some(Memory {
                bytes: 200 * 1024 * 1024,
                processes: 4,
            })
        };
        let outcome = run(
            &["speed".into()],
            &folder,
            &Host {
                hidden_for: &idle_app,
                memory: &big,
                files: &healthy,
            },
        );
        let _ = std::fs::remove_dir_all(folder);
        assert_eq!(outcome.code, 1);
        assert!(outcome.output.contains("too much"));
    }

    #[test]
    fn memory_waits_for_the_panel_to_be_hidden_long_enough() {
        let folder = folder_with("recent", &log_with(0));
        let recent = || Reply::ok("5");
        let outcome = run(&["speed".into()], &folder, &host(&recent));
        let _ = std::fs::remove_dir_all(folder);
        assert_eq!(outcome.code, 1);
        assert!(outcome.output.contains("hidden for 5 s"));
    }

    #[test]
    fn memory_without_helpers_fails() {
        let alone = Memory {
            bytes: 10 * 1024 * 1024,
            processes: 1,
        };
        assert!(!memory_line(Some(alone)).1);
    }

    #[test]
    fn help_lists_speed_and_files() {
        let outcome = run(&["--help".into()], Path::new("/nowhere"), &host(&idle_app));
        assert_eq!(outcome.code, 0);
        assert!(outcome.output.contains("speed"));
        assert!(outcome.output.contains("files [--quick]"));
    }

    #[test]
    fn a_healthy_index_passes_every_files_check() {
        let outcome = run(&["files".into()], Path::new("/nowhere"), &host(&idle_app));
        assert_eq!(outcome.code, 0, "{}", outcome.output);
        for check in ["build", "search", "freshness", "drift", "idle", "memory"] {
            assert!(
                outcome
                    .output
                    .lines()
                    .any(|line| line.starts_with(check) && line.ends_with(": pass")),
                "{check} is missing from {}",
                outcome.output
            );
        }
    }

    #[test]
    fn quick_skips_the_idle_window() {
        let outcome = run(
            &["files".into(), "--quick".into()],
            Path::new("/nowhere"),
            &host(&idle_app),
        );
        assert_eq!(outcome.code, 0);
        assert!(outcome.output.contains("idle       skipped with --quick"));
    }

    #[test]
    fn files_refuses_other_options() {
        let outcome = run(
            &["files".into(), "--slow".into()],
            Path::new("/nowhere"),
            &host(&idle_app),
        );
        assert_eq!(outcome.code, 2);
        assert!(outcome.output.contains("--slow"));
    }

    #[test]
    fn a_slow_search_at_the_95th_percentile_fails() {
        let mut searches = healthy(true).searches;
        for (_, ms) in searches.iter_mut().take(6) {
            *ms = 9.0;
        }
        searches[0] = ("png".to_owned(), 40.0);
        let (line, passed) = search_line(&searches);
        assert!(!passed);
        assert!(line.contains("slowest 40.0 ms for \"png\""), "{line}");
        searches[5].1 = 1.0;
        assert!(search_line(&searches).1);
    }

    #[test]
    fn the_probe_searches_a_hundred_different_queries_where_the_index_has_names_enough() {
        let first = [
            "amber", "brisk", "cedar", "dusky", "ember", "fable", "glint", "harbor", "ivory",
            "jolly",
        ];
        let second = [
            "ledger", "meadow", "nectar", "orbit", "parcel", "quartz", "riddle", "saddle",
            "timber", "velvet",
        ];
        let third = [
            "walnut", "yonder", "zephyr", "bramble", "cobalt", "drizzle", "fennel", "gossamer",
            "hollow", "juniper",
        ];
        let names: Vec<String> = (0..1000)
            .map(|at| {
                format!(
                    "{} {} {}.txt",
                    first[at % 10],
                    second[at / 10 % 10],
                    third[at / 100 % 10]
                )
            })
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let asked = queries(&names);
        assert_eq!(asked.len(), SEARCHES);
        let mut different = asked.clone();
        different.sort();
        different.dedup();
        assert_eq!(different.len(), SEARCHES, "{asked:?}");
        assert!(asked.iter().all(|query| query.chars().count() >= 3));
        assert_eq!(queries(&[]).len(), SEARCHES);
    }

    #[test]
    fn the_report_says_what_was_timed_and_whose_memory_was_measured() {
        let output = files(&healthy(true)).output;
        assert!(output.contains("search     search alone, without drawing rows: "));
        assert!(output.contains("this probe process 90.0 MB, not the running app"));
        assert!(HELP.contains("without drawing rows"));
        assert!(HELP.contains("not the\nrunning app"));
    }

    #[test]
    fn fewer_than_a_hundred_searches_never_pass() {
        let searches = healthy(true).searches[1..].to_vec();
        let (line, passed) = search_line(&searches);
        assert!(!passed);
        assert!(line.contains("not enough searches"));
    }

    #[test]
    fn folders_spotlight_searched_are_named() {
        let (line, _) = complete_line(&[], 0, &["/Users/me/Desktop".to_owned()]);
        assert!(
            line.contains("Spotlight searched what this process can't read: /Users/me/Desktop")
        );
    }

    #[test]
    fn whole_answers_are_timed_on_their_own_line_without_a_limit() {
        let mut measured = healthy(true);
        measured.complete = (0..SEARCHES)
            .map(|at| (format!("query {at}"), 300.0 + at as f64))
            .collect();
        measured.reordered = 3;
        measured.dates = Some(Dates {
            took: Duration::from_millis(230),
            cpu: Duration::from_millis(40),
            bytes: 64 * 1024,
            count: 897,
            sampled: 200,
            differing: vec!["differs by 3600 s: /Users/me/a.pdf".to_owned()],
        });
        let outcome = files(&measured);
        assert_eq!(outcome.code, 0, "{}", outcome.output);
        assert!(
            outcome.output.contains(
            "complete   whole answers, Spotlight's part included, came 95% within 394.0 ms, half \
             within 349.0 ms, slowest 399.0 ms for \"query 99\", over 100 searches that had more, \
             of which 3 reordered the first answer's rows (no limit)\n"
            ) && outcome.output.contains(
                "dates      Spotlight gave 897 last-used dates in 0.23 s using 0.04 s of CPU, \
                 keeping 64.0 KB; 199 of 200 sampled match the file's own date within 1 s (no \
                 limit)\n           differs by 3600 s: /Users/me/a.pdf\n"
            ),
            "{}",
            outcome.output
        );
        assert!(
            complete_line(&[], 0, &[])
                .0
                .contains("every first answer was already whole")
        );
        assert!(dates_line(None).0.contains("searches read them as they go"));
    }

    #[test]
    fn a_change_seen_late_or_never_fails_freshness() {
        let late = [("rename".to_owned(), Ok(Duration::from_millis(2500)))];
        let never = [("delete".to_owned(), Err("not seen within 10 s".to_owned()))];
        assert!(!freshness_line(&late).1);
        let (line, passed) = freshness_line(&never);
        assert!(!passed);
        assert!(line.contains("delete not seen within 10 s"));
        assert!(!freshness_line(&[]).1);
    }

    #[test]
    fn any_drift_fails_and_shows_at_most_ten_examples() {
        let drift = Drift {
            missing: (0..12)
                .map(|at| format!("/Users/me/missing-{at}"))
                .collect(),
            extra: vec!["/Users/me/extra".to_owned()],
            entries: 100,
            cleared: 2,
        };
        let (line, passed) = drift_line(Some(&drift), SECOND_LOOK);
        assert!(!passed);
        assert!(line.contains("12 missing and 1 extra among 100 entries"));
        assert!(line.contains("cleared 2"));
        assert!(line.contains("missing-9\n"));
        assert!(!line.contains("missing-10"));
        assert!(line.contains("extra   /Users/me/extra"));
        assert!(!drift_line(None, SECOND_LOOK).1);
    }

    #[test]
    fn a_busy_idle_window_fails() {
        let busy = Idle {
            cpu: Duration::from_millis(600),
            over: Duration::from_secs(30),
        };
        let (line, passed) = idle_line(Some(busy));
        assert!(!passed);
        assert!(line.contains("2.00% of one core"));
    }

    #[test]
    fn too_much_memory_or_none_read_fails() {
        assert!(!files_memory_line(1, Some(151 * 1024 * 1024)).1);
        assert!(!files_memory_line(1, None).1);
        assert!(files_memory_line(1, Some(149 * 1024 * 1024)).1);
    }

    #[test]
    fn a_peak_over_the_limit_fails_build() {
        let mut ready = healthy(true).ready.expect("ready");
        ready.peak = Some(301 * 1024 * 1024);
        assert!(!build_line(&ready).1);
        ready.peak = None;
        assert!(build_line(&ready).1);
    }

    #[test]
    fn an_index_that_never_gets_ready_fails_files() {
        let never = |_| Measured::not_ready("the index was not ready after 600 s".to_owned());
        let outcome = run(
            &["files".into()],
            Path::new("/nowhere"),
            &Host {
                hidden_for: &idle_app,
                memory: &small,
                files: &never,
            },
        );
        assert_eq!(outcome.code, 1);
        assert!(outcome.output.contains("not ready after 600 s"));
    }

    #[test]
    fn other_commands_are_refused() {
        let outcome = run(
            &["exercise".into()],
            Path::new("/nowhere"),
            &host(&idle_app),
        );
        assert_eq!(outcome.code, 2);
    }
}
