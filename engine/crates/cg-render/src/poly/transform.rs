/// Rotate one native model-space vector through the leaf-to-root entry
/// stack. Each entry applies roll in x/y, pitch in z/y, then yaw in x/z.
/// The yaw chain uses the oracle helper 004258d5 sign structure (shared
/// with `cg_mission::rotate_roll_pitch_yaw`): x' = x·cy + z·sy,
/// z' = z·cy − x·sy - the oracle positive-longitudinal rotation. Positive
/// longitudinal is aft `(sin yaw, cos yaw)`; physical forward/nose is the
/// negative of that vector. The transposed form previously used here mirrored
/// every heading.
pub(crate) fn rotate_entry_stack(
    input_x: i64,
    input_z: i64,
    input_y: i64,
    trig: &[[(bool, i64, i64); 3]],
) -> (i64, i64, i64) {
    let mut local_x = input_x;
    let mut local_z = input_z;
    let mut local_y = input_y;
    for [(roll_active, roll_cos, roll_sin), (pitch_active, pitch_cos, pitch_sin), (yaw_active, yaw_cos, yaw_sin)] in trig.iter().rev() {
        if *roll_active {
            let roll_x = (local_x * *roll_cos - local_y * *roll_sin) >> 30;
            let roll_y = (local_y * *roll_cos + local_x * *roll_sin) >> 30;
            local_x = roll_x;
            local_y = roll_y;
        }
        if *pitch_active {
            let pitch_z = (local_z * *pitch_cos + local_y * *pitch_sin) >> 30;
            let pitch_y = (local_y * *pitch_cos - local_z * *pitch_sin) >> 30;
            local_z = pitch_z;
            local_y = pitch_y;
        }
        if *yaw_active {
            let yaw_x = (local_x * *yaw_cos + local_z * *yaw_sin) >> 30;
            let yaw_z = (local_z * *yaw_cos - local_x * *yaw_sin) >> 30;
            local_x = yaw_x;
            local_z = yaw_z;
        }
    }
    (local_x, local_z, local_y)
}
