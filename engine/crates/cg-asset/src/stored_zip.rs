//! STORED-method ZIP parser for mission bundles.
//!
//! Only the subset emitted by the mission-bundle writer is supported:
//! uncompressed entries without encryption or data descriptors. Archives
//! ending exactly after their local entries are accepted for compatibility
//! with existing bundle transport fixtures; when a central directory is
//! present it is bounds-checked and matched against the local entries.

use std::fmt;

const LOCAL_HEADER_SIGNATURE: u32 = u32::from_le_bytes([b'P', b'K', 3, 4]);
const CENTRAL_HEADER_SIGNATURE: u32 = u32::from_le_bytes([b'P', b'K', 1, 2]);
const END_OF_CENTRAL_DIRECTORY_SIGNATURE: u32 = u32::from_le_bytes([b'P', b'K', 5, 6]);
const LOCAL_HEADER_LEN: usize = 30;
const CENTRAL_HEADER_LEN: usize = 46;
const END_OF_CENTRAL_DIRECTORY_LEN: usize = 22;
const ENCRYPTED_FLAG: u16 = 1 << 0;
const DATA_DESCRIPTOR_FLAG: u16 = 1 << 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoredZipError {
    EmptyArchive,
    TrailingBytes { offset: usize },
    TruncatedLocalHeader { offset: usize },
    TruncatedCentralHeader { offset: usize },
    TruncatedEndOfCentralDirectory { offset: usize },
    MissingEndOfCentralDirectory,
    UnsupportedCompressionMethod { offset: usize, method: u16 },
    UnsupportedFlags { offset: usize, flags: u16 },
    StoredSizeMismatch { offset: usize },
    EntryOverrunsArchive { offset: usize },
    NameNotUtf8 { offset: usize },
    CentralDirectoryMismatch,
    MultiDiskArchive,
}

impl fmt::Display for StoredZipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoredZipError::EmptyArchive => write!(f, "zip archive is empty"),
            StoredZipError::TrailingBytes { offset } => {
                write!(f, "unexpected trailing zip bytes at offset {offset}")
            }
            StoredZipError::TruncatedLocalHeader { offset } => {
                write!(f, "truncated zip local header at offset {offset}")
            }
            StoredZipError::TruncatedCentralHeader { offset } => {
                write!(f, "truncated zip central header at offset {offset}")
            }
            StoredZipError::TruncatedEndOfCentralDirectory { offset } => {
                write!(
                    f,
                    "truncated zip end-of-central-directory at offset {offset}"
                )
            }
            StoredZipError::MissingEndOfCentralDirectory => {
                write!(f, "zip central directory is missing its end record")
            }
            StoredZipError::UnsupportedCompressionMethod { method, .. } => {
                write!(
                    f,
                    "zip entry uses method {method}, only STORED is supported"
                )
            }
            StoredZipError::UnsupportedFlags { flags, .. } => {
                write!(f, "zip entry uses unsupported flags {flags:#06x}")
            }
            StoredZipError::StoredSizeMismatch { offset } => {
                write!(
                    f,
                    "zip stored entry at offset {offset} has mismatched sizes"
                )
            }
            StoredZipError::EntryOverrunsArchive { offset } => {
                write!(f, "zip entry at offset {offset} overruns bundle")
            }
            StoredZipError::NameNotUtf8 { .. } => write!(f, "zip entry name is not utf-8"),
            StoredZipError::CentralDirectoryMismatch => {
                write!(f, "zip central directory does not match local entries")
            }
            StoredZipError::MultiDiskArchive => {
                write!(f, "multi-disk zip archives are unsupported")
            }
        }
    }
}

impl std::error::Error for StoredZipError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredZipEntry<'a> {
    pub name: &'a str,
    pub data: &'a [u8],
}

#[derive(Debug, Clone, Copy)]
struct ParsedLocalEntry<'a> {
    entry: StoredZipEntry<'a>,
    crc32: u32,
    compressed_size: u32,
    uncompressed_size: u32,
    local_header_offset: u32,
}

