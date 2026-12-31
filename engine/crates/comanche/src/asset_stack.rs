use cg_asset::Vfs;
use std::collections::HashMap;
use std::path::Path;

/// Build the oracle-style asset stack: CGOLD first, RESOURCE and KDV as
/// fallback archives, with a nonstandard explicitly supplied archive inserted
/// as an override. Loose install files are the final fallback so cinematics
/// and other files not packed into the local PFF set remain reachable. The
/// positional archive argument now primarily selects the asset directory;
/// both retail archives are mounted when present so campaign missions in
/// RESOURCE.PFF can use shared assets from CGOLD.PFF.
/// The game/install directory for a positional archive argument: the
/// archive's parent directory. A bare archive filename is anchored to the
/// process working directory, matching normal OS path resolution.
/// This is also the directory the oracle persistence pair (`C3.SAV` /
/// `C3.NAM`) is read from and written to - the oracle writes next to the
/// game executable, and the host's install equivalent is the mounted asset
/// directory.
pub fn asset_dir(primary_path: &str) -> std::path::PathBuf {
    let primary = Path::new(primary_path);
    primary
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf()
}

pub fn build_vfs(primary_path: &str) -> Vfs {
    let primary = Path::new(primary_path);
    let dir = asset_dir(primary_path);
    let mut vfs = Vfs::new();
    let mut mounted_primary = false;
    for (archive_index, candidates) in [
        ["Cgold.pff", "CGOLD.PFF"],
        ["Resource.pff", "RESOURCE.PFF"],
        ["Kdv.pff", "KDV.PFF"],
    ]
    .iter()
    .enumerate()
    {
        let mut candidate_paths: Vec<_> = candidates
            .iter()
            .map(|archive_name| dir.join(archive_name))
            .collect();
        if archive_index == 2 {
            // The retail CD layout keeps KDV.PFF in the C3G CD directory
            // rather than beside the executable. Cover both a `cd/C3G`
            // child of the asset directory and a sibling `cd/C3G` layout
            // while preserving same-directory precedence.
            candidate_paths.extend(
                candidates
                    .iter()
                    .map(|archive_name| dir.join("cd").join("C3G").join(archive_name)),
            );
            if let Some(parent) = dir.parent() {
                candidate_paths.extend(
                    candidates
                        .iter()
                        .map(|archive_name| parent.join("cd").join("C3G").join(archive_name)),
                );
            }
        }
        if let Some(path) = candidate_paths.iter().find(|p| p.exists()) {
            if let Err(error) = vfs.mount_pff(path) {
                eprintln!("warning: could not mount {}: {error}", path.display());
            } else {
                mounted_primary |= path.eq_ignore_ascii_case_or_same(primary);
            }
        }
    }
    if !mounted_primary && primary.exists() {
        if let Err(error) = vfs.mount_pff_override(primary) {
            eprintln!("warning: could not mount {}: {error}", primary.display());
        }
    }
    vfs.mount_loose(dir);
    vfs
}

/// Browser counterpart of [`build_vfs`]: the install file set arrives as
/// bytes (uploaded once, then persisted in IndexedDB) rather than as a
/// filesystem directory. The mount cascade is identical - CGOLD first,
/// RESOURCE and KDV as fallbacks, everything not packed into those archives
/// as the final loose fallback. Returns the VFS plus the names of any
/// recognized archives that were missing, so the boot UI can complain about
/// an incomplete install before the menu fails cryptically deep in loading.
pub fn build_vfs_memory(files: Vec<(String, Vec<u8>)>) -> (Vfs, Vec<&'static str>) {
    let mut archives: HashMap<&str, Vec<u8>> = HashMap::new();
    let mut loose = Vec::new();
    for (name, bytes) in files {
        match name.to_ascii_lowercase().as_str() {
            "cgold.pff" => {
                archives.insert("cgold.pff", bytes);
            }
            "resource.pff" => {
                archives.insert("resource.pff", bytes);
            }
            "kdv.pff" => {
                archives.insert("kdv.pff", bytes);
            }
            _ => loose.push((name, bytes)),
        }
    }
    let mut vfs = Vfs::new();
    let mut missing = Vec::new();
    for (key, label) in [
        ("cgold.pff", "Cgold.pff"),
        ("resource.pff", "Resource.pff"),
        ("kdv.pff", "Kdv.pff"),
    ] {
        match archives.remove(key) {
            Some(bytes) => {
                if let Err(error) = vfs.mount_pff_memory(bytes) {
                    eprintln!("warning: could not mount {label}: {error}");
                    missing.push(label);
                }
            }
            None => missing.push(label),
        }
    }
    vfs.mount_memory_files(loose);
    (vfs, missing)
}

trait PathSameExt {
    fn eq_ignore_ascii_case_or_same(&self, other: &Path) -> bool;
}

impl PathSameExt for Path {
    fn eq_ignore_ascii_case_or_same(&self, other: &Path) -> bool {
        self == other
            || self
                .to_str()
                .zip(other.to_str())
                .is_some_and(|(this, other)| this.eq_ignore_ascii_case(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cg_asset::AssetSource;

    #[test]
    fn archive_parent_directory_is_preserved() {
        assert_eq!(
            asset_dir("install/Cgold.pff"),
            std::path::PathBuf::from("install")
        );
    }

    #[test]
    fn bare_positional_archive_uses_the_working_directory() {
        assert_eq!(asset_dir("Cgold.pff"), std::path::PathBuf::from("."));
    }

    fn build_archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        const HEADER_SIZE: u32 = 20;
        const ENTRY_SIZE: u32 = 32;
        let mut data = vec![0u8; HEADER_SIZE as usize];
        let mut entries = Vec::new();
        let mut offset = HEADER_SIZE;
        for (archive_name, file_bytes) in files {
            entries.push((archive_name, offset, file_bytes.len() as u32));
            offset += file_bytes.len() as u32;
            data.extend_from_slice(file_bytes);
        }
        let table_offset = data.len() as u32;
        for (name, data_offset, size) in &entries {
            let mut entry = [0u8; ENTRY_SIZE as usize];
            entry[4..8].copy_from_slice(&data_offset.to_le_bytes());
            entry[8..12].copy_from_slice(&size.to_le_bytes());
            let name_bytes = name.as_bytes();
            entry[16..16 + name_bytes.len()].copy_from_slice(name_bytes);
            data.extend_from_slice(&entry);
        }
        data[..4].copy_from_slice(&HEADER_SIZE.to_le_bytes());
        data[4..8].copy_from_slice(b"PFF2");
        data[8..12].copy_from_slice(&(entries.len() as u32).to_le_bytes());
        data[12..16].copy_from_slice(&ENTRY_SIZE.to_le_bytes());
        data[16..20].copy_from_slice(&table_offset.to_le_bytes());
        data
    }

    #[test]
    fn kdv_archive_is_found_in_cd_sibling_layout() {
        let root = std::env::temp_dir().join(format!(
            "comanche-asset-stack-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let install = root.join("install");
        let cd = root.join("cd").join("C3G");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(&cd).unwrap();
        std::fs::write(
            cd.join("KDV.PFF"),
            build_archive(&[("H_TEST.KDV", b"cd-video")]),
        )
        .unwrap();

        let primary = install.join("CGOLD.PFF");
        let mut vfs = build_vfs(primary.to_str().unwrap());
        assert_eq!(
            vfs.extract("h_test.kdv").unwrap().as_deref(),
            Some(b"cd-video".as_slice())
        );

        let _ = std::fs::remove_file(cd.join("KDV.PFF"));
        let _ = std::fs::remove_dir_all(root);
    }
}
