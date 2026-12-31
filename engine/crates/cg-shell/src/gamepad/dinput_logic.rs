//! Pure logic of the DirectInput backend, split out so host test builds
//! can exercise it — the backend itself only compiles for the Windows 7
//! target, but none of these functions touch the operating system.

/// Direction bits of one POV hat as [up, down, left, right]. DirectInput
/// reports hundredths of degrees clockwise with zero at up; a diagonal
/// activates both adjacent directions, matching how SDL exposes hat
/// bitmasks. Values outside the valid angle range mean centered.
pub(crate) fn pov_directions(centidegrees: u32) -> [bool; 4] {
    if centidegrees >= 36000 {
        return [false; 4];
    }
    let near = |cardinal: u32| {
        let diff = centidegrees.abs_diff(cardinal);
        let circular = diff.min(36000 - diff);
        circular <= 4500
    };
    [near(0), near(18000), near(27000), near(9000)]
}

/// Normalize a raw axis reading into −1..1 across the logical range the
/// device reports. A degenerate range is treated as unit span so the
/// result is the clamped extreme rather than a division by zero.
pub(crate) fn normalize_axis(value: i32, min: i32, max: i32) -> f32 {
    let span = (max - min).max(1) as f64;
    (((value - min) as f64 / span) * 2.0 - 1.0).clamp(-1.0, 1.0) as f32
}

/// `vid_XXXX`/`pid_XXXX` pair parsed out of the HID device path, for probe
/// display. The path looks like `\\?\hid#vid_045e&pid_028e#...`.
pub(crate) fn vid_pid_of(path: &str) -> Option<(u16, u16)> {
    let lower = path.to_ascii_lowercase();
    let hex_at = |marker: &str| {
        let start = lower.find(marker)? + marker.len();
        u16::from_str_radix(lower.get(start..start + 4)?, 16).ok()
    };
    Some((hex_at("vid_")?, hex_at("pid_")?))
}

/// XInput controllers enumerate through DirectInput as well; their HID
/// device path contains the `IG_` marker of the XInput HID translation
/// layer. Those devices must stay with the XInput backend, so they are
/// filtered out here — the same check SDL uses.
pub(crate) fn is_xinput_path(path: &str) -> bool {
    path.to_ascii_lowercase().contains("ig_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pov_cardinals_activate_single_directions() {
        // Order is [up, down, left, right].
        assert_eq!(pov_directions(0), [true, false, false, false]);
        assert_eq!(pov_directions(9000), [false, false, false, true]);
        assert_eq!(pov_directions(18000), [false, true, false, false]);
        assert_eq!(pov_directions(27000), [false, false, true, false]);
    }

    #[test]
    fn pov_diagonals_activate_both_adjacent_directions() {
        assert_eq!(pov_directions(4500), [true, false, false, true]);
        assert_eq!(pov_directions(13500), [false, true, false, true]);
        assert_eq!(pov_directions(22500), [false, true, true, false]);
        assert_eq!(pov_directions(31500), [true, false, true, false]);
    }

    #[test]
    fn pov_centered_and_invalid_values_are_inactive() {
        // DirectInput reports the centered hat as 0xFFFFFFFF.
        assert_eq!(pov_directions(u32::MAX), [false; 4]);
        assert_eq!(pov_directions(36000), [false; 4]);
    }

    #[test]
    fn pov_directions_resolve_to_the_nearest_cardinal_past_the_diagonal() {
        // Each cardinal claims a ±45° arc inclusive, so exactly on the
        // diagonal both adjacent directions are active; one tick past it,
        // only the nearer cardinal holds.
        assert_eq!(pov_directions(4400), [true, false, false, false]);
        assert_eq!(pov_directions(4600), [false, false, false, true]);
    }

    #[test]
    fn normalize_axis_maps_range_endpoints_and_center() {
        assert_eq!(normalize_axis(0, 0, 65535), -1.0);
        assert_eq!(normalize_axis(65535, 0, 65535), 1.0);
        let center = normalize_axis(32767, 0, 65535);
        assert!(center.abs() < 0.001, "center {center} should sit near zero");
    }

    #[test]
    fn normalize_axis_handles_signed_ranges_and_clamps() {
        assert_eq!(normalize_axis(-32768, -32768, 32767), -1.0);
        assert_eq!(normalize_axis(32767, -32768, 32767), 1.0);
        let center = normalize_axis(0, -32768, 32767);
        assert!(center.abs() < 0.001, "center {center} should sit near zero");
        // Readings outside the declared range clamp instead of wrapping.
        assert_eq!(normalize_axis(i32::MAX, 0, 65535), 1.0);
        assert_eq!(normalize_axis(i32::MIN, 0, 65535), -1.0);
    }

    #[test]
    fn normalize_axis_survives_degenerate_ranges() {
        let value = normalize_axis(5, 5, 5);
        assert!(value.is_finite());
    }

    #[test]
    fn vid_pid_parses_hid_device_paths() {
        let path = r"\\?\hid#vid_045e&pid_028e#7&2b1c3f4a&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        assert_eq!(vid_pid_of(path), Some((0x045e, 0x028e)));
        // Case is normalized: uppercase paths parse identically.
        assert_eq!(vid_pid_of(&path.to_uppercase()), Some((0x045e, 0x028e)));
    }

    #[test]
    fn vid_pid_rejects_paths_without_both_markers() {
        assert_eq!(vid_pid_of(""), None);
        assert_eq!(vid_pid_of(r"\\?\hid#vid_045e#something"), None);
        // A truncated hex field must not panic on the slice indexing.
        assert_eq!(vid_pid_of("vid_04"), None);
    }

    #[test]
    fn xinput_paths_are_detected_case_insensitively() {
        let xinput = r"\\?\hid#vid_045e&pid_028e&ig_00#7&2b1c3f4a&0&0000#";
        assert!(is_xinput_path(xinput));
        assert!(is_xinput_path(&xinput.to_uppercase()));
        let sidewinder = r"\\?\hid#vid_045e&pid_001b#6&1a2b3c4d&0&0000#";
        assert!(!is_xinput_path(sidewinder));
    }
}
