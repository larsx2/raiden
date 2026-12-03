macro_rules! commands {
    ($($then:tt)*) => {
        $($then)*![view, refresh, allow, avatar, pin, context]
    };
}

macro_rules! names {
    ($($command:ident),*) => {
        &[$(stringify!($command)),*]
    };
}

pub const COMMANDS: &[&str] = commands!(names);

#[cfg(feature = "tauri")]
mod plugin;
pub mod pulls;

#[cfg(feature = "tauri")]
pub use plugin::{Needs, Row, init, row};

#[cfg(test)]
mod tests {
    use super::COMMANDS;

    fn called_by_the_screen() -> Vec<&'static str> {
        include_str!("pulls.ts")
            .split("plugin:github|")
            .skip(1)
            .map(|rest| {
                let end = rest
                    .find(|letter: char| !letter.is_ascii_alphanumeric())
                    .unwrap_or(rest.len());
                &rest[..end]
            })
            .collect()
    }

    #[test]
    fn the_screen_calls_only_commands_the_plugin_has() {
        let called = called_by_the_screen();
        assert!(!called.is_empty());
        for name in called {
            assert!(
                COMMANDS.contains(&name),
                "the screen calls plugin:github|{name}, which the plugin does not have"
            );
        }
    }

    #[test]
    fn the_search_row_opens_the_mode() {
        let id = format!("id: \"{}\",", super::pulls::VIEW_ID);
        assert!(
            include_str!("index.tsx").contains(&id),
            "the mode's id in index.tsx is not {}",
            super::pulls::VIEW_ID
        );
    }

    #[test]
    fn the_screen_calls_every_command_the_plugin_has() {
        let called = called_by_the_screen();
        for command in COMMANDS {
            assert!(
                called.contains(command),
                "nothing on the screen calls plugin:github|{command}"
            );
        }
    }
}
