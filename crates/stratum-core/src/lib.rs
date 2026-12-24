//! Stratum Studio core. Must stay free of GPU and UI dependencies.

pub mod blob;
pub mod document;
pub mod gesture;
pub mod history;
pub mod layout_tools;
pub mod paged;
pub mod scene;
pub mod serializer;
pub mod shape;
pub mod vector;
pub mod viewport;
pub mod snap;
pub mod spatial;
pub mod store;
pub mod synthetic;

/// Crate version, exposed so the app shell can report it.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_not_empty() {
        assert!(!version().is_empty());
    }
}