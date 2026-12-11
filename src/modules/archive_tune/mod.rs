//! ArchiveTune-format `.arch` modules: manifest validation, packaging
//! (ZIP + sha256), and the on-disk manager (install/order/resolve).
//!
//! These implement the `.arch` API v1 contract documented in MODULES.md;
//! the QuickJS engine and host APIs they run on live in
//! [`super::runtime`].

pub mod manager;
pub mod manifest;
pub mod package;
