//! Opt-in correlated windowed-frame diagnostics.
//!
//! The collector is deliberately cheap when disabled: every recording entry
//! point first checks one atomic enable flag. When enabled, ordinary frames
//! are aggregated in memory and only periodic percentile rows plus sparse
//! correlated outlier rows are written.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

pub const STAGE_INPUT_PREDICT: &str = "input_predict_us";
pub const STAGE_UDP_RECEIVE: &str = "udp_receive_us";
pub const STAGE_TCP_POLL: &str = "tcp_poll_us";
pub const STAGE_BASELINE_DECODE: &str = "baseline_decode_us";
pub const STAGE_DELTA_DECODE: &str = "delta_decode_us";
pub const STAGE_BASELINE_APPLY: &str = "baseline_apply_us";
pub const STAGE_DELTA_APPLY: &str = "delta_apply_us";
pub const STAGE_REBASE: &str = "rebase_us";
pub const STAGE_MISSION_VIEW: &str = "mission_view_us";
pub const STAGE_FLIGHT_PREDICT: &str = "flight_predict_us";
pub const STAGE_PRESENTATION_UPDATE: &str = "presentation_update_us";
pub const STAGE_CAMERA_PREPARE: &str = "camera_prepare_us";
pub const STAGE_CAMERA_UPDATE: &str = "camera_update_us";
pub const STAGE_AUDIO_UPDATE: &str = "audio_update_us";
pub const STAGE_ADVANCE: &str = "advance_us";
pub const STAGE_MISSION_RENDER: &str = "mission_render_us";
pub const STAGE_CONVERT_UPLOAD: &str = "convert_upload_us";
pub const STAGE_GPU_WORLD: &str = "gpu_world_us";
pub const STAGE_PRESENT: &str = "present_us";

const STAGES: &[&str] = &[
    STAGE_INPUT_PREDICT,
    STAGE_UDP_RECEIVE,
    STAGE_TCP_POLL,
    STAGE_BASELINE_DECODE,
    STAGE_DELTA_DECODE,
    STAGE_BASELINE_APPLY,
    STAGE_DELTA_APPLY,
    STAGE_REBASE,
    STAGE_MISSION_VIEW,
    STAGE_FLIGHT_PREDICT,
    STAGE_PRESENTATION_UPDATE,
    STAGE_CAMERA_PREPARE,
    STAGE_CAMERA_UPDATE,
    STAGE_AUDIO_UPDATE,
    STAGE_ADVANCE,
    STAGE_MISSION_RENDER,
    STAGE_CONVERT_UPLOAD,
    STAGE_GPU_WORLD,
    STAGE_PRESENT,
];

const AGGREGATE_FRAMES: usize = 120;
const OUTLIER_FRAME_US: u64 = 25_000;

static ENABLED: AtomicBool = AtomicBool::new(false);
static EPOCH: OnceLock<Instant> = OnceLock::new();

thread_local! {
    static ACTIVE_FRAME: RefCell<Option<ActiveFrame>> = const { RefCell::new(None) };
    static WRITER: RefCell<Option<FrameDiagWriter>> = const { RefCell::new(None) };
}

#[derive(Default)]
struct ActiveFrame {
    frame_id: u64,
    start_mono_us: u64,
    stages: BTreeMap<&'static str, u64>,
    metrics: BTreeMap<&'static str, i64>,
    transitions: Vec<&'static str>,
}

#[derive(Clone)]
struct FrameSnapshot {
    frame_id: u64,
    start_mono_us: u64,
    end_mono_us: u64,
    interval_us: u64,
    total_us: u64,
    stages: BTreeMap<&'static str, u64>,
    metrics: BTreeMap<&'static str, i64>,
    transitions: Vec<&'static str>,
}

/// Shell-owned measurements for one presented frame. Durations are CPU time
/// inside the named call. `present` ends when the GPU present/submit call
/// returns; it is not a photon, scanout, or vsync measurement.
pub struct ShellFrameTiming {
    pub interval_us: u64,
    pub total_us: u64,
    pub quanta: u32,
    pub catchup_quanta: u32,
    pub advance: std::time::Duration,
    pub render: std::time::Duration,
    pub convert_upload: std::time::Duration,
    pub gpu_world: std::time::Duration,
    pub present: std::time::Duration,
}

