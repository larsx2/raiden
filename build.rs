fn main() {
    let attributes = raiden_extensions::EXTENSIONS.iter().fold(
        tauri_build::Attributes::new(),
        |attributes, (name, commands)| {
            attributes.plugin(
                name,
                tauri_build::InlinedPlugin::new()
                    .commands(commands)
                    .default_permission(tauri_build::DefaultPermissionRule::AllowAllCommands),
            )
        },
    );
    tauri_build::try_build(attributes).expect("failed to run tauri-build");
}
