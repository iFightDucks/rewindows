//! Works out how wrong the clock is from the answers of several time servers.
//!
//! The protocol is NTP version 4, [RFC 5905](https://www.rfc-editor.org/rfc/rfc5905).

/// The name of the Windows service that uses all this.
pub const SERVICE: &str = "rewindows-time";
/// The one it takes the place of.
pub const WINDOWS_OWN: &str = "W32Time";
/// Puts Windows' own back when ours keeps crashing, and switches it off again when Windows switched
/// it back on. Ours has too few rights for either, so it can only ask.
pub const RESCUE: &str = "rewindows-rescue";

pub mod agree;
pub mod ask;
pub mod clock;
pub mod reply;
pub mod steer;

#[cfg(test)]
mod recorded;
