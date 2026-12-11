//! Shared domain models + provider trait.
//! Every provider (ytmusic, .arch module, local files) returns the same types.
//!
//! - [`model`] — Track/Album/Artist/Playlist/StreamInfo/Lyrics data types.
//! - [`provider`] — the `MusicProvider` trait every source implements.

pub mod model;
pub mod provider;

pub use model::*;
pub use provider::MusicProvider;
