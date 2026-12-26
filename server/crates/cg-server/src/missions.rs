//! `MissionStore`: custom missions kept as `MissionDocument` JSON under
//! `<data>/missions/<id>/`, materialized to loose bundle files
//! (`<STEM>.MIS` / `.POS` / `.INF` / `.JIM` / `.ORD`) on save for immediate
//! hosting.
//!
//! RETAIL WRITE PROTECTION (hard invariant): this store is the ONLY
//! mutable mission container, and every filesystem path it builds is
//! `dir.join(<StoreId>)`. `StoreId` can only be constructed from a
//! slug-safe `[a-z0-9_-]` string, so the `retail:<stem>` and `custom:<id>`
//! wire prefixes are *unrepresentable* here — there is no way to express
//! "write to a retail mission" at this API. Retail documents live only in
//! the `AssetVault`, which opens `Cgold.pff`/`Resource.pff` read-only.

use cg_mission_edit::MissionDocument;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A validated mission-store key: non-empty, `[a-z0-9_-]` only. Colons,
/// slashes, and dots are rejected at construction, so a `StoreId` can never
/// name a `retail:` ref or escape the store directory.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StoreId(String);

impl StoreId {
    pub fn new(candidate: &str) -> Option<StoreId> {
        let ok = !candidate.is_empty()
            && candidate.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
            });
        ok.then(|| StoreId(candidate.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for StoreId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MissionInfo {
    /// Store id (URL-safe slug, e.g. `cust01` or `cust01-2`).
    pub id: String,
    pub stem: String,
    pub title: String,
    pub placements: usize,
    /// 0 = co-op, 1 = melee.
    pub mission_type: i32,
    /// `true` once loose bundle files exist on disk (after `save`).
    pub saved: bool,
}

pub struct MissionStore {
    dir: PathBuf,
    /// id → editable document (persisted as `mission.json`).
    docs: BTreeMap<StoreId, MissionDocument>,
    /// ids that have been materialized to loose bundle files.
    saved: std::collections::BTreeSet<StoreId>,
}

/// Storage ceilings for the custom mission store. These are far beyond
/// normal community use but prevent an authenticated client or automation
/// from turning the editor into an unbounded disk/memory sink.
const MAX_MISSION_COUNT: usize = 256;
const MAX_MISSION_DOC_BYTES: usize = 4 * 1024 * 1024;
const MAX_MISSION_STORE_JSON_BYTES: usize = 128 * 1024 * 1024;

fn invalid_input(message: impl Into<String>) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, message.into())
}

fn validate_doc_for_store(doc: &MissionDocument) -> std::io::Result<usize> {
    cg_mission_edit::validate_document_bounds(doc).map_err(|error| invalid_input(error.to_string()))?;
    let serialized = serde_json::to_vec(doc)
        .map_err(|error| invalid_input(format!("mission document cannot serialize: {error}")))?;
    if serialized.len() > MAX_MISSION_DOC_BYTES {
        return Err(invalid_input(format!(
            "mission document is {} bytes (limit {MAX_MISSION_DOC_BYTES})",
            serialized.len()
        )));
    }
    Ok(serialized.len())
}

