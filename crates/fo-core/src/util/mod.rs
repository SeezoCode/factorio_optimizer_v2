//! Helpers shared by every module: Java's random number generators, lenient JSON readers, JSON output as the Kotlin
//! version wrote it, Java number formatting.

pub mod de;
pub mod fmt;
pub mod json;
pub mod jsoncmp;
pub mod random;

/// A list as Kotlin prints one in messages: "[a, b, c]".
pub fn kotlin_list<I, T>(items: I) -> String
where
    I: IntoIterator<Item = T>,
    T: std::fmt::Display,
{
    format!("[{}]", items.into_iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", "))
}