struct FrameDiagWriter {
    file: std::fs::File,
    window: Vec<FrameSnapshot>,
    completed_frames: u64,
}

impl FrameDiagWriter {
    fn finish_frame(&mut self, frame: FrameSnapshot) {
        self.completed_frames += 1;
        let outlier = frame.interval_us >= OUTLIER_FRAME_US
            || frame.total_us >= OUTLIER_FRAME_US
            || frame.metrics.get("catchup_quanta").copied().unwrap_or(0) != 0
            || frame.metrics.get("network_budget_exhausted").copied().unwrap_or(0) != 0
            || frame.metrics.get("udp_read_budget_exhausted").copied().unwrap_or(0) != 0;
        if outlier {
            self.write_outlier(&frame);
        }
        self.window.push(frame);
        if self.window.len() >= AGGREGATE_FRAMES {
            self.write_aggregate(false);
        }
    }

    fn write_outlier(&mut self, frame: &FrameSnapshot) {
        let stages = STAGES
            .iter()
            .map(|stage| format!("{}:{}", stage, frame.stages.get(stage).copied().unwrap_or(0)))
            .collect::<Vec<_>>()
            .join(",");
        let metrics = frame
            .metrics
            .iter()
            .map(|(key, value)| format!("{key}:{value}"))
            .collect::<Vec<_>>()
            .join(",");
        let transitions = if frame.transitions.is_empty() {
            "none".to_string()
        } else {
            frame.transitions.join("|")
        };
        let _ = writeln!(
            self.file,
            "FRAME id={} start_us={} end_us={} interval_us={} total_us={} transitions={} stages={} metrics={}",
            frame.frame_id,
            frame.start_mono_us,
            frame.end_mono_us,
            frame.interval_us,
            frame.total_us,
            transitions,
            stages,
            metrics,
        );
        let _ = self.file.flush();
    }

