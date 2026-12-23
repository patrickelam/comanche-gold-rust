//! PFF2 archive reader.
//!
//! Format spec: `docs/specs/pff-format.md` (oracle-verified). Summary:
//! 20-byte header, entry table at an absolute offset, 32-byte entries,
//! case-insensitive linear-scan lookup. Entry fields +0/+12 are unused
//! (probably hashes); +4 is the absolute data offset, +8 the size.

use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};

const HEADER_SIZE: u32 = 20;
const ENTRY_SIZE: u32 = 32;
const MAGIC: &[u8; 4] = b"PFF2";
const NAME_LEN: usize = 16;

#[derive(Debug)]
pub enum PffError {
    Io(io::Error),
    BadHeaderSize(u32),
    BadMagic([u8; 4]),
    BadEntrySize(u32),
    TableOutOfBounds,
    EntryOutOfBounds,
}

impl fmt::Display for PffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PffError::Io(e) => write!(f, "io error: {e}"),
            PffError::BadHeaderSize(v) => write!(f, "bad header size {v:#x}, expected {HEADER_SIZE:#x}"),
            PffError::BadMagic(m) => write!(f, "bad magic {:?}, expected PFF2", String::from_utf8_lossy(m)),
            PffError::BadEntrySize(v) => write!(f, "bad entry size {v:#x}, expected {ENTRY_SIZE:#x}"),
            PffError::TableOutOfBounds => write!(f, "entry table extends past end of archive"),
            PffError::EntryOutOfBounds => write!(f, "entry data extends past end of archive"),
        }
    }
}

impl std::error::Error for PffError {}

