//! PFF2 archive writer — produces byte streams that the canonical
//! `cg_asset::pff::Pff` reader opens without error.
//!
//! Layout (matching `docs/specs/pff-format.md`):
//!
//! ```text
//! 20-byte header: u32 header_size(20), "PFF2", u32 num_files,
//!                 u32 entry_size(32), u32 table_offset
//! entry data:     concatenated blobs in entry order
//! entry table:    32-byte records at table_offset —
//!                 +0 unused(0), +4 data_offset, +8 size, +12 unused(0),
//!                 +16 name (16 bytes, NUL-padded)
//! ```

/// Pack `(name, bytes)` entries into a PFF2 archive. Names must fit the
/// fixed 16-byte entry field and are stored as-is (lookup is
/// case-insensitive).
pub fn build_pff(entries: &[(&str, &[u8])]) -> Result<Vec<u8>, String> {
    for (name, _) in entries {
        if name.len() > 16 {
            return Err(format!("PFF entry name {name:?} exceeds 16 bytes"));
        }
    }
    let mut data_len = 0u64;
    let mut data_offsets = Vec::with_capacity(entries.len());
    for (_, entry_bytes) in entries {
        data_offsets.push(20 + data_len);
        data_len += entry_bytes.len() as u64;
    }
    let table_offset = 20 + data_len;

    let mut archive = Vec::with_capacity((table_offset + entries.len() as u64 * 32) as usize);
    archive.extend_from_slice(&20u32.to_le_bytes());
    archive.extend_from_slice(b"PFF2");
    archive.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    archive.extend_from_slice(&32u32.to_le_bytes());
    archive.extend_from_slice(&(table_offset as u32).to_le_bytes());
    for (_, entry_bytes) in entries {
        archive.extend_from_slice(entry_bytes);
    }
    for ((name, entry_bytes), data_offset) in entries.iter().zip(data_offsets) {
        archive.extend_from_slice(&0u32.to_le_bytes());
        archive.extend_from_slice(&(data_offset as u32).to_le_bytes());
        archive.extend_from_slice(&(entry_bytes.len() as u32).to_le_bytes());
        archive.extend_from_slice(&0u32.to_le_bytes());
        let mut name_field = [0u8; 16];
        name_field[..name.len()].copy_from_slice(name.as_bytes());
        archive.extend_from_slice(&name_field);
    }
    Ok(archive)
}