#[derive(Debug, Clone, Copy)]
struct ParsedCentralEntry<'a> {
    name: &'a str,
    crc32: u32,
    compressed_size: u32,
    uncompressed_size: u32,
    local_header_offset: u32,
}

fn read_u16(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(data[offset..offset + 2].try_into().unwrap())
}

fn read_u32(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap())
}

fn validate_supported_entry(
    offset: usize,
    flags: u16,
    method: u16,
    compressed_size: u32,
    uncompressed_size: u32,
) -> Result<(), StoredZipError> {
    if method != 0 {
        return Err(StoredZipError::UnsupportedCompressionMethod { offset, method });
    }
    if flags & (ENCRYPTED_FLAG | DATA_DESCRIPTOR_FLAG) != 0 {
        return Err(StoredZipError::UnsupportedFlags { offset, flags });
    }
    if compressed_size != uncompressed_size {
        return Err(StoredZipError::StoredSizeMismatch { offset });
    }
    Ok(())
}

fn entries_only<'a>(entries: Vec<ParsedLocalEntry<'a>>) -> Vec<StoredZipEntry<'a>> {
    entries.into_iter().map(|entry| entry.entry).collect()
}

/// Parse and bounds-check all local entries before returning any of them.
pub fn parse(data: &[u8]) -> Result<Vec<StoredZipEntry<'_>>, StoredZipError> {
    if data.is_empty() {
        return Err(StoredZipError::EmptyArchive);
    }

    let mut entries = Vec::new();
    let mut cursor = 0usize;
    loop {
        if cursor == data.len() {
            return Ok(entries_only(entries));
        }
        if data.len() - cursor < 4 {
            return Err(StoredZipError::TrailingBytes { offset: cursor });
        }

        match read_u32(data, cursor) {
            LOCAL_HEADER_SIGNATURE => {
                if data.len() - cursor < LOCAL_HEADER_LEN {
                    return Err(StoredZipError::TruncatedLocalHeader { offset: cursor });
                }
                let flags = read_u16(data, cursor + 6);
                let method = read_u16(data, cursor + 8);
                let crc32 = read_u32(data, cursor + 14);
                let compressed_size = read_u32(data, cursor + 18);
                let uncompressed_size = read_u32(data, cursor + 22);
                validate_supported_entry(
                    cursor,
                    flags,
                    method,
                    compressed_size,
                    uncompressed_size,
                )?;

                let name_len = usize::from(read_u16(data, cursor + 26));
                let extra_len = usize::from(read_u16(data, cursor + 28));
                let name_start = cursor + LOCAL_HEADER_LEN;
                let name_end = name_start
                    .checked_add(name_len)
                    .ok_or(StoredZipError::EntryOverrunsArchive { offset: cursor })?;
                let data_start = name_end
                    .checked_add(extra_len)
                    .ok_or(StoredZipError::EntryOverrunsArchive { offset: cursor })?;
                let data_end = data_start
                    .checked_add(uncompressed_size as usize)
                    .ok_or(StoredZipError::EntryOverrunsArchive { offset: cursor })?;
                if data_end > data.len() {
                    return Err(StoredZipError::EntryOverrunsArchive { offset: cursor });
                }

                let name = std::str::from_utf8(&data[name_start..name_end])
                    .map_err(|_| StoredZipError::NameNotUtf8 { offset: cursor })?;
                entries.push(ParsedLocalEntry {
                    entry: StoredZipEntry {
                        name,
                        data: &data[data_start..data_end],
                    },
                    crc32,
                    compressed_size,
                    uncompressed_size,
                    local_header_offset: cursor as u32,
                });
                cursor = data_end;
            }
            CENTRAL_HEADER_SIGNATURE => {
                return parse_central_directory(data, cursor, entries);
            }
            END_OF_CENTRAL_DIRECTORY_SIGNATURE => {
                return finish_central_directory(data, cursor, cursor, entries, Vec::new());
            }
            _ => return Err(StoredZipError::TrailingBytes { offset: cursor }),
        }
    }
}

