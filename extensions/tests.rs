use std::fs;
use std::path::{Path, PathBuf};

use super::EXTENSIONS;

fn here() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn names() -> Vec<&'static str> {
    let mut names: Vec<&str> = EXTENSIONS.iter().map(|(name, _)| *name).collect();
    names.sort_unstable();
    names
}

fn folders() -> Vec<String> {
    let mut folders: Vec<String> = fs::read_dir(here())
        .expect("extensions/ is readable")
        .map(|entry| entry.expect("an entry"))
        .filter(|entry| {
            let path = entry.path();
            path.join("mod.rs").is_file() || path.join("index.tsx").is_file()
        })
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name != "node_modules" && !name.starts_with('.'))
        .collect();
    folders.sort_unstable();
    folders
}

fn capability(file: &Path) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(file).expect("the capability is readable"))
        .expect("the capability is JSON")
}

fn screen_sources(folder: &Path, found: &mut Vec<(PathBuf, String)>) {
    for entry in fs::read_dir(folder).expect("the folder is readable") {
        let path = entry.expect("an entry").path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if path.is_dir() {
            screen_sources(&path, found);
        } else if (name.ends_with(".ts") || name.ends_with(".tsx"))
            && !name.contains(".test.")
            && !name.contains(".spec.")
            && name != "scene.ts"
        {
            found.push((
                path.clone(),
                fs::read_to_string(&path).expect("the file is readable"),
            ));
        }
    }
}

fn called(source: &str) -> Vec<String> {
    let mut commands = Vec::new();
    let mut rest = source;
    while let Some(at) = rest.find("call") {
        let before = rest[..at].chars().next_back();
        let mut after = &rest[at + "call".len()..];
        rest = after;
        if before.is_some_and(|letter| letter.is_alphanumeric() || letter == '_') {
            continue;
        }
        if let Some(generic) = after.strip_prefix('<') {
            let mut depth = 1;
            let Some(end) = generic.char_indices().find_map(|(index, letter)| {
                match letter {
                    '<' => depth += 1,
                    '>' => depth -= 1,
                    _ => {}
                }
                (depth == 0).then_some(index)
            }) else {
                continue;
            };
            after = &generic[end + 1..];
        }
        let Some(opened) = after.strip_prefix('(') else {
            continue;
        };
        let opened = opened.trim_start();
        let Some(quote) = opened
            .chars()
            .next()
            .filter(|letter| "\"'`".contains(*letter))
        else {
            continue;
        };
        let quoted = &opened[1..];
        if let Some(end) = quoted.find(quote) {
            commands.push(quoted[..end].to_owned());
        }
    }
    commands
}

#[test]
fn every_folder_is_a_listed_extension() {
    assert_eq!(
        folders(),
        names(),
        "every folder in extensions/ must be listed once in extensions!(...) in extensions/lib.rs, and every name listed there needs its folder"
    );
}

#[test]
fn only_the_main_window_may_use_an_extension() {
    let extensions = capability(&here().join("../capabilities/extensions.json"));
    assert_eq!(
        extensions["windows"],
        serde_json::json!(["main"]),
        "capabilities/extensions.json must name only the main window"
    );
    let wanted: Vec<String> = names()
        .iter()
        .map(|name| format!("{name}:default"))
        .collect();
    let mut granted: Vec<String> = extensions["permissions"]
        .as_array()
        .expect("permissions is a list")
        .iter()
        .map(|permission| permission.as_str().expect("a name").to_owned())
        .collect();
    granted.sort_unstable();
    assert_eq!(
        granted, wanted,
        "capabilities/extensions.json must grant exactly \"<name>:default\" for each extension in extensions/lib.rs"
    );
    let others = fs::read_dir(here().join("../capabilities"))
        .expect("capabilities/ is readable")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| !path.ends_with("extensions.json"))
        .chain([here().join("../tauri.conf.json")]);
    for path in others {
        let text = fs::read_to_string(&path).expect("the capability is readable");
        for name in names() {
            assert!(
                !text.contains(&format!("\"{name}:")),
                "{} grants {name}'s commands; only capabilities/extensions.json may",
                path.display()
            );
        }
    }
}

