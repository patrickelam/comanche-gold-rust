use super::*;

/// Control-input snapshot decoded at the start of one locked tick. Event
/// counts are already latch-aware: values transferred into sim accumulators
/// at a generation-merge boundary are zero here, while persistent levels and
/// packed actuator/targeting state remain visible for the whole generation.
#[derive(Debug, Clone, Copy)]
pub(super) struct TickControlInput {
    /// True when `oracle` is the merged persistent control-record latch
    /// rather than a transient per-tick input frame.
    pub(super) from_latch: bool,
    /// Packed post-assist oracle control frame selected for this tick.
    pub(super) oracle: Option<crate::replay::OracleControlFrame>,
    /// Trigger-held level - the oracle's packed control byte bit 0x80.
    pub(super) trigger_held: bool,
    /// Fire keypress/event quanta accepted by this tick.
    pub(super) trigger_events: u32,
    /// Circular target-scan event quanta accepted by this tick.
    pub(super) target_scan_events: u32,
    /// Edge-triggered target-lock break command.
    pub(super) target_break: bool,
    /// Edge-triggered weapon-bay/stores actuator command.
    pub(super) stores_toggle: bool,
}

impl Sim {
    /// Decode replay or semantic control input for one locked tick, including
    /// the special-command packet side effects owned by the input boundary.
    pub(super) fn decode_tick_control_input(&mut self, inputs: &SimInputs) -> TickControlInput {
        self.rearm_service_pulse = false;
        self.landing_cue = None;
        // Packed replay frames carry post-mapper state. Odd byte-5 frames are
        // special command packets: bytes 0..3 are then the command parameter,
        // never cyclic/collective input. Bytes 4/6/7 remain valid packed
        // weapon/targeting/actuator state.
        self.replay_command = None;
        self.unsupported_replay_command = None;
        // Oracle cadence replay: when no transient per-tick frame is
        // supplied, the control input is the merged generation latch. The
        // latch is the oracle's persistent per-object control record - axes
        // and level bits read identically every tick of the generation,
        // while event counts transferred into the sim accumulators at the
        // merge boundary and must not re-apply here.
        let from_latch = inputs.oracle_control.is_none() && self.oracle_control_record.is_some();
        // The exported lane retains byte-6 low bits the oracle keeps
        // (rotor-enable survives the whole sortie), but consumers treat each
        // as a single start pulse - delivered bits must not re-arm.
        let delivered = self.control_pulses_delivered;
        let oracle = inputs
            .oracle_control
            .or_else(|| {
                self.oracle_control_record.map(|mut record| {
                    record.clear_delivered_pulses(delivered);
                    record
                })
            });
        if inputs.oracle_control.is_none() {
            if let Some(order) = inputs.wingman_order {
                self.post_wingman_order(order);
            }
            if inputs.end_mission_command {
                self.note_end_mission_command();
            }
        }
        if !from_latch {
            if let Some(command) = oracle.and_then(|frame| frame.special_command()) {
                self.replay_command = Some(command);
                if command.tag == crate::replay::OracleControlFrame::COMMAND_EXTERNAL_ALTITUDE_TARGET {
                    if let Some(player) = self.player.and_then(|id| self.objects.get_mut(id)) {
                        player.dynamics.external_altitude_target = command.parameter as i32;
                    }
                } else if command.tag == crate::replay::OracleControlFrame::COMMAND_WINGMAN_ORDER {
                    self.post_wingman_order(command.parameter);
                } else if command.tag == crate::replay::OracleControlFrame::COMMAND_SIGNATURE_SUPPRESSION {
                    self.signature_suppression_pending = true;
                } else if command.tag == crate::replay::OracleControlFrame::COMMAND_END_MISSION {
                    self.note_end_mission_command();
                } else {
                    self.unsupported_replay_command = Some(command);
                }
            }
        }
        let trigger_held = oracle.map(|frame| frame.trigger_held()).unwrap_or(inputs.trigger);
        let trigger_events = if from_latch {
            0
        } else {
            oracle.map(|frame| frame.fire_quanta()).unwrap_or(inputs.trigger_events)
        };
        let target_scan_events = if from_latch {
            0
        } else {
            oracle
                .map(|frame| frame.target_scan_quanta())
                .unwrap_or_else(|| u32::from(inputs.target_cycle))
        };
        let target_break = oracle
            .map(|frame| frame.target_break())
            .unwrap_or(inputs.target_break);
        let stores_toggle = oracle
            .map(|frame| frame.stores_pulse())
            .unwrap_or(inputs.stores_toggle);

        TickControlInput {
            from_latch,
            oracle,
            trigger_held,
            trigger_events,
            target_scan_events,
            target_break,
            stores_toggle,
        }
    }
}
