//! Asset vault: the two retail archives (`Cgold.pff`, `Resource.pff`) held
//! open behind a mutex so HTTP handlers, the validator, and the mission
//! loader can extract on demand. The vault also builds the shared
//! `AssetCatalog` at startup.
//!
//! RETAIL WRITE PROTECTION (hard invariant): both archives are opened
//! with `.read(true)` and nothing else — this type exposes no write
//! access to the retail files at all. The only write to an archive-named
//! file anywhere in the server is the one-shot `setup_assets` upload,
//! which uses `create_new` and refuses to overwrite. Mission edits land
//! exclusively in the `MissionStore` under `<data>/missions/`.

use cg_asset::vfs::AssetSource;
use cg_asset::{Pff, PffError};
use cg_mission_edit::{AssetCatalog, NamedAssets};
use std::fs::File;
use std::path::{Path, PathBuf};

/// Open handles on the retail archives plus their member-name tables.
pub struct AssetVault {
    pub dir: PathBuf,
    cgold: Option<Pff<File>>,
    resource: Option<Pff<File>>,
    cgold_names: Vec<String>,
    resource_names: Vec<String>,
}

fn open_pff(path: &Path) -> Option<(Pff<File>, Vec<String>)> {
    // Explicit read-only handle — the vault never writes retail bytes.
    let file = std::fs::OpenOptions::new().read(true).open(path).ok()?;
    let pff = Pff::open(file).ok()?;
    let names = pff.entries().iter().map(|entry| entry.name.clone()).collect();
    Some((pff, names))
}

impl AssetVault {
    /// Open both archives from `dir`. Returns `Err` when either file is
    /// missing or fails the `PFF2` header check — the caller treats that as
    /// "setup mode" rather than a hard failure.
    pub fn open_dir(dir: &Path) -> Result<AssetVault, String> {
        let cgold = open_pff(&dir.join("Cgold.pff"))
            .ok_or_else(|| format!("{}: missing or invalid Cgold.pff", dir.display()))?;
        let resource = open_pff(&dir.join("Resource.pff"))
            .ok_or_else(|| format!("{}: missing or invalid Resource.pff", dir.display()))?;
        Ok(AssetVault {
            dir: dir.to_path_buf(),
            cgold: Some(cgold.0),
            resource: Some(resource.0),
            cgold_names: cgold.1,
            resource_names: resource.1,
        })
    }

    /// Run `f` with mutable named-asset views of both archives. Used for
    /// catalog construction and full mission-bundle loads.
    pub fn with_named<T>(
        &mut self,
        func: impl FnOnce(Option<&mut NamedAssets<'_>>, Option<&mut NamedAssets<'_>>) -> T,
    ) -> T {
        // Borrow the two fields disjointly.
        let cgold = &mut self.cgold;
        let resource = &mut self.resource;
        let cgold_names = &self.cgold_names;
        let resource_names = &self.resource_names;
        let mut cgold_named = cgold
            .as_mut()
            .map(|pff| NamedAssets::new(cgold_names.clone(), pff));
        let mut resource_named = resource
            .as_mut()
            .map(|pff| NamedAssets::new(resource_names.clone(), pff));
        func(cgold_named.as_mut(), resource_named.as_mut())
    }

