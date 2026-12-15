macro_rules! extensions {
    ($($name:ident),* $(,)?) => {
        $(pub mod $name;)*

        pub const EXTENSIONS: &[(&str, &[&str])] = &[$((stringify!($name), $name::COMMANDS)),*];
    };
}

extensions!(github, tern);

#[cfg(test)]
mod tests;