fn slugify(stem: &str) -> String {
    let slug: String = stem
        .to_ascii_lowercase()
        .bytes()
        .map(|byte| if byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-' { byte as char } else { '-' })
        .collect();
    if slug.len() >= 4 { slug } else { format!("{slug:->4}") }
}

impl MissionStore {
    /// Open (or create) `<data>/missions`, loading every `mission.json`.
    pub fn load(dir: &Path) -> std::io::Result<MissionStore> {
        std::fs::create_dir_all(dir)?;
        let mut docs = BTreeMap::new();
        let mut saved = std::collections::BTreeSet::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            // A dir whose name isn't a valid StoreId is foreign to the
            // store — never loaded, never written back.
            let Some(store_id) = StoreId::new(&name) else { continue };
            let json_path = entry.path().join("mission.json");
            if let Ok(text) = std::fs::read_to_string(&json_path) {
                if let Ok(doc) = serde_json::from_str::<MissionDocument>(&text) {
                    docs.insert(store_id.clone(), doc);
                }
            }
            let has_bundle = std::fs::read_dir(entry.path())?
                .filter_map(Result::ok)
                .any(|dir_entry| dir_entry.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".mis"));
            if has_bundle {
                saved.insert(store_id);
            }
        }
        Ok(MissionStore { dir: dir.to_path_buf(), docs, saved })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn list(&self) -> Vec<MissionInfo> {
        self.docs
            .iter()
            .map(|(store_id, doc)| MissionInfo {
                id: store_id.to_string(),
                stem: doc.stem.clone(),
                title: doc.title.clone(),
                placements: doc.placements.len(),
                mission_type: doc.header.mission_type,
                saved: self.saved.contains(store_id),
            })
            .collect()
    }

    pub fn get(&self, store_id: &StoreId) -> Option<&MissionDocument> {
        self.docs.get(store_id)
    }

    pub fn contains(&self, store_id: &StoreId) -> bool {
        self.docs.contains_key(store_id)
    }

    fn stored_json_bytes_excluding(&self, replacing: Option<&StoreId>) -> usize {
        self.docs
            .iter()
            .filter(|(store_id, _)| Some(*store_id) != replacing)
            .map(|(_, doc)| serde_json::to_vec(doc).map_or(0, |bytes| bytes.len()))
            .sum()
    }

    fn check_store_capacity(
        &self,
        replacing: Option<&StoreId>,
        doc_bytes: usize,
    ) -> std::io::Result<()> {
        let total = self.stored_json_bytes_excluding(replacing) + doc_bytes;
        if total > MAX_MISSION_STORE_JSON_BYTES {
            return Err(invalid_input(format!(
                "custom mission store would use {total} bytes of JSON (limit {MAX_MISSION_STORE_JSON_BYTES})"
            )));
        }
        Ok(())
    }

    /// Insert a document; returns the assigned unique id.
    pub fn insert(&mut self, doc: MissionDocument) -> std::io::Result<StoreId> {
        let doc_bytes = validate_doc_for_store(&doc)?;
        if self.docs.len() >= MAX_MISSION_COUNT {
            return Err(invalid_input(format!(
                "custom mission count limit {MAX_MISSION_COUNT} reached"
            )));
        }
        self.check_store_capacity(None, doc_bytes)?;
        let base = slugify(&doc.stem);
        let mut candidate = base.clone();
        let mut suffix = 2u32;
        while self.docs.contains_key(&StoreId(candidate.clone())) {
            candidate = format!("{base}-{suffix}");
            suffix += 1;
        }
        // slugify output is slug-safe by construction.
        let store_id = StoreId(candidate);
        self.persist_doc(&store_id, &doc)?;
        self.docs.insert(store_id.clone(), doc);
        Ok(store_id)
    }

    /// Replace a document (id stays; stem may change — the directory name
    /// remains the id so URLs stay stable).
    pub fn put(&mut self, store_id: &StoreId, doc: MissionDocument) -> std::io::Result<()> {
        let doc_bytes = validate_doc_for_store(&doc)?;
        self.check_store_capacity(Some(store_id), doc_bytes)?;
        self.persist_doc(store_id, &doc)?;
        self.docs.insert(store_id.clone(), doc);
        Ok(())
    }

    pub fn remove(&mut self, store_id: &StoreId) -> bool {
        if self.docs.remove(store_id).is_none() {
            return false;
        }
        self.saved.remove(store_id);
        let _ = std::fs::remove_dir_all(self.dir.join(store_id.as_str()));
        true
    }

    /// Persist `mission.json` plus the loose mission bundle files
    /// (`<STEM>.MIS`, `.POS`, …) into `<data>/missions/<id>/`.
    pub fn save(&mut self, store_id: &StoreId) -> Result<Vec<String>, String> {
        let doc = self.docs.get(store_id).ok_or_else(|| format!("mission {store_id} not found"))?;
        let dir = self.dir.join(store_id.as_str());
        let written = cg_mission_edit::export_dir(doc, &dir).map_err(|error| error.to_string())?;
        self.persist_doc(store_id, doc).map_err(|error| error.to_string())?;
        self.saved.insert(store_id.clone());
        Ok(written
            .iter()
            .map(|path| path.file_name().unwrap_or_default().to_string_lossy().to_string())
            .collect())
    }

    /// Directory of loose bundle files for download/hosting, if saved.
    pub fn bundle_dir(&self, store_id: &StoreId) -> Option<PathBuf> {
        self.saved.contains(store_id).then(|| self.dir.join(store_id.as_str()))
    }

    fn persist_doc(&self, store_id: &StoreId, doc: &MissionDocument) -> std::io::Result<()> {
        validate_doc_for_store(doc)?;
        let dir = self.dir.join(store_id.as_str());
        std::fs::create_dir_all(&dir)?;
        std::fs::write(
            dir.join("mission.json"),
            serde_json::to_vec_pretty(doc).unwrap_or_default(),
        )
    }
}