    /// Extract one member by name — resource archive first (canonical),
    /// then cgold (overrides are already first-match inside each archive).
    pub fn extract(&mut self, name: &str) -> Result<Option<Vec<u8>>, PffError> {
        if let Some(pff) = self.resource.as_mut() {
            if let Some(bytes) = pff.extract(name)? {
                return Ok(Some(bytes));
            }
        }
        if let Some(pff) = self.cgold.as_mut() {
            if let Some(bytes) = pff.extract(name)? {
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }

    /// Member-name existence check across both archives.
    pub fn exists(&mut self, name: &str) -> bool {
        let lower_name = name.to_ascii_lowercase();
        self.resource_names
            .iter()
            .chain(self.cgold_names.iter())
            .any(|entry_name| entry_name.to_ascii_lowercase() == lower_name)
    }

    /// Build the shared catalog from the mounted archives.
    pub fn build_catalog(&mut self) -> AssetCatalog {
        self.with_named(|cg, res| AssetCatalog::from_archives(cg, res))
    }

    /// Load a full retail mission bundle into a `MissionDocument`.
    /// `stem` is a catalog mission stem such as `C1M1` or `MP01`.
    pub fn load_mission_doc(&mut self, stem: &str) -> Result<cg_mission_edit::MissionDocument, String> {
        let stem = stem.to_ascii_uppercase();
        let extract_member = |vault: &mut AssetVault, name: &str| vault.extract(name).ok().flatten();
        let mis_bytes = extract_member(self, &format!("{stem}.MIS"))
            .ok_or_else(|| format!("{stem}.MIS not present in the retail archives"))?;
        let text = cg_mission::decode_oracle_text_bytes(&mis_bytes);
        let mission = cg_mission::parse(&text).map_err(|err| err.to_string())?;
        let pos_bytes = extract_member(self, &format!("{stem}.POS")).unwrap_or_default();
        let pos_items = cg_mission::pos::parse(&pos_bytes).map_err(|err| err.to_string())?;
        let inf_doc = extract_member(self, &format!("{stem}.INF"))
            .map(|raw_bytes| cg_mission::inf::parse_inf(&cg_mission::decode_oracle_text_bytes(&raw_bytes)));
        let jim_doc = extract_member(self, &format!("{stem}.JIM"))
            .and_then(|raw_bytes| cg_mission::jim::parse_jim(&raw_bytes).ok());
        let ord_doc = extract_member(self, &format!("{stem}.ORD"))
            .and_then(|raw_bytes| cg_mission::ord::parse_ord_bytes(&raw_bytes).ok());
        Ok(cg_mission_edit::MissionDocument::from_parts(
            &stem,
            &mission,
            &pos_items,
            inf_doc.as_ref(),
            jim_doc.as_ref(),
            ord_doc.as_ref(),
        ))
    }

    /// A `NamedAssets` handle is required by `validate_mission`'s elevation
    /// probe; this adapter exposes the vault as an `AssetSource`.
    pub fn as_source(&mut self) -> VaultSource<'_> {
        VaultSource { vault: self }
    }

    /// Re-open both archives into a fresh owned pair — a
    /// `Box<dyn AssetSource + 'static>` for APIs whose signature carries an
    /// explicit `'static` trait-object bound.
    pub fn clone_source(&self) -> Option<Box<dyn AssetSource>> {
        let cgold = open_pff(&self.dir.join("Cgold.pff")).map(|(pff, _)| pff);
        let resource = open_pff(&self.dir.join("Resource.pff")).map(|(pff, _)| pff);
        Some(Box::new(OwnedVault { cgold, resource }))
    }
}

/// `AssetSource` view of the vault (resource-first extract order).
pub struct VaultSource<'a> {
    vault: &'a mut AssetVault,
}

impl AssetSource for VaultSource<'_> {
    fn extract(&mut self, name: &str) -> Result<Option<Vec<u8>>, PffError> {
        self.vault.extract(name)
    }
    fn exists(&mut self, name: &str) -> bool {
        self.vault.exists(name)
    }
}

/// Owned archive pair (`'static`) — same resource-first lookup order.
struct OwnedVault {
    cgold: Option<Pff<File>>,
    resource: Option<Pff<File>>,
}

impl AssetSource for OwnedVault {
    fn extract(&mut self, name: &str) -> Result<Option<Vec<u8>>, PffError> {
        if let Some(pff) = self.resource.as_mut() {
            if let Some(bytes) = pff.extract(name)? {
                return Ok(Some(bytes));
            }
        }
        if let Some(pff) = self.cgold.as_mut() {
            if let Some(bytes) = pff.extract(name)? {
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }
    fn exists(&mut self, name: &str) -> bool {
        self.resource.as_mut().map(|pff| pff.exists(name)).unwrap_or(false)
            || self.cgold.as_mut().map(|pff| pff.exists(name)).unwrap_or(false)
    }
}
