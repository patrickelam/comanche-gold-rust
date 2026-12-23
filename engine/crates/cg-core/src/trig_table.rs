//! The oracle sine table at `DAT_004531b0`: 512 signed-dword entries indexed
//! by `(angle >> 23)`, where a full circle is `2^32`. The cosine view is
//! exactly this table rotated by a quarter circle: `cos[i] == sin[(i + 128)
//! & 0x1ff]`.
//!
//! The entries carry the oracle's own generation noise. In particular the
//! positive peak is `0x7fffffff` while the negative peak is `-0x7ffffffe`
//! (`-2147483646`), not the mathematically saturating `-2147483648`. That
//! asymmetry is observable because force construction applies wrapping `neg`
//! before shifting. Canonical table storage and the interpolating lookup
//! live in `cg_mission::fixed_math`; this module keeps the cg-core call-site
//! names so sim and flight code do not depend on the mission crate's module
//! layout.

/// Oracle sine lookup for a full-circle angle. The shift itself constrains
/// the index to `0..512`; there is no interpolation.
#[inline]
pub fn oracle_sin(angle: u32) -> i32 {
    cg_mission::sin512_entry((angle >> 23) as usize)
}

/// Oracle cosine lookup: sine rotated forward by 128 of 512 entries.
#[inline]
pub fn oracle_cos(angle: u32) -> i32 {
    cg_mission::sin512_entry(((angle >> 23) as usize + 128) & 511)
}

/// Interpolated sine used by the oracle rotation-vector helpers at
/// `0045316a`. Most game code uses the truncating lookup above, but this
/// helper interpolates between adjacent table entries with the angle's low
/// 23 bits and the oracle's exact doubling/rounding recurrence.
#[inline]
pub fn oracle_sin_interpolated(angle: u32) -> i32 {
    cg_mission::trig_pair(angle).1
}

/// Interpolated cosine companion of `oracle_sin_interpolated`.
#[inline]
pub fn oracle_cos_interpolated(angle: u32) -> i32 {
    cg_mission::trig_pair(angle).0
}

#[cfg(test)]
mod tests {
    use super::{oracle_cos, oracle_sin, oracle_cos_interpolated, oracle_sin_interpolated};

    #[test]
    fn cardinal_entries_match_oracle_extraction() {
        assert_eq!(oracle_sin(0), 0);
        assert_eq!(oracle_sin(128 << 23), 2147483647);
        assert_eq!(oracle_sin(256 << 23), 0);
        assert_eq!(oracle_sin(384 << 23), -2147483646);
        assert_eq!(oracle_cos(0), 2147483647);
        assert_eq!(oracle_cos(128 << 23), 0);
        assert_eq!(oracle_cos(256 << 23), -2147483646);
        assert_eq!(oracle_cos(384 << 23), 0);
    }

    #[test]
    fn oracle_generation_noise_entries_are_preserved() {
        let pinned = [
            (227, 748223419),
            (238, 470516331),
            (251, 131685279),
            (310, -1321199780),
            (465, -1171076496),
            (479, -846091464),
            (483, -748223419),
            (494, -470516331),
            (507, -131685279),
        ];
        for (index, value) in pinned {
            assert_eq!(oracle_sin((index as u32) << 23), value, "index {index}");
        }
    }

    #[test]
    fn cosine_is_quarter_circle_rotation_for_every_sector() {
        for sector in 0..512u32 {
            let angle = sector << 23;
            assert_eq!(oracle_cos(angle), oracle_sin(angle.wrapping_add(0x4000_0000)));
        }
    }

    #[test]
    fn interpolated_lookups_match_rotation_trig_pair() {
        for angle in [
            0u32,
            1,
            0x1234_5678,
            0x4000_0000,
            0x7fff_ffff,
            0x8000_0000,
            0xffff_ffff,
        ] {
            let (cos, sin) = cg_mission::trig_pair(angle);
            assert_eq!(oracle_sin_interpolated(angle), sin, "sin {angle:#x}");
            assert_eq!(oracle_cos_interpolated(angle), cos, "cos {angle:#x}");
        }
    }
}
