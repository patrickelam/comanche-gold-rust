//! Credential and integrity helpers: hashing, random tokens, and
//! constant-time comparison.

use sha2::Digest;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

/// SHA-256 digest, hex encoded.
pub fn sha256_hex(bytes: &[u8]) -> String {
    crate::hex::hex_encode(&sha2::Sha256::digest(bytes))
}

/// `num_bytes` random bytes, hex encoded (for session ids / token ids).
pub fn rand_hex(num_bytes: usize) -> String {
    let mut random_bytes = vec![0u8; num_bytes];
    rand::fill(random_bytes.as_mut_slice());
    crate::hex::hex_encode(&random_bytes)
}

/// Constant-time equality over byte slices.
pub fn ct_eq(left: &[u8], right: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    if left.len() != right.len() {
        // Compare left against itself to keep timing shape, then fail.
        let _ = left.ct_eq(left);
        return false;
    }
    left.ct_eq(right).into()
}

fn private_create_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

/// Best-effort tightening for an already-existing private file. Creation
/// mode is the primary control; this covers files created before hardening.
#[cfg(unix)]
fn tighten_file_permissions(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn tighten_file_permissions(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Create a data directory and, on Unix, prevent other local users from
/// reading credential hashes and audit metadata beneath it.
pub fn create_private_dir_all(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Atomically replace `path` with `contents`, using owner-only permissions
/// on Unix. The temporary path must be unique to the caller's write series.
pub fn write_private_atomic(
    path: &Path,
    tmp_path: &Path,
    contents: &[u8],
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        create_private_dir_all(parent)?;
    }
    let mut file = private_create_options().open(tmp_path)?;
    file.write_all(contents)?;
    file.sync_all().ok();
    drop(file);
    tighten_file_permissions(tmp_path)?;
    std::fs::rename(tmp_path, path)?;
    tighten_file_permissions(path)?;
    Ok(())
}

/// Open an append-only private log, tightening permissions when it already
/// existed. Callers decide whether IO failure is fatal; audit logging is not.
pub fn open_private_append(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    tighten_file_permissions(path)?;
    Ok(file)
}
