//! Platform integrations: OS services that differ per operating system.
//!
//! Currently: [`media_controls`] (MPRIS on Linux, SMTC on Windows, Now
//! Playing on macOS, all via playwire).
pub mod media_controls;
