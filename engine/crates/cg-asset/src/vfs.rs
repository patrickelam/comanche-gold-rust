//! Ordered asset resolution across loose files and mounted PFF archives.
//!
//! The oracle cascades file lookup across mounted archives with optional
//! loose-file override behavior. This VFS keeps that policy explicit: the
//! first layer containing a name wins, and every consumer sees only the
//! case-insensitive name-to-bytes operation.

use crate::pff::{Pff, PffError};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek};
#[cfg(test)]
use std::io::Cursor;
use std::path::{Path, PathBuf};

/// Object-safe combined reader for archive backing stores.
pub trait ReadSeek: Read + Seek {}
impl<T: Read + Seek + ?Sized> ReadSeek for T {}

/// The asset operation needed by mission, terrain, object, and menu loading.
pub trait AssetSource {
    fn extract(&mut self, name: &str) -> Result<Option<Vec<u8>>, PffError>;
    fn exists(&mut self, name: &str) -> bool;
}

impl<R: Read + Seek> AssetSource for Pff<R> {
    fn extract(&mut self, name: &str) -> Result<Option<Vec<u8>>, PffError> {
        Pff::extract(self, name)
    }

    fn exists(&mut self, name: &str) -> bool {
        self.lookup(name).is_some()
    }
}

enum Layer {
    Loose(PathBuf),
    Archive(Pff<Box<dyn ReadSeek>>),
    /// In-memory flat file set used for verified network mission bundles.
    /// Keys are uppercase ASCII because asset lookup is case-insensitive.
    Memory(HashMap<String, std::sync::Arc<Vec<u8>>>),
    /// Oracle user-mission override slot: one archive or loose directory
    /// mounted above the ordinary asset stack while user-mission selection
    /// is active. `FUN_004da9f0` closes the previous slot before
    /// `FUN_004da900` opens its replacement.
    UserLoose(PathBuf),
    UserArchive(Pff<Box<dyn ReadSeek>>),
}

/// Ordered mount stack. Earlier layers shadow later layers.
pub struct Vfs {
    layers: Vec<Layer>,
}

impl Vfs {
    pub fn new() -> Self {
        Self { layers: Vec::new() }
    }

    /// Append an archive at the lowest current priority. Call order is
    /// therefore fallback order: mount CGOLD before RESOURCE.
    pub fn mount_pff(&mut self, path: &Path) -> Result<(), PffError> {
        let file = File::open(path)?;
        let reader: Box<dyn ReadSeek> = Box::new(BufReader::new(file));
        self.layers.push(Layer::Archive(Pff::open(reader)?));
        Ok(())
    }

    /// Append a memory-backed archive at the lowest current priority, the
    /// in-memory counterpart of [`Vfs::mount_pff`]. Browser asset bootstrap
    /// uses this: the install archives arrive as bytes from IndexedDB or a
    /// fresh upload, and the archive reads them in place for the lifetime
    /// of the session.
    pub fn mount_pff_memory(&mut self, bytes: Vec<u8>) -> Result<(), PffError> {
        let reader: Box<dyn ReadSeek> = Box::new(std::io::Cursor::new(bytes));
        self.layers.push(Layer::Archive(Pff::open(reader)?));
        Ok(())
    }

    /// Append a flat in-memory file set at the lowest current priority, the
    /// in-memory counterpart of [`Vfs::mount_loose`]: files not packed into
    /// the uploaded archives (loose cinematics, demo recordings) remain
    /// reachable as the final fallback rather than shadowing archive content.
    pub fn mount_memory_files(&mut self, files: Vec<(String, Vec<u8>)>) {
        let files = files
            .into_iter()
            .map(|(name, bytes)| (name.to_ascii_uppercase(), std::sync::Arc::new(bytes)))
            .collect();
        self.layers.push(Layer::Memory(files));
    }

    /// Append a loose-file directory at the lowest current priority.
    pub fn mount_loose(&mut self, dir: PathBuf) {
        self.layers.push(Layer::Loose(dir));
    }

    /// Replace any prior loose mount of the same directory and put it above
    /// every existing layer. A verified network mission bundle is the exact
    /// byte set the lobby agreed to simulate, so its mission files must
    /// override possibly divergent local retail/user archives; files absent
    /// from the bundle still fall through to those archives.
    pub fn replace_loose(&mut self, dir: PathBuf) {
        self.layers.retain(|layer| match layer {
            Layer::Loose(existing) => existing != &dir,
            Layer::Archive(_) | Layer::Memory(_) | Layer::UserLoose(_) | Layer::UserArchive(_) => true,
        });
        self.layers.insert(0, Layer::Loose(dir));
    }

