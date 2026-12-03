fn main() {
    let attributes = tauri_build::Attributes::new().plugin(
        "github",
        tauri_build::InlinedPlugin::new()
            .commands(raiden_extensions::github::COMMANDS)
            .default_permission(tauri_build::DefaultPermissionRule::AllowAllCommands),
    );
    tauri_build::try_build(attributes).expect("failed to run tauri-build");
}