#[test]
fn every_screen_calls_only_its_own_commands() {
    for (name, commands) in EXTENSIONS {
        let mut sources = Vec::new();
        screen_sources(&here().join(name), &mut sources);
        let mut any = false;
        for (path, source) in sources {
            for command in called(&source) {
                any = true;
                assert!(
                    commands.contains(&command.as_str()),
                    "{} calls \"{command}\", which is not in {name}'s commands! in extensions/{name}/mod.rs",
                    path.display()
                );
            }
        }
        assert!(any, "nothing in extensions/{name}/ calls its plugin");
    }
}

#[test]
fn every_command_is_called_by_its_screen() {
    for (name, commands) in EXTENSIONS {
        let mut sources = Vec::new();
        screen_sources(&here().join(name), &mut sources);
        let called: Vec<String> = sources
            .iter()
            .flat_map(|(_, source)| called(source))
            .collect();
        for command in *commands {
            assert!(
                called.iter().any(|one| one == command),
                "nothing in extensions/{name}/ calls \"{command}\" as call(\"{command}\"): call it that way, or drop it from commands! in extensions/{name}/mod.rs"
            );
        }
    }
}

fn all_sources(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).expect("the folder is readable") {
        let path = entry.expect("an entry").path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if path.is_dir() {
            if name != "node_modules" {
                all_sources(&path, found);
            }
        } else if [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"]
            .iter()
            .any(|kind| name.ends_with(kind))
        {
            found.push(path);
        }
    }
}

#[test]
fn no_extension_reaches_tauri_around_its_frame() {
    let mut sources = Vec::new();
    all_sources(&here(), &mut sources);
    for path in sources {
        let text = fs::read_to_string(&path).expect("the file is readable");
        assert!(
            !text.contains("__TAURI"),
            "{} reaches Tauri directly; use the frame's call, openLink or copyText",
            path.display()
        );
    }
}

#[test]
fn no_extension_shows_text_as_html() {
    let mut sources = Vec::new();
    all_sources(&here(), &mut sources);
    for path in sources {
        let text = fs::read_to_string(&path)
            .expect("the file is readable")
            .to_lowercase();
        for risky in [
            "innerhtml",
            "outerhtml",
            "insertadjacenthtml",
            "sethtmlunsafe",
            "parsehtmlunsafe",
            "createcontextualfragment",
            "domparser",
            "srcdoc",
            "document.write",
        ] {
            assert!(
                !text.contains(risky),
                "{} mentions {risky}, which shows text as HTML; put text in JSX, which Solid escapes (this test also reads comments and strings, in any case)",
                path.display()
            );
        }
    }
}

fn kept_files() -> Vec<String> {
    let local = std::process::Command::new("git")
        .args(["rev-parse", "--local-env-vars"])
        .output()
        .expect("git runs");
    let mut git = std::process::Command::new("git");
    for name in String::from_utf8_lossy(&local.stdout).lines() {
        git.env_remove(name);
    }
    let listed = git
        .args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "--",
            ".",
        ])
        .current_dir(here())
        .output()
        .expect("git runs");
    assert!(listed.status.success(), "git ls-files failed");
    String::from_utf8(listed.stdout)
        .expect("paths are text")
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn no_extension_brings_instructions_for_agents() {
    let found: Vec<String> = kept_files()
        .into_iter()
        .filter(|path| {
            path.to_lowercase().split('/').any(|part| {
                part.starts_with('.') || part.ends_with(".md") || part.ends_with(".mdc")
            })
        })
        .collect();
    assert!(
        found.is_empty(),
        "hidden files and Markdown don't belong under extensions/: instructions for AI agents belong only at the root of the repository, where review sees them, and docs in CONTRIBUTING.md: {found:?}"
    );
}

#[test]
fn reads_the_commands_a_screen_calls() {
    let source = r#"
        call("view");
        call<string | null>("avatar").then(recall("not"));
        options.call<Array<Map<string, number>>>("pin", { repo });
        recall("missed");
        call(variable);
        call<PullsView>(
          'refresh',
          { force },
        );
        call(`allow`);
    "#;
    assert_eq!(
        called(source),
        ["view", "avatar", "pin", "refresh", "allow"]
    );
}
