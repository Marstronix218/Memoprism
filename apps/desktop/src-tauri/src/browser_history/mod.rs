//! History importers for browsers that do not use Chrome's on-disk layout.
//! Chromium-based browsers are handled in `platform.rs`; each module here
//! exposes the same two entry points, `discover_profiles` and
//! `import_history`, which `platform.rs` dispatches to by `HistoryFormat`.

pub mod firefox;
pub mod safari;