    /// Remove the oracle user-mission override slot, if present.
    pub fn clear_user_override(&mut self) {
        self.layers
            .retain(|layer| !matches!(layer, Layer::UserLoose(_) | Layer::UserArchive(_)));
    }

    /// Replace the user-mission override with one archive above every
    /// ordinary layer. Like the oracle `~USER` tail, the previous override
    /// is closed before the candidate archive is opened; a corrupt or
    /// unreadable candidate therefore leaves no stale user archive mounted.
    pub fn replace_user_pff_override(&mut self, path: &Path) -> Result<(), PffError> {
        self.clear_user_override();
        let file = File::open(path)?;
        let reader: Box<dyn ReadSeek> = Box::new(BufReader::new(file));
        let archive = Pff::open(reader)?;
        self.layers.insert(0, Layer::UserArchive(archive));
        Ok(())
    }

    /// Replace the user-mission override with one loose mission directory.
    /// This is the host counterpart of the oracle's `.MRF` archive slot for
    /// editor/exported missions kept as a directory of `STEM.*` files.
    pub fn replace_user_loose_override(&mut self, dir: PathBuf) {
        self.clear_user_override();
        self.layers.insert(0, Layer::UserLoose(dir));
    }

    /// Insert an archive above all existing layers. Used for primary-archive
    /// precedence repairs; the user-mission lifecycle uses the replaceable
    /// user slot above instead.
    pub fn mount_pff_override(&mut self, path: &Path) -> Result<(), PffError> {
        let file = File::open(path)?;
        let reader: Box<dyn ReadSeek> = Box::new(BufReader::new(file));
        self.layers.insert(0, Layer::Archive(Pff::open(reader)?));
        Ok(())
    }

    /// Insert a flat in-memory file set above all existing layers. Network
    /// mission bundles use this so epochs never need predictable temporary
    /// extraction directories for data that is already process memory.
    pub fn mount_memory_files_override(&mut self, files: Vec<(String, Vec<u8>)>) {
        let files = files
            .into_iter()
            .map(|(name, bytes)| (name.to_ascii_uppercase(), std::sync::Arc::new(bytes)))
            .collect();
        self.layers.insert(0, Layer::Memory(files));
    }

    /// Insert an in-memory archive above all existing layers. Primarily for
    /// tests, but useful for generated mission packages too.
    #[cfg(test)]
    fn mount_memory_override(&mut self, bytes: Vec<u8>) -> Result<(), PffError> {
        let reader: Box<dyn ReadSeek> = Box::new(Cursor::new(bytes));
        self.layers.insert(0, Layer::Archive(Pff::open(reader)?));
        Ok(())
    }

    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// Probe only the active user-mission override, not lower fallback
    /// layers. Frontend selection uses this to avoid launching an unrelated
    /// stock mission when a scanned user file disappears before activation.
    pub fn user_override_exists(&mut self, name: &str) -> bool {
        self.layers.iter_mut().any(|layer| match layer {
            Layer::UserArchive(pff) => pff.lookup(name).is_some(),
            Layer::UserLoose(dir) => loose_lookup(dir, name).is_some(),
            Layer::Archive(_) | Layer::Loose(_) | Layer::Memory(_) => false,
        })
    }
}

impl Default for Vfs {
    fn default() -> Self {
        Self::new()
    }
}

fn loose_lookup(dir: &Path, name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.contains('/') || name.contains('\\') {
        return None;
    }
    let direct = dir.join(name);
    if direct.is_file() {
        return Some(direct);
    }
    // DOS/Windows file lookup was case-insensitive. On case-sensitive hosts,
    // scan one directory level for a case-insensitive match.
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        if entry.file_type().map(|t| t.is_file()).unwrap_or(false)
            && entry.file_name().to_string_lossy().eq_ignore_ascii_case(name)
        {
            return Some(entry.path());
        }
    }
    None
}

fn read_loose(dir: &Path, name: &str) -> Result<Option<Vec<u8>>, PffError> {
    let Some(path) = loose_lookup(dir, name) else {
        return Ok(None);
    };
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(PffError::Io(e)),
    }
}

