use cg_core::savegame::{
    mission_grid_position, service_mission_counts, CareerImage, GRID_COLS, GRID_ROWS, PILOT_SLOTS,
};
use std::fs;
use std::path::Path;

fn load_career(path: &str) -> Result<CareerImage, String> {
    let bytes = fs::read(path).map_err(|error| format!("{path}: {error}"))?;
    CareerImage::load(&bytes).ok_or_else(|| {
        format!(
            "{path}: not an exact {}-byte C3.NAM image",
            cg_core::savegame::CAREER_IMAGE_LEN
        )
    })
}

fn grid_row_string(image: &CareerImage, pilot: usize, row: usize) -> String {
    image.grids[pilot][row * GRID_COLS..(row + 1) * GRID_COLS]
        .iter()
        .map(|byte| char::from(*byte))
        .collect()
}

fn pilot_json(image: &CareerImage, pilot: usize) -> serde_json::Value {
    let counts = service_mission_counts(&image.grids[pilot]);
    let rows: Vec<String> = (0..GRID_ROWS)
        .map(|row| grid_row_string(image, pilot, row))
        .collect();
    serde_json::json!({
        "slot": pilot,
        "name": image.pilot_name(pilot),
        "beaten_missions": counts.total_beaten,
        "training_missions": counts.training,
        "combat_or_other_missions": counts.combat_or_other,
        "career_score": image.career_score[pilot],
        "career_flight_ticks": image.career_flight_ticks[pilot],
        "career_kills": image.career_kills[pilot],
        "grid_rows": rows,
    })
}

pub fn save_inspect_json(path: &str) -> Result<String, String> {
    let image = load_career(path)?;
    let pilots: Vec<_> = (0..PILOT_SLOTS)
        .map(|pilot| pilot_json(&image, pilot))
        .collect();
    Ok(serde_json::json!({
        "path": path,
        "byte_len": cg_core::savegame::CAREER_IMAGE_LEN,
        "selected_pilot": image.selected_pilot,
        "pilots": pilots,
    })
    .to_string())
}

fn parse_pilot(image: &CareerImage, pilot: Option<&str>) -> Result<usize, String> {
    match pilot {
        Some(value) => {
            let pilot = value
                .parse::<usize>()
                .map_err(|_| format!("invalid pilot slot: {value}"))?;
            if pilot >= PILOT_SLOTS {
                return Err(format!("pilot slot out of range 0..9: {pilot}"));
            }
            Ok(pilot)
        }
        None => Ok(image.selected_pilot as usize),
    }
}

fn backup_then_write(path: &str, backup: &str, image: &CareerImage) -> Result<(), String> {
    if Path::new(backup).exists() {
        return Err(format!("backup already exists: {backup}"));
    }
    fs::copy(path, backup).map_err(|error| format!("backup {path} -> {backup}: {error}"))?;
    fs::write(path, image.serialize()).map_err(|error| format!("write {path}: {error}"))
}

fn mutation_result_json(
    path: &str,
    backup: &str,
    pilot: usize,
    image: &CareerImage,
    action: &str,
    row: usize,
    before_row: String,
    before_beaten: u32,
) -> String {
    let after_beaten = service_mission_counts(&image.grids[pilot]).total_beaten;
    serde_json::json!({
        "path": path,
        "backup": backup,
        "action": action,
        "pilot": pilot,
        "pilot_name": image.pilot_name(pilot),
        "campaign_row": row,
        "row_before": before_row,
        "row_after": grid_row_string(image, pilot, row),
        "beaten_missions_before": before_beaten,
        "beaten_missions_after": after_beaten,
        "career_stats_changed": false,
    })
    .to_string()
}

pub fn save_mark_mission_json(
    path: &str,
    mission: &str,
    backup: &str,
    pilot_arg: Option<&str>,
) -> Result<String, String> {
    let mut image = load_career(path)?;
    let pilot = parse_pilot(&image, pilot_arg)?;
    let (row, col) = mission_grid_position(mission)
        .ok_or_else(|| format!("invalid mission token: {mission}"))?;
    let before_row = grid_row_string(&image, pilot, row);
    let before_beaten = service_mission_counts(&image.grids[pilot]).total_beaten;
    image.mark_mission_beaten(pilot, row, col);
    backup_then_write(path, backup, &image)?;
    Ok(mutation_result_json(
        path,
        backup,
        pilot,
        &image,
        mission,
        row,
        before_row,
        before_beaten,
    ))
}

pub fn save_mark_operation_json(
    path: &str,
    row_arg: &str,
    backup: &str,
    pilot_arg: Option<&str>,
) -> Result<String, String> {
    let row = row_arg
        .parse::<usize>()
        .map_err(|_| format!("invalid campaign row: {row_arg}"))?;
    if row >= GRID_ROWS || row == 1 {
        return Err(format!(
            "campaign operation row must be 0 or 2..9, not {row}"
        ));
    }
    let mut image = load_career(path)?;
    let pilot = parse_pilot(&image, pilot_arg)?;
    let before_row = grid_row_string(&image, pilot, row);
    let before_beaten = service_mission_counts(&image.grids[pilot]).total_beaten;
    for col in 1..=8 {
        image.mark_mission_beaten(pilot, row, col);
    }
    backup_then_write(path, backup, &image)?;
    Ok(mutation_result_json(
        path,
        backup,
        pilot,
        &image,
        "mark-operation",
        row,
        before_row,
        before_beaten,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "cg-tools-save-test-{}-{}-{name}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn mark_operation_marks_columns_one_through_eight_and_preserves_backup() {
        let path = temp_path("C3.NAM");
        let backup = temp_path("C3.NAM.backup");
        let mut image = CareerImage::new();
        image.set_pilot_name(0, b"Stinger");
        fs::write(&path, image.serialize()).unwrap();
        let original = image.serialize();

        let result =
            save_mark_operation_json(path.to_str().unwrap(), "6", backup.to_str().unwrap(), None)
                .unwrap();
        assert!(result.contains("\"action\":\"mark-operation\""));
        assert!(result.contains("\"row_after\":\"gbbbbbbbbg\""));
        assert_eq!(fs::read(&backup).unwrap(), original);

        let updated = CareerImage::load(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(grid_row_string(&updated, 0, 6), "gbbbbbbbbg");
        assert_eq!(service_mission_counts(&updated.grids[0]).total_beaten, 8);
        assert_eq!(updated.career_score[0], 0);
        assert_eq!(updated.career_flight_ticks[0], 0);
        assert_eq!(updated.career_kills[0], 0);

        let _ = fs::remove_file(path);
        let _ = fs::remove_file(backup);
    }

    #[test]
    fn mark_operation_rejects_training_row_and_existing_backup() {
        let path = temp_path("C3.NAM");
        let backup = temp_path("C3.NAM.backup");
        fs::write(&path, CareerImage::new().serialize()).unwrap();
        assert!(save_mark_operation_json(
            path.to_str().unwrap(),
            "1",
            backup.to_str().unwrap(),
            None
        )
        .unwrap_err()
        .contains("campaign operation row"));

        fs::write(&backup, b"existing").unwrap();
        assert!(save_mark_operation_json(
            path.to_str().unwrap(),
            "6",
            backup.to_str().unwrap(),
            None
        )
        .unwrap_err()
        .contains("backup already exists"));

        let _ = fs::remove_file(path);
        let _ = fs::remove_file(backup);
    }
}
