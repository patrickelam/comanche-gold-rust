use cg_aircraft::{AircraftSpec, ROSTER};
use cg_core::sim::weapon_toggle;
use cg_core::vehicle::{
    CannonBatteryMode, CannonMountAim, CannonMountProfile, FIXED_ONE,
};
use cg_core::VehicleProfile;
use serde_json::json;
use std::fmt::Write as _;
use std::fs;

const SVG_WIDTH: i32 = 1600;
const ROW_HEIGHT: i32 = 42;
const FIRST_ROW_Y: i32 = 90;
const BAR_WIDTH: f64 = 58.0;
const STOCK_COMANCHE_HULL: i32 = 20;

const CATEGORY_TABLE: &[(&str, &str, &str)] = &[
    (
        "HP",
        "Aircraft hull hit points.",
        "Higher absorbs more damage. Stock Comanche is shown at its 20 HP baseline because missions can vary it.",
    ),
    (
        "SPD%",
        "Flapback onset relative to stock Comanche.",
        "Higher delays rotor flapback and generally raises usable top speed; it is a tuning proxy, not a measured airspeed.",
    ),
    (
        "AGI×",
        "Cyclic pitch/roll gain relative to stock Comanche.",
        "Higher gives faster attitude response. Pedal yaw authority and attitude damping are separate tuning lanes.",
    ),
    (
        "LIFT×",
        "Rotor lift multiplier.",
        "Higher climbs harder, hovers at lower collective, and increases acceleration when the lift vector is tilted.",
    ),
    (
        "SENS×",
        "Observer-side scan and lock range multiplier.",
        "Higher acquires targets farther away. It does not widen the target-acquisition angle.",
    ),
    (
        "DET×",
        "Player detection-radius multiplier.",
        "Lower is stealthier. Airframe shape, exposed stores, gear/bay state, and hard stealth floors still matter.",
    ),
    (
        "ARC°",
        "Union of horizontal cannon training coverage.",
        "Wider arcs are easier to use. Split side windows are measured by total angular coverage even when not continuous.",
    ),
    (
        "GUN",
        "Sustained cannon damage potential: payload × rate scale × active barrels.",
        "Deliberately excludes arc, accuracy, ammunition, fire-control refresh, and whether multiple barrels can bear together.",
    ),
    (
        "ORD",
        "Loadout-screen ordnance slots, including EFAMS where present.",
        "Capacity positions rather than a direct weapon count. Store caps and disabled weapon classes remain important.",
    ),
];

#[derive(Debug)]
struct MetricValue {
    value: f64,
    label: String,
}

#[derive(Debug)]
struct DashboardRow {
    name: &'static str,
    hull: MetricValue,
    speed: MetricValue,
    agility: MetricValue,
    lift: MetricValue,
    sensor: MetricValue,
    detection: MetricValue,
    arc: MetricValue,
    gun: MetricValue,
    ordnance: MetricValue,
    note: String,
}

pub fn aircraft_dashboard_command(args: &[&str]) -> Result<String, String> {
    let [output] = args else {
        return Err("usage: cg-tools aircraft dashboard <output.svg>".to_string());
    };
    let svg = render_dashboard();
    fs::write(output, &svg).map_err(|err| format!("{output}: {err}"))?;
    Ok(json!({
        "output": output,
        "aircraft": ROSTER.len(),
        "bytes": svg.len(),
    })
    .to_string())
}

fn fixed(value: i32) -> f64 {
    f64::from(value) / f64::from(FIXED_ONE)
}

fn degrees(angle: i32) -> f64 {
    f64::from(angle) / cg_mission::ANGLE_UNITS_PER_DEGREE as f64
}

fn metric(value: f64, label: String) -> MetricValue {
    MetricValue { value, label }
}

fn mount_power(mount: &CannonMountProfile) -> f64 {
    mount.payload as f64 * fixed(mount.rof_scale)
}