impl AssetSource for Vfs {
    fn extract(&mut self, name: &str) -> Result<Option<Vec<u8>>, PffError> {
        for layer in &mut self.layers {
            match layer {
                Layer::Archive(pff) | Layer::UserArchive(pff) => {
                    if let Some(bytes) = pff.extract(name)? {
                        return Ok(Some(bytes));
                    }
                }
                Layer::Loose(dir) | Layer::UserLoose(dir) => {
                    if let Some(bytes) = read_loose(dir, name)? {
                        return Ok(Some(bytes));
                    }
                }
                Layer::Memory(files) => {
                    if let Some(bytes) = files.get(&name.to_ascii_uppercase()) {
                        return Ok(Some(bytes.as_ref().clone()));
                    }
                }
            }
        }
        Ok(None)
    }

    fn exists(&mut self, name: &str) -> bool {
        self.layers.iter_mut().any(|layer| match layer {
            Layer::Archive(pff) | Layer::UserArchive(pff) => pff.lookup(name).is_some(),
            Layer::Loose(dir) | Layer::UserLoose(dir) => loose_lookup(dir, name).is_some(),
            Layer::Memory(files) => files.contains_key(&name.to_ascii_uppercase()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER_SIZE: u32 = 20;
    const ENTRY_SIZE: u32 = 32;
    const MAGIC: &[u8; 4] = b"PFF2";

    fn build_archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut data = vec![0u8; HEADER_SIZE as usize];
        let mut entries = Vec::new();
        let mut offset = HEADER_SIZE;
        for (name, bytes) in files {
            entries.push((*name, offset, bytes.len() as u32));
            offset += bytes.len() as u32;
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
        data[..4].copy_from_slice(&HEADER_SIZE.to_le_bytes());
        data[4..8].copy_from_slice(MAGIC);
        data[8..12].copy_from_slice(&(entries.len() as u32).to_le_bytes());
        data[12..16].copy_from_slice(&ENTRY_SIZE.to_le_bytes());
        data[16..20].copy_from_slice(&table_offset.to_le_bytes());
        data
    }

    fn temp_test_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "comanche-vfs-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn memory_files_override_archives_case_insensitively() {
        let archive = build_archive(&[("FOO.TXT", b"archive"), ("SHARED.TXT", b"shared")]);
        let mut vfs = Vfs::new();
        vfs.mount_memory_override(archive).unwrap();
        vfs.mount_memory_files_override(vec![("foo.txt".to_string(), b"memory".to_vec())]);
        assert_eq!(vfs.extract("FOO.TXT").unwrap().unwrap(), b"memory");
        assert_eq!(vfs.extract("shared.txt").unwrap().unwrap(), b"shared");
        assert!(vfs.exists("fOo.TxT"));
    }

    #[test]
    fn first_matching_layer_shadows_later_layers() {
        let low = build_archive(&[("FOO.TXT", b"archive")]);
        let high = build_archive(&[("FOO.TXT", b"override")]);
        let mut vfs = Vfs::new();
        vfs.mount_memory_override(low).unwrap();
        vfs.mount_memory_override(high).unwrap();
        assert_eq!(vfs.extract("foo.txt").unwrap().unwrap(), b"override");
    }

    #[test]
    fn falls_through_to_lower_archive() {
        let high = build_archive(&[("A.TXT", b"a")]);
        let low = build_archive(&[("B.TXT", b"b")]);
        let mut vfs = Vfs::new();
        vfs.mount_memory_override(low).unwrap();
        vfs.mount_memory_override(high).unwrap();
        assert_eq!(vfs.extract("b.txt").unwrap().unwrap(), b"b");
    }

    #[test]
    fn replace_loose_overrides_archives_without_accumulating_layers() {
        let dir = std::env::temp_dir().join(format!(
            "comanche-vfs-replace-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("FOO.TXT"), b"first").unwrap();
        let archive = build_archive(&[("FOO.TXT", b"archive"), ("SHARED.TXT", b"shared")]);
        let mut vfs = Vfs::new();
        vfs.mount_memory_override(archive).unwrap();
        let layers_before = vfs.layer_count();
        vfs.replace_loose(dir.clone());
        assert_eq!(vfs.extract("foo.txt").unwrap().unwrap(), b"first");
        assert_eq!(vfs.extract("shared.txt").unwrap().unwrap(), b"shared");
        fs::write(dir.join("FOO.TXT"), b"second").unwrap();
        vfs.replace_loose(dir.clone());
        assert_eq!(vfs.extract("foo.txt").unwrap().unwrap(), b"second");
        assert_eq!(vfs.layer_count(), layers_before + 1);
        let _ = fs::remove_file(dir.join("FOO.TXT"));
        let _ = fs::remove_dir(dir);
    }

    #[test]
    fn loose_layer_matches_case_insensitively() {
        let dir = std::env::temp_dir().join(format!(
            "comanche-vfs-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("MixedCase.Dat"), b"loose").unwrap();
        let mut vfs = Vfs::new();
        vfs.mount_loose(dir.clone());
        assert_eq!(vfs.extract("mixedcase.dat").unwrap().unwrap(), b"loose");
        let _ = fs::remove_file(dir.join("MixedCase.Dat"));
        let _ = fs::remove_dir(dir);
    }

    #[test]
    fn user_archive_replacement_shadows_base_without_accumulating_layers() {
        let dir = temp_test_dir("user-archive-replace");
        fs::create_dir_all(&dir).unwrap();
        let first = dir.join("first.mrf");
        let second = dir.join("second.pff");
        fs::write(&first, build_archive(&[("FOO.TXT", b"first")])).unwrap();
        fs::write(&second, build_archive(&[("FOO.TXT", b"second")])).unwrap();
        let mut vfs = Vfs::new();
        vfs.mount_memory_override(build_archive(&[("FOO.TXT", b"base"), ("SHARED.TXT", b"shared")]))
            .unwrap();
        let layers_before = vfs.layer_count();

        vfs.replace_user_pff_override(&first).unwrap();
        assert_eq!(vfs.extract("foo.txt").unwrap().unwrap(), b"first");
        assert!(vfs.user_override_exists("foo.txt"));
        vfs.replace_user_pff_override(&second).unwrap();
        assert_eq!(vfs.extract("foo.txt").unwrap().unwrap(), b"second");
        assert_eq!(vfs.extract("shared.txt").unwrap().unwrap(), b"shared");
        assert_eq!(vfs.layer_count(), layers_before + 1);
        vfs.clear_user_override();
        assert_eq!(vfs.extract("foo.txt").unwrap().unwrap(), b"base");
        assert!(!vfs.user_override_exists("foo.txt"));
        assert_eq!(vfs.layer_count(), layers_before);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_user_archive_replacement_clears_the_prior_override() {
        let dir = temp_test_dir("user-archive-failure");
        fs::create_dir_all(&dir).unwrap();
        let first = dir.join("first.mrf");
        let corrupt = dir.join("corrupt.mrf");
        fs::write(&first, build_archive(&[("FOO.TXT", b"user")])).unwrap();
        fs::write(&corrupt, b"not a pff archive").unwrap();
        let mut vfs = Vfs::new();
        vfs.mount_memory_override(build_archive(&[("FOO.TXT", b"base")])).unwrap();
        vfs.replace_user_pff_override(&first).unwrap();
        assert_eq!(vfs.extract("foo.txt").unwrap().unwrap(), b"user");

        assert!(vfs.replace_user_pff_override(&corrupt).is_err());
        assert!(!vfs.user_override_exists("foo.txt"));
        assert_eq!(vfs.extract("foo.txt").unwrap().unwrap(), b"base");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn user_loose_replacement_uses_one_override_slot() {
        let dir = temp_test_dir("user-loose-replace");
        let first = dir.join("first");
        let second = dir.join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        fs::write(first.join("FOO.TXT"), b"first").unwrap();
        fs::write(second.join("FOO.TXT"), b"second").unwrap();
        let mut vfs = Vfs::new();
        vfs.mount_memory_override(build_archive(&[("FOO.TXT", b"base")])).unwrap();
        let layers_before = vfs.layer_count();

        vfs.replace_user_loose_override(first);
        assert_eq!(vfs.extract("foo.txt").unwrap().unwrap(), b"first");
        vfs.replace_user_loose_override(second);
        assert_eq!(vfs.extract("foo.txt").unwrap().unwrap(), b"second");
        assert_eq!(vfs.layer_count(), layers_before + 1);
        let _ = fs::remove_dir_all(dir);
    }
}