    fn write_aggregate(&mut self, partial: bool) {
        if self.window.is_empty() {
            return;
        }
        let frames = self.window.len();
        let first = self.window.first().expect("non-empty aggregate window");
        let last = self.window.last().expect("non-empty aggregate window");
        let mut line = format!(
            "FRAME_AGG{} frames={} frame_id_start={} frame_id_end={} window_start_us={} window_end_us={} interval_us={}",
            if partial { "_PARTIAL" } else { "" },
            frames,
            first.frame_id,
            last.frame_id,
            first.start_mono_us,
            last.end_mono_us,
            percentile_text(self.window.iter().map(|frame| frame.interval_us)),
        );
        for stage in STAGES {
            line.push_str(&format!(
                " {}={}",
                stage,
                percentile_text(self.window.iter().map(|frame| {
                    frame.stages.get(stage).copied().unwrap_or(0)
                })),
            ));
        }
        // Count metrics are per-frame quantities, so both their window sum
        // and maximum are meaningful. Point-in-time depths, cumulative drop
        // counters, and latency samples are reported separately below rather
        // than summed into meaningless composite numbers.
        for key in [
            "quanta",
            "catchup_quanta",
            "udp_packets",
            "udp_bytes",
            "udp_world_datagrams_deferred",
            "udp_world_datagram_bytes",
            "udp_input_ack_packets",
            "udp_input_ack_bytes",
            "tcp_frames",
            "tcp_bytes",
            "delta_packets_processed",
            "delta_packets_applied",
            "delta_bytes_applied",
            "coherent_delta_packets",
            "coherent_delta_bytes",
            "ordnance_priority_delta_packets",
            "ordnance_priority_delta_bytes",
            "lane_priority_delta_packets",
            "lane_priority_delta_bytes",
            "continuation_delta_packets",
            "continuation_delta_bytes",
            "baselines_applied",
            "network_budget_exhausted",
            "udp_read_budget_exhausted",
            "remote_interp_quanta",
            "remote_extrap_quanta",
            "remote_hold_quanta",
        ] {
            let sum: i64 = self
                .window
                .iter()
                .map(|frame| frame.metrics.get(key).copied().unwrap_or(0))
                .sum();
            let max: i64 = self
                .window
                .iter()
                .map(|frame| frame.metrics.get(key).copied().unwrap_or(0))
                .max()
                .unwrap_or(0);
            line.push_str(&format!(" {key}_sum={sum} {key}_max={max}"));
        }
        for key in [
            "input_to_framebuffer_us",
            "input_to_present_call_us",
            "network_backlog",
            "network_oldest_backlog_us",
            "network_ingress_backlog",
            "network_ingress_oldest_backlog_us",
            "baseline_payload_backlog",
            "baseline_payload_oldest_us",
            "baseline_decoded_backlog",
            "camera_pos_delta",
            "correction_pos",
            "correction_angle_max",
            "visual_correction_pos",
        ] {
            line.push_str(&format!(
                " {key}={}",
                percentile_text(self.window.iter().filter_map(|frame| {
                    frame.metrics.get(key).copied().and_then(|value| u64::try_from(value).ok())
                })),
            ));
        }
        // Attitude deltas and visual-correction residues are signed. Their
        // ordinary-frame distribution is meaningful as a magnitude, while
        // sparse outlier rows retain the exact signed components.
        for key in [
            "camera_pitch_delta",
            "camera_yaw_delta",
            "camera_roll_delta",
            "correction_pitch",
            "correction_yaw",
            "correction_roll",
            "visual_correction_pitch",
            "visual_correction_yaw",
            "visual_correction_roll",
        ] {
            line.push_str(&format!(
                " {key}_abs={}",
                percentile_text(self.window.iter().filter_map(|frame| {
                    frame.metrics.get(key).copied().map(i64::unsigned_abs)
                })),
            ));
        }
        for key in [
            "raw_queue_drops_total",
            "decoded_queue_drops_total",
            "event_packet_drops_total",
            "baseline_queue_drops_total",
        ] {
            let max: i64 = self
                .window
                .iter()
                .map(|frame| frame.metrics.get(key).copied().unwrap_or(0))
                .max()
                .unwrap_or(0);
            line.push_str(&format!(" {key}_max={max}"));
        }
        let _ = writeln!(self.file, "{line}");
        let _ = self.file.flush();
        self.window.clear();
    }
}

fn percentile_text(values: impl Iterator<Item = u64>) -> String {
    let mut values: Vec<u64> = values.collect();
    if values.is_empty() {
        return "0/0/0/0".to_string();
    }
    values.sort_unstable();
    let percentile = |pct: usize| {
        let index = ((values.len() * pct).saturating_sub(1)) / 100;
        values[index.min(values.len() - 1)]
    };
    format!(
        "{}/{}/{}/{}",
        percentile(50),
        percentile(95),
        percentile(99),
        values.last().copied().unwrap_or(0),
    )
}

fn select_diagnostics_path(args: &[String]) -> Option<PathBuf> {
    for (index, arg) in args.iter().enumerate() {
        if let Some(value) = arg.strip_prefix("--frame-diag=") {
            if !value.is_empty() {
                return Some(PathBuf::from(value));
            }
        } else if arg == "--frame-diag" {
            if let Some(value) = args.get(index + 1).filter(|value| !value.is_empty()) {
                return Some(PathBuf::from(value));
            }
        }
    }
    None
}

fn diagnostics_path_from_args() -> Option<PathBuf> {
    let args: Vec<String> = std::env::args().collect();
    select_diagnostics_path(&args)
}