impl From<io::Error> for PffError {
    fn from(e: io::Error) -> Self {
        PffError::Io(e)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PffEntry {
    pub name: String,
    pub data_offset: u32,
    pub size: u32,
}

/// A mounted PFF2 archive. Generic over the backing reader so tests can use
/// in-memory cursors and the game uses files.
pub struct Pff<R> {
    reader: R,
    entries: Vec<PffEntry>,
}

impl<R: Read + Seek> Pff<R> {
    /// Parse the archive header and entry table, validating structural
    /// invariants from `docs/specs/pff-format.md`.
    pub fn open(mut reader: R) -> Result<Self, PffError> {
        let archive_len = reader.seek(SeekFrom::End(0))?;
        reader.seek(SeekFrom::Start(0))?;

        let mut header = [0u8; HEADER_SIZE as usize];
        reader.read_exact(&mut header)?;

        let header_size = u32::from_le_bytes(header[0..4].try_into().unwrap());
        let magic: [u8; 4] = header[4..8].try_into().unwrap();
        let num_files = u32::from_le_bytes(header[8..12].try_into().unwrap());
        let entry_size = u32::from_le_bytes(header[12..16].try_into().unwrap());
        let table_offset = u32::from_le_bytes(header[16..20].try_into().unwrap());

        if header_size != HEADER_SIZE {
            return Err(PffError::BadHeaderSize(header_size));
        }
        if &magic != MAGIC {
            return Err(PffError::BadMagic(magic));
        }
        if entry_size != ENTRY_SIZE {
            return Err(PffError::BadEntrySize(entry_size));
        }
        let table_end = u64::from(table_offset) + u64::from(num_files) * u64::from(entry_size);
        if table_end > archive_len {
            return Err(PffError::TableOutOfBounds);
        }

        reader.seek(SeekFrom::Start(u64::from(table_offset)))?;
        let mut table = vec![0u8; (num_files * entry_size) as usize];
        reader.read_exact(&mut table)?;

        let mut entries = Vec::with_capacity(num_files as usize);
        for raw in table.chunks_exact(ENTRY_SIZE as usize) {
            let data_offset = u32::from_le_bytes(raw[4..8].try_into().unwrap());
            let size = u32::from_le_bytes(raw[8..12].try_into().unwrap());
            let name_bytes = &raw[16..16 + NAME_LEN];
            let end = name_bytes.iter().position(|&b| b == 0).unwrap_or(NAME_LEN);
            let name = String::from_utf8_lossy(&name_bytes[..end]).into_owned();
            if u64::from(data_offset) + u64::from(size) > archive_len {
                return Err(PffError::EntryOutOfBounds);
            }
            entries.push(PffEntry { name, data_offset, size });
        }

        Ok(Pff { reader, entries })
    }

    pub fn entries(&self) -> &[PffEntry] {
        &self.entries
    }

    /// Case-insensitive ASCII lookup, matching the oracle's strcmpi scan.
    /// First match wins.
    pub fn lookup(&self, name: &str) -> Option<&PffEntry> {
        self.entries.iter().find(|e| e.name.eq_ignore_ascii_case(name))
    }

    /// Extract a file's bytes by name.
    pub fn extract(&mut self, name: &str) -> Result<Option<Vec<u8>>, PffError> {
        let Some(entry) = self.lookup(name).cloned() else {
            return Ok(None);
        };
        self.reader.seek(SeekFrom::Start(u64::from(entry.data_offset)))?;
        let mut buf = vec![0u8; entry.size as usize];
        self.reader.read_exact(&mut buf)?;
        Ok(Some(buf))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// Build a minimal valid archive in memory: files packed from offset 20,
    /// table at the end.
    fn build_archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut data = Vec::new();
        let mut entries = Vec::new();
        let mut offset = HEADER_SIZE;
        for (name, bytes) in files {
            entries.push((*name, offset, bytes.len() as u32));
            offset += bytes.len() as u32;
        }
        data.resize(HEADER_SIZE as usize, 0);
        for (_, bytes) in files {
            data.extend_from_slice(bytes);
        }
        let table_offset = data.len() as u32;
        for (name, off, size) in &entries {
            let mut entry = [0u8; ENTRY_SIZE as usize];
            entry[4..8].copy_from_slice(&off.to_le_bytes());
            entry[8..12].copy_from_slice(&size.to_le_bytes());
            let nb = name.as_bytes();
            entry[16..16 + nb.len()].copy_from_slice(nb);
            data.extend_from_slice(&entry);
        }
        let mut header = Vec::new();
        header.extend_from_slice(&HEADER_SIZE.to_le_bytes());
        header.extend_from_slice(MAGIC);
        header.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        header.extend_from_slice(&ENTRY_SIZE.to_le_bytes());
        header.extend_from_slice(&table_offset.to_le_bytes());
        data[..HEADER_SIZE as usize].copy_from_slice(&header);
        data
    }

    #[test]
    fn roundtrip_extract() {
        let archive = build_archive(&[("FOO.TXT", b"hello"), ("bar.bin", b"\x01\x02\x03")]);
        let mut pff = Pff::open(Cursor::new(archive)).unwrap();
        assert_eq!(pff.entries().len(), 2);
        assert_eq!(pff.extract("FOO.TXT").unwrap().unwrap(), b"hello");
        // case-insensitive both directions
        assert_eq!(pff.extract("foo.txt").unwrap().unwrap(), b"hello");
        assert_eq!(pff.extract("BAR.BIN").unwrap().unwrap(), b"\x01\x02\x03");
        assert!(pff.extract("missing").unwrap().is_none());
    }

    #[test]
    fn rejects_bad_magic() {
        let mut archive = build_archive(&[]);
        archive[4] = b'X';
        assert!(matches!(
            Pff::open(Cursor::new(archive)),
            Err(PffError::BadMagic(_))
        ));
    }

    #[test]
    fn rejects_truncated_table() {
        let archive = build_archive(&[("A", b"x")]);
        let truncated = archive[..archive.len() - 10].to_vec();
        assert!(matches!(
            Pff::open(Cursor::new(truncated)),
            Err(PffError::TableOutOfBounds) | Err(PffError::EntryOutOfBounds) | Err(PffError::Io(_))
        ));
    }

    /// Byte-parity validation against the real CGOLD.PFF. Skipped silently
    /// when the game files are not present (they are never committed).
    #[test]
    fn validates_real_cgold_pff() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Cgold.pff");
        let Ok(file) = std::fs::File::open(&path) else {
            eprintln!("skipping: {} not present", path.display());
            return;
        };
        let mut pff = Pff::open(std::io::BufReader::new(file)).unwrap();
        assert_eq!(pff.entries().len(), 1958);
        // Oracle-verified facts about this archive:
        let intro = pff.lookup("introl.wav").expect("INTROL.WAV present");
        assert_eq!(intro.size, 0x30782);
        // offsets are contiguous when sorted (size == next offset - offset)
        let mut offs: Vec<_> = pff.entries().iter().collect();
        offs.sort_by_key(|e| e.data_offset);
        for pair in offs.windows(2) {
            assert_eq!(pair[0].size, pair[1].data_offset - pair[0].data_offset,
                "gap/overlap after {}", pair[0].name);
        }
        // MP01 mission terrain trio extracts; large files are LZP1-compressed
        // (see docs/specs/compression-spec.md), small files like MP01_PAL.PCX raw
        for name in ["mp01_c.pcx", "mp01_d.pcx", "mp01_m.pcx"] {
            let bytes = pff.extract(name).unwrap().expect(name);
            assert_eq!(&bytes[0..4], b"LZP1", "{name} compressed magic");
            assert_eq!(bytes.len() as u32, pff.lookup(name).unwrap().size);
        }
        let pal = pff.extract("mp01_pal.pcx").unwrap().expect("mp01_pal.pcx");
        assert_eq!(pal[0], 0x0A, "raw-stored PCX manufacturer byte");
        // MP01.MIS is plaintext with the lineage header a few lines in
        let mis = pff.extract("mp01.mis").unwrap().expect("mp01.mis");
        assert!(mis.starts_with(b";vC3"));
        assert!(mis.windows(b";File format: Comanche III".len())
            .any(|w| w == b";File format: Comanche III"));
    }
}
