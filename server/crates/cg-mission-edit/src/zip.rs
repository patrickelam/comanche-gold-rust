//! Stored (uncompressed) ZIP writing for mission bundle downloads is owned
//! canonically by `cg_asset::stored_zip` so the writer and both wire readers
//! share one format implementation. This module re-exports it for the
//! mission-editor crate surface.

pub use cg_asset::stored_zip::{crc32, store_zip};