/// Enable diagnostics when `--frame-diag <path>` or `--frame-diag=<path>` is
/// present. Returns the selected output path.
pub fn initialize_from_process_args() -> Option<PathBuf> {
    if enabled() {
        return None;
    }
    let path = diagnostics_path_from_args()?;
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        if let Err(error) = std::fs::create_dir_all(parent) {
            eprintln!(
                "frame diagnostics disabled: cannot create {}: {error}",
                parent.display()
            );
            return None;
        }
    }
    let mut file = match std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&path)
    {
        Ok(file) => file,
        Err(error) => {
            eprintln!("frame diagnostics disabled: cannot open {}: {error}", path.display());
            return None;
        }
    };
    let _ = writeln!(
        file,
        "# correlated windowed-frame diagnostics; present completion is GPU-call return, not photon/scanout"
    );
    EPOCH.get_or_init(Instant::now);
    WRITER.with(|cell| {
        *cell.borrow_mut() = Some(FrameDiagWriter {
            file,
            window: Vec::with_capacity(AGGREGATE_FRAMES),
            completed_frames: 0,
        });
    });
    ENABLED.store(true, Ordering::Relaxed);
    Some(std::fs::canonicalize(&path).unwrap_or(path))
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

fn monotonic_us(now: Instant) -> u64 {
    let epoch = EPOCH.get_or_init(Instant::now);
    now.saturating_duration_since(*epoch).as_micros() as u64
}

/// Begin one presented frame. `frame_id` is shell-assigned and monotonic.
pub fn begin_frame(frame_id: u64) {
    if !enabled() {
        return;
    }
    let now = Instant::now();
    ACTIVE_FRAME.with(|cell| {
        *cell.borrow_mut() = Some(ActiveFrame {
            frame_id,
            start_mono_us: monotonic_us(now),
            ..ActiveFrame::default()
        });
    });
}

pub fn record_stage(stage: &'static str, duration: std::time::Duration) {
    if !enabled() {
        return;
    }
    ACTIVE_FRAME.with(|cell| {
        if let Some(frame) = cell.borrow_mut().as_mut() {
            *frame.stages.entry(stage).or_insert(0) += duration.as_micros() as u64;
        }
    });
}

pub fn record_metric(metric: &'static str, value: i64) {
    if !enabled() {
        return;
    }
    ACTIVE_FRAME.with(|cell| {
        if let Some(frame) = cell.borrow_mut().as_mut() {
            *frame.metrics.entry(metric).or_insert(0) += value;
        }
    });
}

/// Set rather than accumulate a point-in-time frame metric such as queue
/// depth, server tick, pose delta, or correction magnitude.
pub fn set_metric(metric: &'static str, value: i64) {
    if !enabled() {
        return;
    }
    ACTIVE_FRAME.with(|cell| {
        if let Some(frame) = cell.borrow_mut().as_mut() {
            frame.metrics.insert(metric, value);
        }
    });
}

pub fn note_transition(transition: &'static str) {
    if !enabled() {
        return;
    }
    ACTIVE_FRAME.with(|cell| {
        if let Some(frame) = cell.borrow_mut().as_mut() {
            if frame.transitions.len() < 12 && !frame.transitions.contains(&transition) {
                frame.transitions.push(transition);
            }
        }
    });
}

/// Finish the active frame. Ordinary frames join the bounded aggregate;
/// outliers additionally emit one correlated row immediately.
pub fn finish_frame(shell: ShellFrameTiming) {
    if !enabled() {
        return;
    }
    let end_mono_us = monotonic_us(Instant::now());
    let Some(mut active) = ACTIVE_FRAME.with(|cell| cell.borrow_mut().take()) else {
        return;
    };
    *active.stages.entry(STAGE_ADVANCE).or_insert(0) += shell.advance.as_micros() as u64;
    *active.stages.entry(STAGE_MISSION_RENDER).or_insert(0) += shell.render.as_micros() as u64;
    *active.stages.entry(STAGE_CONVERT_UPLOAD).or_insert(0) += shell.convert_upload.as_micros() as u64;
    *active.stages.entry(STAGE_GPU_WORLD).or_insert(0) += shell.gpu_world.as_micros() as u64;
    *active.stages.entry(STAGE_PRESENT).or_insert(0) += shell.present.as_micros() as u64;
    active.metrics.insert("quanta", i64::from(shell.quanta));
    active.metrics.insert("catchup_quanta", i64::from(shell.catchup_quanta));
    if let Some(input_to_framebuffer) = active.metrics.get("input_to_framebuffer_us").copied() {
        active.metrics.insert(
            "input_to_present_call_us",
            input_to_framebuffer
                + shell.convert_upload.as_micros() as i64
                + shell.present.as_micros() as i64,
        );
    }
    let snapshot = FrameSnapshot {
        frame_id: active.frame_id,
        start_mono_us: active.start_mono_us,
        end_mono_us,
        interval_us: shell.interval_us,
        total_us: shell.total_us,
        stages: active.stages,
        metrics: active.metrics,
        transitions: active.transitions,
    };
    WRITER.with(|cell| {
        if let Some(writer) = cell.borrow_mut().as_mut() {
            writer.finish_frame(snapshot);
        }
    });
}

