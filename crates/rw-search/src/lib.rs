//! Finds files by name, from the drive's own file table instead of folder by folder.

use rw_core::swap::Piece;

/// What this takes the place of.
pub const PIECE: Piece = Piece {
    name: "search",
    service: "WSearch",
};
/// The name of our own service.
pub const SERVICE: &str = "rewindows-search";
/// Puts Windows' own back when ours keeps crashing.
pub const RESCUE: &str = "rewindows-rescue-search";

pub mod changes;
pub mod drive;
pub mod index;
pub mod messages;
pub mod ntfs;
pub mod pipe;
pub mod query;
pub mod quiet;
pub mod session;
mod sparse;
pub mod table;
pub mod window;

#[cfg(test)]
mod disk;
