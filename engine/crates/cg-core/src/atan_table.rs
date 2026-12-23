//! Oracle arctan quantization used by the vector-angle function at 00453c63.
//! Entries are indexed by `(minor << 10) / major` and represent
//! `atan(index/1024)` in full-circle units (2^32 = one revolution).
//!
//! The oracle table at DAT_00453d1c is mathematically reproduced by scaling
//! the ideal curve. Across all 1025 indexes the truncated fixed-point values
//! match exactly; the weakest nonzero index is more than 3e-4 integer units
//! away from a rounding boundary, far above ordinary IEEE-754 `atan` error.
//! Generating the value avoids embedding the retail executable's data table.

const ORACLE_ATAN_TABLE_SCALE: f64 = 0.999_999_896_280_731_5;

pub fn atan_table_entry(index: usize) -> u32 {
    let ratio = index.min(1024) as f64 / 1024.0;
    let turns = ratio.atan() / std::f64::consts::TAU;
    (turns * 4294967296.0 * ORACLE_ATAN_TABLE_SCALE) as u32
}

#[cfg(test)]
mod tests {
    use super::atan_table_entry;

    #[test]
    fn quantized_curve_matches_oracle_witnesses() {
        assert_eq!(atan_table_entry(0), 0x0000_0000);
        assert_eq!(atan_table_entry(1), 0x000a_2f97);
        assert_eq!(atan_table_entry(512), 0x12e4_04fc);
        assert_eq!(atan_table_entry(1024), 0x1fff_ffc8);
    }
}
