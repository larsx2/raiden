const GITHUB_COMMANDS: &[&str] = &["view", "refresh", "allow", "avatar", "pin", "context"];

fn main() {
    println!(
        "cargo:rustc-env=GITHUB_COMMANDS={}",
        GITHUB_COMMANDS.join(",")
    );
    let attributes = tauri_build::Attributes::new().plugin(
        "github",
        tauri_build::InlinedPlugin::new()
            .commands(GITHUB_COMMANDS)
            .default_permission(tauri_build::DefaultPermissionRule::AllowAllCommands),
    );
    tauri_build::try_build(attributes).expect("failed to run tauri-build");
}
