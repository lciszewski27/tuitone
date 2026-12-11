//! Module systems: `.arch` installs, on-disk catalog, settings, ordering.
//!
//! - [`archive_tune`] — the `.arch` format (manifest/package/manager),
//!   ArchiveTune API v1 compatible (see MODULES.md).
//! - [`runtime`] — the QuickJS engine and host APIs modules run on.
//! - [`native`] — reserved for a future tuitone-native module API.
pub mod archive_tune;
pub mod native;
pub mod runtime;
