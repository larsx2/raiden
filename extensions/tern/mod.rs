macro_rules! commands {
    ($($then:tt)*) => {
        $($then)*![view, screen, focus, open_tab, reveal, launch]
    };
}

macro_rules! names {
    ($($command:ident),*) => {
        &[$(stringify!($command)),*]
    };
}

pub const COMMANDS: &[&str] = commands!(names);

pub mod herdr;
#[cfg(feature = "tauri")]
mod plugin;
pub mod rex;
pub mod sessions;

#[cfg(feature = "tauri")]
pub use plugin::{Needs, Row, init, row};

#[cfg(test)]
mod tests {
    #[test]
    fn the_search_row_opens_the_mode() {
        let id = format!("id: \"{}\",", super::sessions::VIEW_ID);
        assert!(
            include_str!("index.tsx").contains(&id),
            "the mode's id in index.tsx is not {}",
            super::sessions::VIEW_ID
        );
    }
}
