//! Credential and integrity helpers: hashing, random tokens, and
//! constant-time comparison.

use sha2::Digest;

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
