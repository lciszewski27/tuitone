//! Reserved for a future tuitone-native module API.
//!
//! Nothing lives here yet: `.arch` (ArchiveTune-format) modules run on
//! the QuickJS runtime in [`super::runtime`] with the format code in
//! [`super::archive_tune`]. A native API would sit next to those —
//! sharing the [`crate::core::MusicProvider`] trait — so the two module
//! systems stay cleanly separable until one exists.