fn parse_central_directory<'a>(
    data: &'a [u8],
    central_start: usize,
    local_entries: Vec<ParsedLocalEntry<'a>>,
) -> Result<Vec<StoredZipEntry<'a>>, StoredZipError> {
    let mut central_entries = Vec::new();
    let mut cursor = central_start;
    loop {
        if cursor == data.len() {
            return Err(StoredZipError::MissingEndOfCentralDirectory);
        }
        if data.len() - cursor < 4 {
            return Err(StoredZipError::TruncatedCentralHeader { offset: cursor });
        }

        match read_u32(data, cursor) {
            CENTRAL_HEADER_SIGNATURE => {
                if data.len() - cursor < CENTRAL_HEADER_LEN {
                    return Err(StoredZipError::TruncatedCentralHeader { offset: cursor });
                }
                let flags = read_u16(data, cursor + 8);
                let method = read_u16(data, cursor + 10);
                let crc32 = read_u32(data, cursor + 16);
                let compressed_size = read_u32(data, cursor + 20);
                let uncompressed_size = read_u32(data, cursor + 24);
                validate_supported_entry(
                    cursor,
                    flags,
                    method,
                    compressed_size,
                    uncompressed_size,
                )?;

                let name_len = usize::from(read_u16(data, cursor + 28));
                let extra_len = usize::from(read_u16(data, cursor + 30));
                let comment_len = usize::from(read_u16(data, cursor + 32));
                let local_header_offset = read_u32(data, cursor + 42);
                let name_start = cursor + CENTRAL_HEADER_LEN;
                let name_end = name_start
                    .checked_add(name_len)
                    .ok_or(StoredZipError::TruncatedCentralHeader { offset: cursor })?;
                let record_end = name_end
                    .checked_add(extra_len)
                    .and_then(|end| end.checked_add(comment_len))
                    .ok_or(StoredZipError::TruncatedCentralHeader { offset: cursor })?;
                if record_end > data.len() {
                    return Err(StoredZipError::TruncatedCentralHeader { offset: cursor });
                }

                let name = std::str::from_utf8(&data[name_start..name_end])
                    .map_err(|_| StoredZipError::NameNotUtf8 { offset: cursor })?;
                central_entries.push(ParsedCentralEntry {
                    name,
                    crc32,
                    compressed_size,
                    uncompressed_size,
                    local_header_offset,
                });
                cursor = record_end;
            }
            END_OF_CENTRAL_DIRECTORY_SIGNATURE => {
                return finish_central_directory(
                    data,
                    cursor,
                    central_start,
                    local_entries,
                    central_entries,
                );
            }
            _ => return Err(StoredZipError::TruncatedCentralHeader { offset: cursor }),
        }
    }
}

fn finish_central_directory<'a>(
    data: &[u8],
    end_record_offset: usize,
    central_start: usize,
    local_entries: Vec<ParsedLocalEntry<'a>>,
    central_entries: Vec<ParsedCentralEntry<'a>>,
) -> Result<Vec<StoredZipEntry<'a>>, StoredZipError> {
    if data.len() - end_record_offset < END_OF_CENTRAL_DIRECTORY_LEN {
        return Err(StoredZipError::TruncatedEndOfCentralDirectory {
            offset: end_record_offset,
        });
    }

    let disk_number = read_u16(data, end_record_offset + 4);
    let central_disk = read_u16(data, end_record_offset + 6);
    let entries_this_disk = read_u16(data, end_record_offset + 8);
    let entries_total = read_u16(data, end_record_offset + 10);
    if disk_number != 0 || central_disk != 0 || entries_this_disk != entries_total {
        return Err(StoredZipError::MultiDiskArchive);
    }

    let central_size = read_u32(data, end_record_offset + 12) as usize;
    let central_offset = read_u32(data, end_record_offset + 16) as usize;
    let comment_len = usize::from(read_u16(data, end_record_offset + 20));
    let end = end_record_offset
        .checked_add(END_OF_CENTRAL_DIRECTORY_LEN)
        .and_then(|end| end.checked_add(comment_len))
        .ok_or(StoredZipError::TruncatedEndOfCentralDirectory {
            offset: end_record_offset,
        })?;
    if end > data.len() {
        return Err(StoredZipError::TruncatedEndOfCentralDirectory {
            offset: end_record_offset,
        });
    }
    if end != data.len() {
        return Err(StoredZipError::TrailingBytes { offset: end });
    }
    if central_offset != central_start
        || central_size != end_record_offset - central_start
        || usize::from(entries_total) != central_entries.len()
        || central_entries.len() != local_entries.len()
    {
        return Err(StoredZipError::CentralDirectoryMismatch);
    }

    for (local, central) in local_entries.iter().zip(central_entries.iter()) {
        if local.entry.name != central.name
            || local.crc32 != central.crc32
            || local.compressed_size != central.compressed_size
            || local.uncompressed_size != central.uncompressed_size
            || local.local_header_offset != central.local_header_offset
        {
            return Err(StoredZipError::CentralDirectoryMismatch);
        }
    }

    Ok(entries_only(local_entries))
}

