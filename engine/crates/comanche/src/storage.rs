//! Virtual file primitives for mutable host state (config, pilot roster,
//! career, preferences).
//!
//! On native targets every function is a thin `std::fs` passthrough and the
//! paths behave exactly as they always have. On wasm32 there is no host
//! filesystem at all: the module keeps a boot-seeded in-memory mirror keyed
//! by path string, so engine code reads and writes synchronously exactly as
//! it does on desktop. Writes additionally fire a registered writeback hook
//! - supplied by the browser crate, which owns the IndexedDB transaction -
//! so persistence reaches durable storage without the engine ever confronting
//! the asynchronous reality underneath.

use std::io;
use std::path::Path;

#[cfg(target_arch = "wasm32")]
mod imp {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::io;
    use std::path::Path;

    thread_local! {
        static MIRROR: RefCell<HashMap<String, Vec<u8>>> = RefCell::new(HashMap::new());
        static WRITEBACK: RefCell<Option<Box<dyn Fn(&str, &[u8])>>> = const { RefCell::new(None) };
    }

    fn key(path: &Path) -> String {
        // Keys must be stable across every spelling of the same file:
        // `game_dir.join(name)` yields "./NAME" with the browser boot's
        // inert root, while other callers may pass the bare relative path.
        let raw = path.to_string_lossy().replace('\\', "/");
        raw.trim_start_matches("./").to_string()
    }

    fn not_found(path: &Path) -> io::Error {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is not present in the browser state mirror", key(path)),
        )
    }

    pub fn seed(entries: Vec<(String, Vec<u8>)>) {
        MIRROR.with(|mirror| {
            let mut mirror = mirror.borrow_mut();
            for (name, bytes) in entries {
                let normalized = name.replace('\\', "/");
                mirror.insert(normalized.trim_start_matches("./").to_string(), bytes);
            }
        });
    }

    pub fn set_writeback(hook: Box<dyn Fn(&str, &[u8])>) {
        WRITEBACK.with(|slot| *slot.borrow_mut() = Some(hook));
    }

    pub fn read(path: &Path) -> io::Result<Vec<u8>> {
        MIRROR.with(|mirror| mirror.borrow().get(&key(path)).cloned())
            .ok_or_else(|| not_found(path))
    }

    pub fn read_to_string(path: &Path) -> io::Result<String> {
        let bytes = read(path)?;
        String::from_utf8(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
        let key = key(path);
        MIRROR.with(|mirror| mirror.borrow_mut().insert(key.clone(), bytes.to_vec()));
        WRITEBACK.with(|slot| {
            if let Some(hook) = slot.borrow().as_ref() {
                hook(&key, bytes);
            }
        });
        Ok(())
    }

    pub fn is_file(path: &Path) -> bool {
        MIRROR.with(|mirror| mirror.borrow().contains_key(&key(path)))
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use std::io;
    use std::path::Path;

    pub fn read(path: &Path) -> io::Result<Vec<u8>> {
        std::fs::read(path)
    }

    pub fn read_to_string(path: &Path) -> io::Result<String> {
        std::fs::read_to_string(path)
    }

    pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
        std::fs::write(path, bytes)
    }

    pub fn is_file(path: &Path) -> bool {
        path.is_file()
    }
}

/// Bytes of one state file, or the filesystem's not-found/error exactly as
/// `std::fs::read` would report it.
pub(crate) fn read_file(path: &Path) -> io::Result<Vec<u8>> {
    imp::read(path)
}

pub(crate) fn read_file_to_string(path: &Path) -> io::Result<String> {
    imp::read_to_string(path)
}

/// Whole-file write mirroring `std::fs::write` semantics on native; on the
/// browser the mirror update is synchronous and the durable writeback rides
/// the registered hook.
pub(crate) fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    imp::write(path, bytes)
}

pub(crate) fn path_is_file(path: &Path) -> bool {
    imp::is_file(path)
}

/// Browser boot seeds the mirror from the persisted state the JS bootstrap
/// read out of IndexedDB. Must run before the menu frontend constructs,
/// because first paint already reads the pilot roster. Native-boot only in
/// name: on native targets this function does not exist because there is
/// nothing to seed.
#[cfg(target_arch = "wasm32")]
pub fn seed_mirror(entries: Vec<(String, Vec<u8>)>) {
    imp::seed(entries);
}

/// The browser crate registers its IndexedDB writeback here. Fire-and-forget
/// by design: persistence is opportunistic in the oracle's model, and the
/// mirror is always the synchronous source of truth in-session.
#[cfg(target_arch = "wasm32")]
pub fn set_writeback_hook(hook: Box<dyn Fn(&str, &[u8])>) {
    imp::set_writeback(hook);
}