fn cannon_power(profile: &VehicleProfile) -> f64 {
    let primary = mount_power(&profile.primary_cannon_mount());
    let secondary = profile
        .secondary_cannon_mount
        .as_ref()
        .map(mount_power)
        .unwrap_or(0.0);
    match profile.cannon_battery_mode {
        CannonBatteryMode::Independent => primary + secondary,
        CannonBatteryMode::SideExclusive => primary.max(secondary),
    }
}

fn mount_horizontal_interval(mount: &CannonMountProfile) -> Option<(f64, f64)> {
    if mount.trainable {
        let start = degrees(mount.azimuth_min);
        let end = degrees(mount.azimuth_max);
        return (end > start).then_some((start, end));
    }
    let half_arc = degrees(mount.fixed_arc).abs();
    (half_arc > 0.0).then_some((-half_arc, half_arc))
}

fn horizontal_arc_coverage(profile: &VehicleProfile) -> f64 {
    let mut intervals = vec![profile.primary_cannon_mount()];
    if let Some(secondary) = profile.secondary_cannon_mount {
        intervals.push(secondary);
    }
    let mut intervals: Vec<(f64, f64)> = intervals
        .iter()
        .filter_map(mount_horizontal_interval)
        .collect();
    intervals.sort_by(|left, right| {
        left.0
            .partial_cmp(&right.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut iter = intervals.into_iter();
    let Some((mut start, mut end)) = iter.next() else {
        return 0.0;
    };
    let mut coverage = 0.0;
    for (next_start, next_end) in iter {
        if next_start <= end {
            end = end.max(next_end);
        } else {
            coverage += end - start;
            start = next_start;
            end = next_end;
        }
    }
    coverage + end - start
}

fn scan_coverage_degrees(profile: &VehicleProfile) -> Option<f64> {
    profile
        .target_scan_rear_blind_half_angle
        .map(|blind_half_angle| 360.0 - 2.0 * degrees(blind_half_angle))
}

fn note(profile: &VehicleProfile, arc_coverage: f64) -> String {
    let mut parts = Vec::new();
    let stores = profile.store_caps;
    if let Some(default_rounds) = profile.default_cannon_rounds {
        parts.push(format!("{default_rounds} belt"));
    } else if let Some(cap) = stores.map(|stores| stores.cannon) {
        if cap < i64::MAX {
            parts.push(format!("{cap} cap"));
        } else {
            parts.push("mission cannon".to_string());
        }
    } else {
        parts.push("mission cannon".to_string());
    }

    if profile.efams_capable {
        parts.push("EFAMS".to_string());
    }

    let hellfire_cap = stores.map(|stores| stores.hellfires);
    if profile.beam_riding_atgm {
        if let Some(cap) = hellfire_cap {
            if cap < i64::MAX {
                parts.push(format!("{cap} ATGM"));
            } else {
                parts.push("ATGM".to_string());
            }
        }
    } else if profile.disabled_weapons & weapon_toggle::HELLFIRES != 0 || hellfire_cap == Some(0) {
        parts.push("no HF".to_string());
    } else if let Some(cap) = hellfire_cap {
        if cap < i64::MAX {
            parts.push(format!("{cap} HF"));
        }
    }

    if let Some(scan_coverage) = scan_coverage_degrees(profile) {
        parts.push(format!("{scan_coverage:.0}° scan"));
    }

    match profile.cannon_battery_mode {
        CannonBatteryMode::SideExclusive => parts.push("side-exclusive guns".to_string()),
        CannonBatteryMode::Independent => {
            if let Some(secondary) = profile.secondary_cannon_mount {
                match secondary.aim {
                    CannonMountAim::Independent => parts.push("twin independent guns".to_string()),
                    CannonMountAim::SlaveToPrimary => parts.push("twin slaved guns".to_string()),
                }
            } else if arc_coverage <= 25.0 {
                parts.push("narrow gun".to_string());
            }
        }
    }

    if profile.stealth_floor > 0 {
        let feet = profile.stealth_floor as f64 / cg_mission::POSITION_UNITS_PER_FOOT as f64;
        parts.push(format!("{feet:.0} ft floor"));
    }

    parts.join(" · ")
}

fn row_for_spec(spec: &AircraftSpec) -> DashboardRow {
    let profile = (spec.profile)();
    let stock = VehicleProfile::COMANCHE;
    let speed_percent = 100.0 * f64::from(profile.flapback_onset) / f64::from(stock.flapback_onset);
    let agility = f64::from(profile.cyclic_gain) / f64::from(stock.cyclic_gain);
    let lift = fixed(profile.lift_scale);
    let sensor = fixed(profile.sensor_range_scale);
    let detection = fixed(profile.detection_scale);
    let arc = horizontal_arc_coverage(&profile);
    let gun = cannon_power(&profile);
    let ordnance = f64::from(profile.base_hardpoints) + f64::from(profile.efams_hardpoints);
    let hull = f64::from(profile.hull_override.unwrap_or(STOCK_COMANCHE_HULL));

    DashboardRow {
        name: spec.display_name,
        hull: metric(hull, format!("{hull:.0}")),
        speed: metric(speed_percent, format!("{speed_percent:.0}")),
        agility: metric(agility, format!("{agility:.2}")),
        lift: metric(lift, format!("{lift:.2}")),
        sensor: metric(sensor, format!("{sensor:.2}")),
        detection: metric(detection, format!("{detection:.2}")),
        arc: metric(arc, format!("{arc:.0}")),
        gun: metric(gun, format!("{gun:.1}")),
        ordnance: metric(ordnance, format!("{ordnance:.0}")),
        note: note(&profile, arc),
    }
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn bar_width(value: f64, maximum: f64) -> f64 {
    if maximum <= 0.0 {
        0.0
    } else {
        BAR_WIDTH * value / maximum
    }
}

fn push_metric(out: &mut String, x: i32, class: &str, width: f64, label: &str) {
    let _ = writeln!(
        out,
        "    <rect class=\"{class}\" x=\"{x}\" y=\"15\" width=\"{width:.1}\" height=\"9\" rx=\"2\"/><text class=\"v\" x=\"{}\" y=\"23\">{}</text>",
        x + 64,
        xml_escape(label)
    );
}

fn maximum(rows: &[DashboardRow], select: impl Fn(&DashboardRow) -> f64) -> f64 {
    rows.iter().map(select).fold(0.0, f64::max)
}

fn push_row(
    out: &mut String,
    row: &DashboardRow,
    index: usize,
    maxima: &[f64; 9],
) {
    let y = FIRST_ROW_Y + index as i32 * ROW_HEIGHT;
    let _ = writeln!(out, "  <g transform=\"translate(0,{y})\">");
    if index % 2 == 0 {
        let _ = writeln!(
            out,
            "    <rect class=\"alt\" x=\"20\" y=\"0\" width=\"1555\" height=\"42\"/>"
        );
    }
    let _ = writeln!(
        out,
        "    <text class=\"name\" x=\"30\" y=\"26\">{}</text>",
        xml_escape(row.name)
    );

    let metrics = [
        (190, "bhp", &row.hull, maxima[0]),
        (285, "bspd", &row.speed, maxima[1]),
        (380, "bagi", &row.agility, maxima[2]),
        (475, "blift", &row.lift, maxima[3]),
        (570, "bsens", &row.sensor, maxima[4]),
        (665, "bdet", &row.detection, maxima[5]),
        (760, "barc", &row.arc, maxima[6]),
        (855, "bpwr", &row.gun, maxima[7]),
        (950, "bslot", &row.ordnance, maxima[8]),
    ];
    for (x, class, value, max_value) in metrics {
        push_metric(
            out,
            x,
            class,
            bar_width(value.value, max_value),
            &value.label,
        );
    }
    let _ = writeln!(
        out,
        "    <text class=\"n\" x=\"1060\" y=\"24\">{}</text>",
        xml_escape(&row.note)
    );
    let _ = writeln!(out, "  </g>");
}

fn push_header(out: &mut String) {
    out.push_str(
        r##"  <text class="title" x="30" y="29">Helicopter Balance Dashboard</text>
  <text class="subtitle" x="30" y="48">Roster profile comparison · bars normalized to the maximum in each column · generated from cg-aircraft data</text>
  <text class="subtitle" x="30" y="64">Regenerate from engine/: cargo run -p cg-tools --release --locked -- aircraft dashboard ../docs/screenshots/helicopter-stats.svg</text>

  <text class="hdr" x="190" y="82" fill="#e76f60">HP</text>
  <text class="hdr" x="285" y="82" fill="#63a8dd">SPD%</text>
  <text class="hdr" x="380" y="82" fill="#9b7ede">AGI×</text>
  <text class="hdr" x="475" y="82" fill="#4db98a">LIFT×</text>
  <text class="hdr" x="570" y="82" fill="#37bdd4">SENS×</text>
  <text class="hdr" x="665" y="82" fill="#e1a23d">DET×</text>
  <text class="hdr" x="760" y="82" fill="#91a7c9">ARC°</text>
  <text class="hdr" x="855" y="82" fill="#d94f70">GUN</text>
  <text class="hdr" x="950" y="82" fill="#8e9f67">ORD</text>
  <text class="hdr" x="1060" y="82" fill="#aebdc8">LOADOUT / PROFILE NOTES</text>
  <line class="grid" x1="25" y1="86" x2="1575" y2="86"/>
"##,
    );
}

fn push_category_table(out: &mut String, chart_end: i32) -> i32 {
    let table_top = chart_end + 14;
    let _ = writeln!(
        out,
        "  <line class=\"grid\" x1=\"25\" y1=\"{}\" x2=\"1575\" y2=\"{}\"/>",
        chart_end + 2,
        chart_end + 2
    );
    let _ = writeln!(
        out,
        "  <text class=\"footstrong\" x=\"30\" y=\"{}\">Category definitions</text>",
        table_top + 22
    );
    let header_y = table_top + 48;
    let _ = writeln!(
        out,
        "  <text class=\"hdr\" x=\"30\" y=\"{header_y}\" fill=\"#e8f0f5\">CATEGORY</text>"
    );
    let _ = writeln!(
        out,
        "  <text class=\"hdr\" x=\"145\" y=\"{header_y}\" fill=\"#e8f0f5\">MEANING</text>"
    );
    let _ = writeln!(
        out,
        "  <text class=\"hdr\" x=\"805\" y=\"{header_y}\" fill=\"#e8f0f5\">BALANCING INTERPRETATION</text>"
    );
    let first_row_y = table_top + 58;
    for (index, (category, meaning, interpretation)) in CATEGORY_TABLE.iter().enumerate() {
        let row_y = first_row_y + index as i32 * 27;
        if index % 2 == 0 {
            let _ = writeln!(
                out,
                "    <rect class=\"alt\" x=\"20\" y=\"{row_y}\" width=\"1555\" height=\"27\"/>"
            );
        }
        let text_y = row_y + 18;
        let _ = writeln!(
            out,
            "    <text class=\"cat\" x=\"30\" y=\"{text_y}\">{}</text>",
            xml_escape(category)
        );
        let _ = writeln!(
            out,
            "    <text class=\"foot\" x=\"145\" y=\"{text_y}\">{}</text>",
            xml_escape(meaning)
        );
        let _ = writeln!(
            out,
            "    <text class=\"foot\" x=\"805\" y=\"{text_y}\">{}</text>",
            xml_escape(interpretation)
        );
    }
    first_row_y + CATEGORY_TABLE.len() as i32 * 27 + 12
}

pub fn render_dashboard() -> String {
    let rows: Vec<DashboardRow> = ROSTER.iter().map(row_for_spec).collect();
    let maxima = [
        maximum(&rows, |row| row.hull.value),
        maximum(&rows, |row| row.speed.value),
        maximum(&rows, |row| row.agility.value),
        maximum(&rows, |row| row.lift.value),
        maximum(&rows, |row| row.sensor.value),
        maximum(&rows, |row| row.detection.value),
        maximum(&rows, |row| row.arc.value),
        maximum(&rows, |row| row.gun.value),
        maximum(&rows, |row| row.ordnance.value),
    ];
    let chart_end = FIRST_ROW_Y + rows.len() as i32 * ROW_HEIGHT;
    let svg_height = chart_end + 14 + 58 + CATEGORY_TABLE.len() as i32 * 27 + 12;
    let mut out = String::with_capacity(24_000);
    let _ = writeln!(out, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let _ = writeln!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{SVG_WIDTH}\" height=\"{svg_height}\" viewBox=\"0 0 {SVG_WIDTH} {svg_height}\">"
    );
    out.push_str(
        r##"  <style>
    text { font-family: Inter, "Segoe UI", Helvetica, Arial, sans-serif; fill: #e8f0f5; }
    .title { font-size: 24px; font-weight: 750; letter-spacing: 0.01em; }
    .subtitle { font-size: 12px; fill: #9fb0bd; }
    .hdr { font-size: 10px; font-weight: 750; letter-spacing: 0.08em; }
    .name { font-size: 12px; font-weight: 650; }
    .v { font-size: 10.5px; fill: #dce6ed; }
    .n { font-size: 11px; fill: #aebdc8; }
    .foot { font-size: 10.5px; fill: #9fb0bd; }
    .footstrong { font-size: 11.5px; fill: #d9e4eb; font-weight: 650; }
    .cat { font-size: 11px; fill: #e8f0f5; font-weight: 700; }
    .alt { fill: #172129; opacity: 0.72; }
    .grid { stroke: #2c3944; stroke-width: 1; }
    .bhp { fill: #e76f60; }
    .bspd { fill: #63a8dd; }
    .bagi { fill: #9b7ede; }
    .blift { fill: #4db98a; }
    .bsens { fill: #37bdd4; }
    .bdet { fill: #e1a23d; }
    .barc { fill: #91a7c9; }
    .bpwr { fill: #d94f70; }
    .bslot { fill: #8e9f67; }
  </style>

"##,
    );
    let _ = writeln!(
        out,
        "  <rect width=\"{SVG_WIDTH}\" height=\"{svg_height}\" fill=\"#10171e\"/>"
    );
    push_header(&mut out);
    for (index, row) in rows.iter().enumerate() {
        push_row(&mut out, row, index, &maxima);
    }
    push_category_table(&mut out, chart_end);
    out.push_str("</svg>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(id: &str) -> VehicleProfile {
        cg_aircraft::resolve_profile(id).expect("roster profile")
    }

    #[test]
    fn overlapping_identical_cannon_windows_count_once() {
        let gazelle = profile("gazelle");
        assert!((horizontal_arc_coverage(&gazelle) - 6.0).abs() < 0.1);
        assert!((cannon_power(&gazelle) - 8.0).abs() < 0.01);
    }

    #[test]
    fn split_side_windows_add_without_overlapping() {
        let blackhawk = profile("blackhawk");
        assert!((horizontal_arc_coverage(&blackhawk) - 220.0).abs() < 0.1);
        assert!((cannon_power(&blackhawk) - 4.0).abs() < 0.01);
    }

    #[test]
    fn slaved_twin_barrels_count_as_sustained_power() {
        let hind = profile("hind");
        assert!((horizontal_arc_coverage(&hind) - 25.0).abs() < 0.1);
        assert!((cannon_power(&hind) - 12.0).abs() < 0.01);
    }

    #[test]
    fn beam_rider_caps_are_labeled_atgm() {
        let svg = render_dashboard();
        assert!(svg.contains("4 ATGM"));
        assert!(svg.contains("8 ATGM"));
        assert!(svg.contains("16 ATGM"));
    }

    #[test]
    fn dashboard_contains_no_quick_read_section() {
        let svg = render_dashboard();
        assert!(!svg.contains("Quick balance read"));
        assert!(svg.contains("Category definitions"));
    }
}