/// CRC-32 (IEEE 802.3, polynomial 0xEDB88320) — the same primitive PNG
/// chunks use.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc_table = [0u32; 256];
    for (index, entry) in crc_table.iter_mut().enumerate() {
        let mut crc_value = index as u32;
        for _ in 0..8 {
            crc_value = if crc_value & 1 != 0 { 0xEDB8_8320 ^ (crc_value >> 1) } else { crc_value >> 1 };
        }
        *entry = crc_value;
    }
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc = crc_table[((crc ^ u32::from(byte)) & 0xff) as usize] ^ (crc >> 8);
    }
    !crc
}

/// Build a stored ZIP archive from `(name, bytes)` entries. Names are
/// written as UTF-8 paths with forward slashes. Output is deterministic
/// (fixed DOS timestamp 0, no extra fields) and round-trips through
/// [`parse`]: local file headers, central directory, end-of-central-directory
/// record.
pub fn store_zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut archive = Vec::new();
    let mut central_directory = Vec::new();

    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let offset = archive.len() as u32;

        // Local file header.
        archive.extend_from_slice(&LOCAL_HEADER_SIGNATURE.to_le_bytes());
        archive.extend_from_slice(&20u16.to_le_bytes()); // version needed
        archive.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        archive.extend_from_slice(&0u16.to_le_bytes()); // method: store
        archive.extend_from_slice(&0u16.to_le_bytes()); // mod time
        archive.extend_from_slice(&0u16.to_le_bytes()); // mod date
        archive.extend_from_slice(&crc.to_le_bytes());
        archive.extend_from_slice(&(data.len() as u32).to_le_bytes());
        archive.extend_from_slice(&(data.len() as u32).to_le_bytes());
        archive.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes()); // extra len
        archive.extend_from_slice(name_bytes);
        archive.extend_from_slice(data);

        // Central directory record.
        central_directory.extend_from_slice(&CENTRAL_HEADER_SIGNATURE.to_le_bytes());
        central_directory.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central_directory.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central_directory.extend_from_slice(&0x0800u16.to_le_bytes());
        central_directory.extend_from_slice(&0u16.to_le_bytes());
        central_directory.extend_from_slice(&0u16.to_le_bytes());
        central_directory.extend_from_slice(&0u16.to_le_bytes());
        central_directory.extend_from_slice(&crc.to_le_bytes());
        central_directory.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central_directory.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central_directory.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central_directory.extend_from_slice(&0u16.to_le_bytes()); // extra
        central_directory.extend_from_slice(&0u16.to_le_bytes()); // comment
        central_directory.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central_directory.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central_directory.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central_directory.extend_from_slice(&offset.to_le_bytes());
        central_directory.extend_from_slice(name_bytes);
    }

    let cd_offset = archive.len() as u32;
    archive.extend_from_slice(&central_directory);

    // End of central directory.
    archive.extend_from_slice(&END_OF_CENTRAL_DIRECTORY_SIGNATURE.to_le_bytes());
    archive.extend_from_slice(&0u16.to_le_bytes()); // disk
    archive.extend_from_slice(&0u16.to_le_bytes()); // cd disk
    archive.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    archive.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    archive.extend_from_slice(&(central_directory.len() as u32).to_le_bytes());
    archive.extend_from_slice(&cd_offset.to_le_bytes());
    archive.extend_from_slice(&0u16.to_le_bytes()); // comment len
    archive
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writer_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut archive = Vec::new();
        let mut central_directory = Vec::new();
        for (name, data) in entries {
            let name_bytes = name.as_bytes();
            let crc = crc32(data);
            let offset = archive.len() as u32;

            archive.extend_from_slice(&LOCAL_HEADER_SIGNATURE.to_le_bytes());
            archive.extend_from_slice(&20u16.to_le_bytes());
            archive.extend_from_slice(&0x0800u16.to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(&crc.to_le_bytes());
            archive.extend_from_slice(&(data.len() as u32).to_le_bytes());
            archive.extend_from_slice(&(data.len() as u32).to_le_bytes());
            archive.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(name_bytes);
            archive.extend_from_slice(data);

            central_directory.extend_from_slice(&CENTRAL_HEADER_SIGNATURE.to_le_bytes());
            central_directory.extend_from_slice(&20u16.to_le_bytes());
            central_directory.extend_from_slice(&20u16.to_le_bytes());
            central_directory.extend_from_slice(&0x0800u16.to_le_bytes());
            central_directory.extend_from_slice(&0u16.to_le_bytes());
            central_directory.extend_from_slice(&0u16.to_le_bytes());
            central_directory.extend_from_slice(&0u16.to_le_bytes());
            central_directory.extend_from_slice(&crc.to_le_bytes());
            central_directory.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central_directory.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central_directory.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            central_directory.extend_from_slice(&0u16.to_le_bytes());
            central_directory.extend_from_slice(&0u16.to_le_bytes());
            central_directory.extend_from_slice(&0u16.to_le_bytes());
            central_directory.extend_from_slice(&0u16.to_le_bytes());
            central_directory.extend_from_slice(&0u32.to_le_bytes());
            central_directory.extend_from_slice(&offset.to_le_bytes());
            central_directory.extend_from_slice(name_bytes);
        }

        let central_offset = archive.len() as u32;
        archive.extend_from_slice(&central_directory);
        archive.extend_from_slice(&END_OF_CENTRAL_DIRECTORY_SIGNATURE.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        archive.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        archive.extend_from_slice(&(central_directory.len() as u32).to_le_bytes());
        archive.extend_from_slice(&central_offset.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive
    }

    fn bare_local_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut archive = Vec::new();
        for (name, data) in entries {
            archive.extend_from_slice(&LOCAL_HEADER_SIGNATURE.to_le_bytes());
            archive.extend_from_slice(&20u16.to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(&0u32.to_le_bytes());
            archive.extend_from_slice(&(data.len() as u32).to_le_bytes());
            archive.extend_from_slice(&(data.len() as u32).to_le_bytes());
            archive.extend_from_slice(&(name.len() as u16).to_le_bytes());
            archive.extend_from_slice(&0u16.to_le_bytes());
            archive.extend_from_slice(name.as_bytes());
            archive.extend_from_slice(data);
        }
        archive
    }

    fn local_header(name_len: u16, extra_len: u16, size: u32) -> Vec<u8> {
        let mut archive = Vec::new();
        archive.extend_from_slice(&LOCAL_HEADER_SIGNATURE.to_le_bytes());
        archive.extend_from_slice(&20u16.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes());
        archive.extend_from_slice(&0u32.to_le_bytes());
        archive.extend_from_slice(&size.to_le_bytes());
        archive.extend_from_slice(&size.to_le_bytes());
        archive.extend_from_slice(&name_len.to_le_bytes());
        archive.extend_from_slice(&extra_len.to_le_bytes());
        archive
    }

    #[test]
    fn parses_writer_produced_zip_with_central_directory() {
        let zip = writer_zip(&[("C1M1.MIS", b"mis-bytes"), ("C1M1.POS", b"pos-bytes")]);
        let entries = parse(&zip).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "C1M1.MIS");
        assert_eq!(entries[0].data, b"mis-bytes");
        assert_eq!(entries[1].name, "C1M1.POS");
        assert_eq!(entries[1].data, b"pos-bytes");
    }

    #[test]
    fn accepts_bare_local_entries_ending_at_end_of_archive() {
        let zip = bare_local_zip(&[("C1M1.MIS", b"mis-bytes")]);
        let entries = parse(&zip).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "C1M1.MIS");
    }

    #[test]
    fn oversized_name_length_errors_instead_of_panicking() {
        let zip = local_header(u16::MAX, 0, 0);
        assert!(matches!(
            parse(&zip),
            Err(StoredZipError::EntryOverrunsArchive { .. })
        ));
    }

    #[test]
    fn oversized_extra_length_errors_instead_of_panicking() {
        let zip = local_header(0, u16::MAX, 0);
        assert!(matches!(
            parse(&zip),
            Err(StoredZipError::EntryOverrunsArchive { .. })
        ));
    }

    #[test]
    fn partial_trailing_local_header_is_an_error_not_partial_ok() {
        let mut zip = bare_local_zip(&[("GOOD.MIS", b"good")]);
        zip.extend_from_slice(&LOCAL_HEADER_SIGNATURE.to_le_bytes());
        zip.extend_from_slice(&[0u8; 10]);
        assert!(matches!(
            parse(&zip),
            Err(StoredZipError::TruncatedLocalHeader { .. })
        ));
    }

    #[test]
    fn entry_overrun_is_an_error() {
        let zip = local_header(1, 0, 10);
        assert!(matches!(
            parse(&zip),
            Err(StoredZipError::EntryOverrunsArchive { .. })
        ));
    }

    #[test]
    fn store_zip_round_trips_through_parse() {
        let entries: Vec<(String, Vec<u8>)> = vec![
            ("C1M1.MIS".to_string(), b"mis-bytes".to_vec()),
            ("C1M1.POS".to_string(), b"pos-bytes".to_vec()),
            ("manifest.json".to_string(), b"{}".to_vec()),
        ];
        let zip = store_zip(&entries);
        let parsed = parse(&zip).unwrap();
        assert_eq!(parsed.len(), entries.len());
        for (parsed, (name, bytes)) in parsed.iter().zip(entries.iter()) {
            assert_eq!(parsed.name, name);
            assert_eq!(parsed.data, bytes.as_slice());
        }
    }

    #[test]
    fn empty_archive_is_an_error() {
        assert!(matches!(parse(&[]), Err(StoredZipError::EmptyArchive)));
    }

    #[test]
    fn unsupported_method_is_an_error() {
        let mut zip = bare_local_zip(&[("A.MIS", b"x")]);
        zip[8] = 8; // deflate
        assert!(matches!(
            parse(&zip),
            Err(StoredZipError::UnsupportedCompressionMethod { method: 8, .. })
        ));
    }

    #[test]
    fn data_descriptor_flag_is_rejected() {
        let mut zip = bare_local_zip(&[("A.MIS", b"x")]);
        zip[6] = DATA_DESCRIPTOR_FLAG as u8;
        assert!(matches!(
            parse(&zip),
            Err(StoredZipError::UnsupportedFlags { .. })
        ));
    }

    #[test]
    fn mismatched_stored_sizes_are_an_error() {
        let mut zip = bare_local_zip(&[("A.MIS", b"x")]);
        zip[18] = 2; // compressed size disagrees with uncompressed size 1
        assert!(matches!(
            parse(&zip),
            Err(StoredZipError::StoredSizeMismatch { .. })
        ));
    }

    #[test]
    fn trailing_garbage_after_entries_is_an_error() {
        let mut zip = bare_local_zip(&[("A.MIS", b"x")]);
        zip.extend_from_slice(b"junk");
        assert!(matches!(
            parse(&zip),
            Err(StoredZipError::TrailingBytes { .. })
        ));
    }
}