/// Flush a partial aggregate at event-loop shutdown. Normal play writes a
/// complete aggregate every 120 presented frames; this covers the tail.
pub fn finish_session() {
    if !enabled() {
        return;
    }
    WRITER.with(|cell| {
        if let Some(writer) = cell.borrow_mut().as_mut() {
            writer.write_aggregate(true);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_text_orders_samples() {
        assert_eq!(percentile_text([10, 1, 2, 3].into_iter()), "2/10/10/10");
    }

    #[test]
    fn frame_diag_requires_an_explicit_process_argument() {
        let args = vec![
            "game".to_string(),
            "--frame-diag".to_string(),
            "work/player2.log".to_string(),
        ];
        assert_eq!(
            select_diagnostics_path(&args),
            Some(PathBuf::from("work/player2.log"))
        );
        assert_eq!(select_diagnostics_path(&["game".to_string()]), None);
    }

    fn snapshot(frame_id: u64, interval_us: u64, metrics: &[(&'static str, i64)]) -> FrameSnapshot {
        FrameSnapshot {
            frame_id,
            start_mono_us: frame_id * 16_000,
            end_mono_us: frame_id * 16_000 + 1_000,
            interval_us,
            total_us: 1_000,
            stages: BTreeMap::new(),
            metrics: metrics.iter().copied().collect(),
            transitions: Vec::new(),
        }
    }

    /// Ordinary frames must aggregate in bounded windows rather than emit one
    /// log row per frame; a catch-up/budget outlier must retain its correlated
    /// frame id and metrics in one sparse row.
    #[test]
    fn writer_aggregates_ordinary_frames_and_emits_correlated_outliers() {
        let path = std::env::temp_dir().join(format!(
            "frame-diag-test-{}.log",
            std::process::id()
        ));
        let file = std::fs::File::create(&path).unwrap();
        let mut writer = FrameDiagWriter {
            file,
            window: Vec::with_capacity(AGGREGATE_FRAMES),
            completed_frames: 0,
        };
        for frame_id in 0..AGGREGATE_FRAMES as u64 {
            writer.finish_frame(snapshot(frame_id, 16_000, &[]));
        }
        assert!(writer.window.is_empty(), "aggregate window was not bounded/cleared");
        writer.finish_frame(snapshot(999, 16_000, &[("catchup_quanta", 2), ("network_backlog", 7)]));
        drop(writer);
        let text = std::fs::read_to_string(&path).unwrap();
        let aggregate = text
            .lines()
            .find(|line| line.starts_with("FRAME_AGG"))
            .expect("bounded ordinary-frame aggregate");
        assert!(aggregate.contains("frame_id_start=0"));
        assert!(aggregate.contains("frame_id_end=119"));
        assert!(aggregate.contains("window_start_us=0"));
        assert!(aggregate.contains("window_end_us=1905000"));
        assert!(!text.lines().any(|line| line.starts_with("FRAME id=0 ")));
        let outlier = text
            .lines()
            .find(|line| line.starts_with("FRAME id=999 "))
            .expect("correlated outlier row");
        assert!(outlier.contains("interval_us=16000"));
        assert!(outlier.contains("catchup_quanta:2"));
        assert!(outlier.contains("network_backlog:7"));
        let _ = std::fs::remove_file(path);
    }
}
