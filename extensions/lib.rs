macro_rules! extensions {
    ($($name:ident),* $(,)?) => {
        $(pub mod $name;)*

        pub const EXTENSIONS: &[(&str, &[&str])] = &[$((stringify!($name), $name::COMMANDS)),*];
    };
}

extensions!(github);

#[cfg(test)]
mod tests;
