//! Shared oracle master-RNG stream utilities for replay validation.

const MASK: u32 = u32::MAX;
pub const RNG_FEEDBACK: u32 = 1_751_817;

/// Advance the oracle shared RNG: rotate left by nine, then conditionally
/// add the feedback constant when the rotated sign bit is set.
pub fn rng_step(state: u32) -> u32 {
    let rotated = state.rotate_left(9) & MASK;
    if rotated & (1 << 31) != 0 {
        rotated.wrapping_add(RNG_FEEDBACK) & MASK
    } else {
        rotated
    }
}

/// Invert one oracle RNG step using the sign-bit validity of the two
/// possible addition hypotheses. Ambiguous cases prefer the addition branch,
/// matching the overwhelmingly common path through this stream.
pub fn rng_invert_step(state: u32) -> u32 {
    let no_add = state.rotate_right(9) & MASK;
    let no_add_valid = state & (1 << 31) == 0;
    let pre_add = state.wrapping_sub(RNG_FEEDBACK) & MASK;
    let added = pre_add.rotate_right(9) & MASK;
    let added_valid = pre_add & (1 << 31) != 0;
    if added_valid || !no_add_valid {
        added
    } else {
        no_add
    }
}

/// Count forward steps from `start` to `target`, returning `None` when the
/// target is not reached within `limit` steps.
pub fn count_rng_steps(start: u32, target: u32, limit: usize) -> Option<usize> {
    let mut state = start;
    for count in 1..=limit {
        state = rng_step(state);
        if state == target {
            return Some(count);
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RngConsumption {
    pub frame: u32,
    pub steps: usize,
    pub baseline: usize,
    pub excess: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RngDerivation {
    pub seed: u32,
    pub wind_jitter: u32,
    /// Repeated frames: one entry per extra consumed RNG step.
    pub bump_frames: Vec<u32>,
    pub consumptions: Vec<RngConsumption>,
    pub unresolved_transition_count: usize,
    pub max_frame: u32,
}

impl RngDerivation {
    pub fn unique_bump_frames(&self) -> Vec<u32> {
        let mut out = self.bump_frames.clone();
        out.sort_unstable();
        out.dedup();
        out
    }
}

fn json_integer(line: &str, key: &str) -> Option<i64> {
    let key_pattern = format!("\"{key}\"");
    let key_at = line.find(&key_pattern)? + key_pattern.len();
    let rest = line.get(key_at..)?;
    let colon = rest.find(':')?;
    let tail = rest.get(colon + 1..)?;
    let digit_at = tail
        .char_indices()
        .find(|(_, ch)| ch.is_ascii_digit() || *ch == '-')?
        .0;
    let number = tail.get(digit_at..)?;
    let sign_len = usize::from(number.starts_with('-'));
    let digit_len = number
        .get(sign_len..)?
        .find(|ch: char| !ch.is_ascii_digit())
        .unwrap_or(number.len() - sign_len);
    number.get(..sign_len + digit_len)?.parse().ok()
}

#[derive(Debug, Clone, Copy)]
struct OracleRngRow {
    frame: u32,
    rng: u32,
    wind_jitter: u32,
}

fn parse_row(line: &str) -> Result<Option<OracleRngRow>, String> {
    if line.trim().is_empty() {
        return Ok(None);
    }
    // Native replay traces are JSONL envelopes with compact metadata rows at
    // both ends. Metadata is provenance, not an oracle RNG checkpoint.
    if line.contains("\"trace_start\"") || line.contains("\"trace_end\"") {
        return Ok(None);
    }
    let frame = json_integer(line, "frame").or_else(|| json_integer(line, "mission_tick"));
    let rng = json_integer(line, "rng");
    let jitter = json_integer(line, "wind_jitter");
    let (Some(frame), Some(rng), Some(jitter)) = (frame, rng, jitter) else {
        return Err(
            "oracle RNG row must contain frame/mission_tick, rng, and wind_jitter".to_string(),
        );
    };
    Ok(Some(OracleRngRow {
        frame: u32::try_from(frame).map_err(|_| "negative frame in oracle RNG row".to_string())?,
        rng: rng as u32,
        wind_jitter: u32::try_from(jitter)
            .map_err(|_| "negative wind_jitter in oracle RNG row".to_string())?,
    }))
}

/// Derive replay initial RNG conditions and extra-consumption bump frames
/// from oracle rows containing per-frame post-tick `rng` values.
///
/// The baseline reconstruction is the canonical median-window algorithm used
/// by the validation pipeline: ground ticks consume one step, airborne ticks
/// consume two, and additional consumption is injected as one bump per excess
/// step. Only unit-spaced frame transitions can be resolved.
pub fn derive_replay_rng_from_jsonl(text: &str) -> Result<RngDerivation, String> {
    let mut rows = Vec::new();
    for line in text.lines() {
        if let Some(row) = parse_row(line)? {
            rows.push(row);
        }
    }
    if rows.is_empty() {
        return Err("no oracle RNG rows found".to_string());
    }
    rows.sort_by_key(|row| row.frame);
    if rows[0].frame != 1 {
        return Err(format!(
            "capture starts at frame {}, not frame 1; the seed anchors on frame 1's post-tick state",
            rows[0].frame
        ));
    }

    let seed = rng_invert_step(rows[0].rng);
    let wind_jitter = rows[0].wind_jitter;
    let max_frame = rows.iter().map(|row| row.frame).max().unwrap_or(0);
    let mut entries: Vec<(u32, usize)> = Vec::new();
    let mut unresolved_transition_count = 0usize;
    for pair in rows.windows(2) {
        let (previous, current) = (pair[0], pair[1]);
        if current.frame == previous.frame + 1 {
            if let Some(steps) = count_rng_steps(previous.rng, current.rng, 64) {
                entries.push((current.frame, steps));
            } else {
                unresolved_transition_count += 1;
            }
        }
    }

    let baseline_at = |index: usize| {
        let start = index.saturating_sub(3);
        let end = (index + 4).min(entries.len());
        let mut window: Vec<usize> = entries[start..end]
            .iter()
            .map(|(_, count)| *count)
            .collect();
        window.sort_unstable();
        window.get(window.len() / 2).copied().unwrap_or(1)
    };

    let mut consumptions = Vec::new();
    let mut bump_frames = Vec::new();
    for (index, &(frame, steps)) in entries.iter().enumerate() {
        let baseline = baseline_at(index).clamp(1, steps.max(1));
        let excess = steps.saturating_sub(baseline);
        consumptions.push(RngConsumption {
            frame,
            steps,
            baseline,
            excess,
        });
        bump_frames.extend(std::iter::repeat(frame).take(excess));
    }

    Ok(RngDerivation {
        seed,
        wind_jitter,
        bump_frames,
        consumptions,
        unresolved_transition_count,
        max_frame,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rng_step_matches_rotate_and_conditional_feedback() {
        assert_eq!(rng_step(1), 0x200);
        assert_eq!(
            rng_step(0x0040_0000),
            0x8000_0000u32.wrapping_add(RNG_FEEDBACK)
        );
    }

    #[test]
    fn rng_inversion_round_trips_forward_states() {
        for state in [0, 1, 0x1234_5678, 0xffff_ffff] {
            assert_eq!(rng_step(rng_invert_step(rng_step(state))), rng_step(state));
        }
    }

    #[test]
    fn derivation_uses_median_baseline_and_repeated_bumps() {
        let seed = 0x1234_5678u32;
        let mut states = vec![seed];
        for count in [1, 1, 2, 2, 4, 2] {
            let mut state = *states.last().unwrap();
            for _ in 0..count {
                state = rng_step(state);
            }
            states.push(state);
        }
        let mut text = String::new();
        for (index, state) in states.iter().enumerate().skip(1) {
            text.push_str(&format!(
                "{{\"frame\":{},\"rng\":{},\"wind_jitter\":17}}\n",
                index, state
            ));
        }
        let derivation = derive_replay_rng_from_jsonl(&text).unwrap();
        assert_eq!(derivation.wind_jitter, 17);
        assert_eq!(derivation.max_frame, 6);
        assert!(derivation
            .consumptions
            .iter()
            .any(|entry| entry.frame == 5 && entry.excess == 2));
        assert_eq!(
            derivation
                .bump_frames
                .iter()
                .filter(|&&frame| frame == 5)
                .count(),
            2
        );
    }

    #[test]
    fn derivation_requires_frame_one_anchor() {
        let err = derive_replay_rng_from_jsonl("{\"frame\":2,\"rng\":1,\"wind_jitter\":0}\n")
            .unwrap_err();
        assert!(err.contains("not frame 1"));
    }

    #[test]
    fn derivation_ignores_native_trace_envelope_rows() {
        let mut state = 0x1234_5678u32;
        let mut rows = String::from("{\"kind\":\"trace_start\",\"profile\":\"state\"}\n");
        for frame in 1..=2 {
            state = rng_step(state);
            rows.push_str(&format!(
                "{{\"kind\":\"oracle_state\",\"frame\":{frame},\"rng\":{state},\"wind_jitter\":17}}\n"
            ));
        }
        rows.push_str("{\"kind\":\"trace_end\",\"profile\":\"state\"}\n");
        let derivation = derive_replay_rng_from_jsonl(&rows).unwrap();
        assert_eq!(derivation.max_frame, 2);
        assert_eq!(derivation.wind_jitter, 17);
    }
}
