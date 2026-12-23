//! Canonical indexed framebuffer/depth capture analysis.

use std::collections::{BTreeMap, VecDeque};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PixelMismatch {
    pub x: usize,
    pub y: usize,
    pub left: u8,
    pub right: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bounds {
    pub x0: usize,
    pub y0: usize,
    pub x1: usize,
    pub y1: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowBand {
    pub y0: usize,
    pub y1: usize,
    pub mismatches: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectedRegion {
    pub pixels: usize,
    pub bounds: Bounds,
}

#[derive(Debug, Clone)]
pub struct FramebufferComparison {
    pub same_geometry: bool,
    pub compared_width: usize,
    pub compared_height: usize,
    pub compared_pixels: usize,
    pub mismatch_count: usize,
    pub match_count: usize,
    pub mismatch_percent: f64,
    pub first_mismatches: Vec<PixelMismatch>,
    pub bounding_box: Option<Bounds>,
    pub row_bands: Vec<RowBand>,
    pub largest_connected_regions: Vec<ConnectedRegion>,
    pub connected_region_count: usize,
}

/// Compare indexed pixels before palette expansion over the overlapping
/// viewport, matching the canonical framebuffer-validation semantics.
pub fn compare_indexed_framebuffers(
    left: &[u8],
    right: &[u8],
    left_width: usize,
    left_height: usize,
    right_width: usize,
    right_height: usize,
) -> Result<FramebufferComparison, String> {
    if left.len() < left_width * left_height {
        return Err("left framebuffer is shorter than its geometry".to_string());
    }
    if right.len() < right_width * right_height {
        return Err("right framebuffer is shorter than its geometry".to_string());
    }
    let width = left_width.min(right_width);
    let height = left_height.min(right_height);
    let compared = width * height;
    let mut mismatch_count = 0usize;
    let mut first = Vec::new();
    let mut row_counts = vec![0usize; height];
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut mask = vec![0u8; compared];

    for y in 0..height {
        for x in 0..width {
            let av = left[y * left_width + x];
            let bv = right[y * right_width + x];
            if av == bv {
                continue;
            }
            mismatch_count += 1;
            row_counts[y] += 1;
            mask[y * width + x] = 1;
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
            if first.len() < 16 {
                first.push(PixelMismatch {
                    x,
                    y,
                    left: av,
                    right: bv,
                });
            }
        }
    }

    let band_count = 16usize;
    let mut row_bands = Vec::new();
    for band in 0..band_count {
        let y0 = band * height / band_count;
        let y1 = (band + 1) * height / band_count;
        row_bands.push(RowBand {
            y0,
            y1: if y1 == 0 { y0 } else { y0.max(y1 - 1) },
            mismatches: row_counts[y0..y1.min(height)].iter().sum(),
        });
    }

    let mut visited = vec![0u8; compared];
    let mut components = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let start = y * width + x;
            if mask[start] == 0 || visited[start] != 0 {
                continue;
            }
            let mut queue = VecDeque::from([(x, y)]);
            visited[start] = 1;
            let mut count = 0usize;
            let mut cx0 = x;
            let mut cx1 = x;
            let mut cy0 = y;
            let mut cy1 = y;
            while let Some((qx, qy)) = queue.pop_front() {
                count += 1;
                cx0 = cx0.min(qx);
                cx1 = cx1.max(qx);
                cy0 = cy0.min(qy);
                cy1 = cy1.max(qy);
                for (nx, ny) in [
                    (qx.wrapping_sub(1), qy),
                    (qx + 1, qy),
                    (qx, qy.wrapping_sub(1)),
                    (qx, qy + 1),
                ] {
                    if nx >= width || ny >= height {
                        continue;
                    }
                    let at = ny * width + nx;
                    if mask[at] != 0 && visited[at] == 0 {
                        visited[at] = 1;
                        queue.push_back((nx, ny));
                    }
                }
            }
            components.push(ConnectedRegion {
                pixels: count,
                bounds: Bounds {
                    x0: cx0,
                    y0: cy0,
                    x1: cx1,
                    y1: cy1,
                },
            });
        }
    }
    components.sort_by(|a, b| b.pixels.cmp(&a.pixels));

    Ok(FramebufferComparison {
        same_geometry: (left_width, left_height) == (right_width, right_height),
        compared_width: width,
        compared_height: height,
        compared_pixels: compared,
        mismatch_count,
        match_count: compared - mismatch_count,
        mismatch_percent: if compared == 0 {
            0.0
        } else {
            mismatch_count as f64 * 100.0 / compared as f64
        },
        first_mismatches: first,
        bounding_box: if mismatch_count == 0 {
            None
        } else {
            Some(Bounds {
                x0: min_x,
                y0: min_y,
                x1: max_x,
                y1: max_y,
            })
        },
        row_bands,
        connected_region_count: components.len(),
        largest_connected_regions: components.into_iter().take(12).collect(),
    })
}

pub fn indexed_capture_to_rgb(
    framebuffer: &[u8],
    palette: &[u8],
    pixels: usize,
) -> Result<Vec<u8>, String> {
    if palette.len() < 256 * 3 {
        return Err(format!(
            "palette length {} is shorter than 768",
            palette.len()
        ));
    }
    if framebuffer.len() < pixels {
        return Err(format!(
            "framebuffer length {} is shorter than {pixels}",
            framebuffer.len()
        ));
    }
    let mut rgb = Vec::with_capacity(pixels * 3);
    for &index in &framebuffer[..pixels] {
        let at = usize::from(index) * 3;
        rgb.extend_from_slice(&palette[at..at + 3]);
    }
    Ok(rgb)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepthEvent {
    pub row: usize,
    pub event_type: String,
    pub from: u16,
    pub to: u16,
    pub delta: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactColumnReport {
    pub x: usize,
    pub events: Vec<DepthEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactRegionReport {
    pub x0: usize,
    pub x1: usize,
    pub y0: usize,
    pub y1: usize,
    pub depth_value_histogram_top: Vec<(u16, usize)>,
    pub columns: Vec<ContactColumnReport>,
}

/// Measure depth discontinuities in a screen-space region of a canonical
/// little-endian u16 depth capture. The histogram exposes constant primitive
/// depth keys; positive row-to-row deltas are depth reversals.
pub fn measure_contact_region(
    depth: &[u8],
    width: usize,
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
) -> Result<ContactRegionReport, String> {
    if depth.len() < width * y1 * 2 {
        return Err("depth capture is shorter than the requested region".to_string());
    }
    let depth_at = |x: usize, y: usize| {
        let at = (y * width + x) * 2;
        u16::from_le_bytes([depth[at], depth[at + 1]])
    };
    let mut histogram = BTreeMap::<u16, usize>::new();
    for x in x0..x1 {
        for y in y0..y1 {
            *histogram.entry(depth_at(x, y)).or_insert(0) += 1;
        }
    }
    let mut histogram_values: Vec<(u16, usize)> = histogram.into_iter().collect();
    histogram_values.sort_by(|a, b| b.1.cmp(&a.1));
    histogram_values.truncate(12);

    let mut columns = Vec::new();
    for x in x0..x1 {
        let mut events = Vec::new();
        for y in (y0 + 1)..y1 {
            let previous = depth_at(x, y - 1);
            let current = depth_at(x, y);
            let delta = i32::from(current) - i32::from(previous);
            if delta > 32 {
                events.push(DepthEvent {
                    row: y,
                    event_type: "reversal".to_string(),
                    from: previous,
                    to: current,
                    delta,
                });
            }
        }
        if !events.is_empty() {
            columns.push(ContactColumnReport { x, events });
        }
    }

    Ok(ContactRegionReport {
        x0,
        x1,
        y0,
        y1,
        depth_value_histogram_top: histogram_values,
        columns,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_reports_mismatches_bounds_and_component() {
        let left = vec![1, 1, 1, 1];
        let right = vec![1, 2, 1, 2];
        let report = compare_indexed_framebuffers(&left, &right, 2, 2, 2, 2).unwrap();
        assert_eq!(report.mismatch_count, 2);
        assert_eq!(report.match_count, 2);
        assert_eq!(report.bounding_box.as_ref().unwrap().x0, 1);
        assert_eq!(report.connected_region_count, 1);
        assert_eq!(report.first_mismatches[0].x, 1);
    }

    #[test]
    fn indexed_capture_expands_palette() {
        let rgb = indexed_capture_to_rgb(&[0, 1], &[1, 2, 3, 4, 5, 6], 2).unwrap_err();
        assert!(rgb.contains("palette"));
        let mut palette = vec![0u8; 768];
        palette[3..6].copy_from_slice(&[4, 5, 6]);
        let rgb = indexed_capture_to_rgb(&[1], &palette, 1).unwrap();
        assert_eq!(rgb, vec![4, 5, 6]);
    }

    #[test]
    fn contact_region_reports_reversal_and_histogram() {
        // width 1, rows: 0x100, 0x101, 0x200 - second transition is a reversal.
        let mut depth = Vec::new();
        for value in [0x100u16, 0x101, 0x200] {
            depth.extend_from_slice(&value.to_le_bytes());
        }
        let report = measure_contact_region(&depth, 1, 0, 1, 0, 3).unwrap();
        assert_eq!(report.columns.len(), 1);
        assert_eq!(report.columns[0].events[0].row, 2);
        assert_eq!(report.depth_value_histogram_top[0].1, 1);
    }
}
