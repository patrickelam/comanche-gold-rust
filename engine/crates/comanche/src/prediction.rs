//! Client-side ownship prediction for multiplayer.
//!
//! The predictor uses the canonical packed-control conversion and shared
//! airframe integrator. It is deliberately not a second flight model and it
//! is never gameplay authority: collisions, damage, weapons, deaths, and
//! mission outcomes remain server-decided. Prediction noise cannot reproduce
//! the server's single shared master-RNG stream position, so authoritative
//! ownship snapshots periodically rebase this state and the visible error is
//! bounded/smoothed instead of being hidden.

/// Maximum translational discontinuity smoothed after a rebase. Larger jumps
/// are teleports/respawns/destruction transitions and snap immediately.
pub(crate) const PREDICT_SNAP_DISTANCE: i32 = 96 << 19;
/// Cap for a smoothed translational correction component. This is deliberately
/// much larger than ordinary noise corrections but bounded so a bad packet or
/// lifecycle edge cannot produce an unbounded visual offset.
pub(crate) const PREDICT_MAX_ERROR: i32 = 64 << 19;
/// Angle error is a wrapping full-circle quantity; smoothing larger than a
/// quarter turn is meaningless and snaps instead.
pub(crate) const PREDICT_SNAP_ANGLE: i32 = 1 << 30;

/// Environment needed to integrate one predicted airframe quantum. The
/// closures are the same terrain services used by mission construction; they
/// are passed per call so this module owns no asset lifetime.
pub(crate) struct PredictionEnvironment<'a> {
    pub direct_height: &'a dyn Fn(i32, i32) -> i32,
    pub contact_height: &'a dyn Fn(i32, i32) -> i32,
    pub wind_x: i32,
    pub wind_z: i32,
    /// START-locked rocket servo policy. Cannon presentation uses the same
    /// chase regardless; enhanced rockets select the faster two-axis slew.
    pub enhanced_rockets: bool,
    /// Player aircraft behavioral profile - must match the authoritative
    /// sim's construction input or prediction diverges from the server.
    pub vehicle: cg_core::VehicleProfile,
    /// Full player platform selection. Ground platforms integrate through
    /// the shared cg-core drive/chassis free functions rather than the
    /// helicopter airframe integrator.
    pub platform: cg_core::PlayerPlatform,
    /// Whether the player lane currently holds a live target lock. Locked
    /// turrets are driven by the authoritative tracking baseline, which
    /// prediction cannot reproduce without the full fire-control solution;
    /// the turret then chases the rebased desired angles only, while manual
    /// (unlocked) turrets integrate trim input bit-exactly.
    pub ground_lock_active: bool,
}

/// Authoritative seed for the ground prediction lanes at one rebase
/// boundary, decoded from the wire object/lane state.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GroundRebaseSeed {
    pub actual_speed: i64,
    pub actual_turn: i32,
    pub desired_turret_yaw: u32,
    pub actual_turret_yaw: u32,
    pub desired_turret_pitch: i32,
    pub actual_turret_pitch: i32,
    /// Collision horizontal radius of the vehicle type, needed by the
    /// wheeled circular-arc integration.
    pub horizontal_radius: i64,
}

/// Ground-platform prediction lanes. The drivetrain/turret servo state is
/// not part of `cg_core::Object`, so the predictor carries it alongside
/// and rebases it from the replicated articulation lanes.
#[derive(Debug, Clone)]
struct GroundPrediction {
    ai_state: cg_core::GroundAiState,
    reverse_inverted: bool,
    horizontal_radius: i64,
}

#[derive(Debug, Clone, Copy)]
struct PendingInput {
    /// Continuous-space sequence of this quantum's newest-continuous record.
    seq: u32,
    /// Continuous-only packed record (edge bits stripped).
    record: [u8; 8],
    /// Exactly-once edge sequence and original edge-bearing packed record
    /// when this quantum carried actuator/fire/target edge content. The edge
    /// sequence space is independent of the continuous space; whether the
    /// edge effect is already represented in an authoritative base depends
    /// on the snapshot's *edge* frontier, not the continuous one.
    edge: Option<(u32, [u8; 8])>,
}

/// Translation/attitude render error left by the most recent reconciliation.
/// The value is presentation-only and decays independently of prediction.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PredictionVisualError {
    pub x: i32,
    pub z: i32,
    pub alt: i32,
    pub pitch: i32,
    pub yaw: i32,
    pub roll: i32,
}

impl PredictionVisualError {
    fn clear(&mut self) {
        *self = Self::default();
    }

    fn cap_component(value: i32) -> i32 {
        value.clamp(-PREDICT_MAX_ERROR, PREDICT_MAX_ERROR)
    }

    /// Oracle-style exponential decay used by the existing multiplayer pose
    /// smoothing: one sixteenth of the remaining error per presented quantum,
    /// with a final-unit snap so the channel cannot asymptote forever.
    pub(crate) fn decay(&mut self) {
        fn decay_component(value: &mut i32) {
            let step = *value / 16;
            if step == 0 {
                *value = 0;
            } else {
                *value -= step;
            }
        }
        decay_component(&mut self.x);
        decay_component(&mut self.z);
        decay_component(&mut self.alt);
        decay_component(&mut self.pitch);
        decay_component(&mut self.yaw);
        decay_component(&mut self.roll);
    }
}

/// Result of one authoritative ownship reconciliation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ReconciliationReport {
    /// Wrapped horizontal+vertical distance between the pre-rebase predicted
    /// object and the post-replay predicted object, before visual smoothing.
    pub correction_distance: i64,
    /// Signed wrapping pitch/yaw/roll deltas for the same pre/post comparison
    /// as `correction_distance`. Cockpit-horizon discontinuities are often
    /// angular even when translation is small, so these are first-class
    /// reconciliation evidence rather than inferred from object counts.
    pub correction_pitch: i32,
    pub correction_yaw: i32,
    pub correction_roll: i32,
    /// Maximum absolute angular component in wrapped angle units.
    pub correction_angle_max: i32,
    /// Number of unacknowledged inputs replayed over the authoritative base.
    pub replayed_inputs: u32,
    /// True when identity/lifecycle/error magnitude forced an immediate snap.
    pub snapped: bool,
}

/// Ownship prediction state. `predicted` is a standalone object copy, not a
/// `Sim` and not shared mutable simulation state.
pub(crate) struct OwnshipPredictor {
    predicted: Option<cg_core::Object>,
    ground: Option<GroundPrediction>,
    pending: std::collections::VecDeque<PendingInput>,
    sin: cg_core::SinTable,
    prediction_tick: i64,
    /// Mean-noise stream state. Zero is the oracle additive-feedback RNG's
    /// fixed point, so every turbulence/attitude draw is exactly zero. The
    /// server's shared stream cannot be reproduced without simulating every
    /// object in oracle order; because those draws are zero-mean, integrating
    /// the mean path is a smaller-error prediction than consuming an
    /// independent nonzero stream. Residual authoritative turbulence remains
    /// part of the measured correction budget.
    noise_rng: u32,
    visual_error: PredictionVisualError,
    last_server_tick: u64,
    corrections: Vec<i64>,
    snaps: u32,
}

impl OwnshipPredictor {
    pub(crate) fn new() -> Self {
        OwnshipPredictor {
            predicted: None,
            ground: None,
            pending: std::collections::VecDeque::new(),
            sin: cg_core::SinTable::new(),
            prediction_tick: 0,
            noise_rng: 0,
            visual_error: PredictionVisualError::default(),
            last_server_tick: 0,
            corrections: Vec::new(),
            snaps: 0,
        }
    }

    pub(crate) fn predicted_object(&self) -> Option<&cg_core::Object> {
        self.predicted.as_ref()
    }

    pub(crate) fn visual_error(&self) -> PredictionVisualError {
        self.visual_error
    }

    pub(crate) fn correction_samples(&self) -> &[i64] {
        &self.corrections
    }

    pub(crate) fn snap_count(&self) -> u32 {
        self.snaps
    }

    pub(crate) fn pending_input_count(&self) -> usize {
        self.pending.len()
    }

    /// Discard prediction at a lifecycle boundary (session start, epoch
    /// change, disconnect, or before the first complete baseline).
    pub(crate) fn clear(&mut self) {
        self.predicted = None;
        self.ground = None;
        self.pending.clear();
        self.visual_error.clear();
        self.last_server_tick = 0;
    }

    /// Apply one locally produced input immediately. The record is the exact
    /// packed oracle control bytes sent to the server. One-shot edge content
    /// passes through the canonical `physics_control_frame` conversion exactly
    /// as it does inside the authoritative player integration arm; gameplay
    /// consequences of those edges are not simulated here.
    pub(crate) fn push_input(
        &mut self,
        seq: u32,
        record: [u8; 8],
        environment: &PredictionEnvironment<'_>,
    ) {
        self.push_input_with_edge(seq, record, None, environment);
    }

    /// Apply one produced quantum whose replayable continuous component is
    /// `record`. `immediate_edge` carries the edge sequence and original
    /// packed edge-bearing record: actuator pulses are integrated once for
    /// immediate local response, and the edge is retained in the rebase
    /// replay queue keyed by its independent edge sequence. Whether the edge
    /// is replayed at a rebase depends on the snapshot's edge frontier: an
    /// edge the server has not yet applied must not disappear from the
    /// prediction, while an applied edge must not be integrated twice.
    pub(crate) fn push_input_with_edge(
        &mut self,
        seq: u32,
        record: [u8; 8],
        immediate_edge: Option<(u32, [u8; 8])>,
        environment: &PredictionEnvironment<'_>,
    ) {
        if self.predicted.is_none() {
            return;
        }
        // Retransmitted edge records deliberately reuse their original seq.
        // They must not integrate twice locally: the server deduplicates them
        // and uses retransmission only to deliver missing edge content.
        if self.pending.back().is_some_and(|pending| pending.seq == seq) {
            return;
        }
        self.pending.push_back(PendingInput { seq, record, edge: immediate_edge });
        // Inputs beyond a few seconds cannot usefully be rebased and almost
        // always indicate a dead connection. Keep memory bounded; authoritative
        // rebase snaps the resulting discontinuity.
        while self.pending.len() > 240 {
            self.pending.pop_front();
        }
        self.integrate_record(immediate_edge.map(|(_, record)| record).unwrap_or(record), environment);
    }

    fn integrate_record(&mut self, record: [u8; 8], environment: &PredictionEnvironment<'_>) {
        // Ground platforms integrate through the shared cg-core drive and
        // chassis free functions - the same bit-exact math the authoritative
        // scan turn runs - rather than the helicopter airframe integrator.
        // Collision response, fire control, and the lock-on tracking
        // baseline remain authority-only exactly like helicopter weapons
        // and damage; the visual-error smoother absorbs their divergence.
        if let cg_core::vehicle::PlayerPlatform::Ground(profile) = environment.platform {
            let Some(object) = self.predicted.as_mut() else {
                return;
            };
            if object.hull <= 0 {
                return;
            }
            let frame = cg_core::OracleControlFrame::new(record);
            let input = frame.ground_control_input();
            let Some(ground) = self.ground.as_mut() else {
                return;
            };
            cg_core::sim::player_ground_drive_lanes_tick(
                &mut ground.ai_state,
                &mut ground.reverse_inverted,
                &profile,
                input,
            );
            cg_core::sim::player_ground_chassis_tick(
                object,
                &mut ground.ai_state,
                &profile,
                ground.horizontal_radius,
                Some(environment.contact_height),
            );
            if let Some(turret) = profile.turret {
                if !environment.ground_lock_active {
                    let yaw_delta =
                        i64::from(input.turret_yaw) * i64::from(turret.yaw_trim_rate) / 1020;
                    let pitch_delta =
                        i64::from(input.turret_pitch) * i64::from(turret.pitch_trim_rate) / 1020;
                    cg_core::sim::player_ground_manual_turret_tick(
                        &mut ground.ai_state,
                        &turret,
                        yaw_delta as i32,
                        pitch_delta as i32,
                        input.recenter_turret,
                    );
                }
                cg_core::sim::player_ground_turret_servo_chase(&mut ground.ai_state, &turret);
            }
            return;
        }
        let Some(object) = self.predicted.as_mut() else {
            return;
        };
        // A dead ownship no longer runs the live caseD player path on the
        // server: the death head zeroes its rotor/collective lanes and the
        // terrain-contact morph soon retemplates it into the wreck verb.
        // Continuing to feed pilot records into the live-airframe integrator
        // therefore manufactures motion the authority never has, visible as
        // repeated wreck jitter until the next rebase. Keep the input queued
        // for frontier accounting, but leave the replicated dead object fixed.
        if object.hull <= 0 {
            return;
        }
        let frame = cg_core::OracleControlFrame::new(record);
        let control = frame.physics_control_frame();
        self.prediction_tick += 1;
        let mut dynamics = object.dynamics;
        let terrain_height = (environment.direct_height)(object.x as i32, object.z as i32);
        cg_core::helicopter_dynamics::integrate_airframe_with_wind(
            object,
            &mut dynamics,
            &control,
            self.prediction_tick,
            terrain_height,
            // Collision damage and object impulses are authority-only. The
            // positional ground clamp still runs inside the canonical core.
            false,
            environment.wind_x,
            environment.wind_z,
            &mut self.noise_rng,
            |angle| self.sin.sin(angle),
            |angle| self.sin.cos(angle),
            environment.contact_height,
            // Prediction carries no terrain-character probe, so contact is
            // classified as dry land exactly as it was before the water
            // distinction existed; authoritative water contact corrects
            // through the ordinary rebase.
            cg_core::helicopter_dynamics::CaseDTerrainContact::land(),
            None,
            &environment.vehicle,
        );
        // Target selection/solutions remain authoritative, but the positional
        // servos are deterministic once their commanded lanes are rebased.
        // Chasing them in prediction keeps the cannon reticle/gun articulation
        // moving at 60 Hz instead of stepping only when 10 Hz lane snapshots
        // arrive.
        cg_core::sim::chase_player_weapon_servos(&mut dynamics, environment.enhanced_rockets);
        object.dynamics = dynamics;
    }

    /// Rebase onto the authoritative ownship object and replay every input the
    /// server has not yet acknowledged. Returns correction evidence for the
    /// validation report. `continuous_frontier`/`edge_frontier` are the
    /// lane-carried applied-input frontiers at exactly `server_tick`: entries
    /// at or below them are already represented in the authoritative base.
    /// Retained entries replay their edge-bearing record when their edge
    /// sequence is still beyond the edge frontier — an unapplied actuator
    /// pulse must survive the rebase — and their continuous-only record once
    /// the server has applied the edge, so no actuator ever integrates twice.
    pub(crate) fn rebase(
        &mut self,
        authoritative: &cg_core::Object,
        server_tick: u64,
        continuous_frontier: u32,
        edge_frontier: u32,
        environment: &PredictionEnvironment<'_>,
        ground_seed: Option<GroundRebaseSeed>,
    ) -> ReconciliationReport {
        let old_predicted = self.predicted.clone();
        let identity_changed = old_predicted.as_ref().is_some_and(|old| {
            old.generation != authoritative.generation || old.alive != authoritative.alive
        });
        self.last_server_tick = self.last_server_tick.max(server_tick);
        self.prediction_tick = server_tick as i64;
        self.predicted = Some(authoritative.clone());
        // Ground drivetrain/turret lanes reseed from the replicated
        // articulation state before input replay, exactly like the object
        // body: the replay then advances them through the shared tick math.
        // A missing seed (helicopter lanes never carry one) leaves any
        // stale ground state harmless because the helicopter branch never
        // reads it.
        if let Some(seed) = ground_seed {
            let move_verb = self
                .ground
                .as_ref()
                .map(|ground| ground.ai_state.move_verb)
                .unwrap_or(cg_core::GroundMoveVerb::Trck);
            self.ground = Some(GroundPrediction {
                ai_state: cg_core::GroundAiState::prediction_seed(
                    move_verb,
                    seed.actual_speed,
                    seed.actual_turn,
                    seed.desired_turret_yaw,
                    seed.actual_turret_yaw,
                    seed.desired_turret_pitch,
                    seed.actual_turret_pitch,
                ),
                reverse_inverted: false,
                horizontal_radius: seed.horizontal_radius,
            });
        }
        while self
            .pending
            .front()
            .is_some_and(|pending| pending.seq <= continuous_frontier)
        {
            self.pending.pop_front();
        }
        let replayed_inputs = self.pending.len() as u32;
        let records: Vec<[u8; 8]> = self
            .pending
            .iter()
            .map(|pending| match pending.edge {
                Some((edge_seq, edge_record)) if edge_seq > edge_frontier => edge_record,
                _ => pending.record,
            })
            .collect();
        for record in records {
            self.integrate_record(record, environment);
        }

        let Some(new_predicted) = self.predicted.as_ref() else {
            return ReconciliationReport::default();
        };
        let Some(old_predicted) = old_predicted else {
            self.visual_error.clear();
            return ReconciliationReport {
                correction_distance: 0,
                correction_pitch: 0,
                correction_yaw: 0,
                correction_roll: 0,
                correction_angle_max: 0,
                replayed_inputs,
                snapped: true,
            };
        };

        let dx = wrapping_position_delta(old_predicted.x, new_predicted.x);
        let dz = wrapping_position_delta(old_predicted.z, new_predicted.z);
        let da = wrapping_position_delta(old_predicted.alt, new_predicted.alt);
        let correction_distance = horizontal_vertical_distance(dx, dz, da);
        let dpitch = wrapping_angle_delta(old_predicted.pitch, new_predicted.pitch);
        let dyaw = wrapping_angle_delta(old_predicted.yaw, new_predicted.yaw);
        let droll = wrapping_angle_delta(old_predicted.roll, new_predicted.roll);
        let max_component = dx.abs().max(dz.abs()).max(da.abs());
        let max_angle = dpitch.abs().max(dyaw.abs()).max(droll.abs());
        let snapped = identity_changed
            || max_component >= PREDICT_SNAP_DISTANCE
            || max_angle >= PREDICT_SNAP_ANGLE
            || (authoritative.hull <= 0) != (old_predicted.hull <= 0);
        if snapped {
            self.visual_error.clear();
            self.snaps += 1;
        } else {
            // Continuity is measured from the object as it was actually
            // presented, including the decayed residue of earlier
            // corrections. Using only the raw predicted body here discards
            // that residue and turns every routine 10 Hz rebase into a small
            // visible step even when the underlying prediction error is
            // already being smoothed correctly.
            let mut displayed_old = old_predicted.clone();
            displayed_old.x += i64::from(self.visual_error.x);
            displayed_old.z += i64::from(self.visual_error.z);
            displayed_old.alt += i64::from(self.visual_error.alt);
            displayed_old.pitch = displayed_old.pitch.wrapping_add(self.visual_error.pitch as u32);
            displayed_old.yaw = displayed_old.yaw.wrapping_add(self.visual_error.yaw as u32);
            displayed_old.roll = displayed_old.roll.wrapping_add(self.visual_error.roll as u32);
            self.visual_error.x = PredictionVisualError::cap_component(wrapping_position_delta(
                displayed_old.x,
                new_predicted.x,
            ));
            self.visual_error.z = PredictionVisualError::cap_component(wrapping_position_delta(
                displayed_old.z,
                new_predicted.z,
            ));
            self.visual_error.alt = PredictionVisualError::cap_component(wrapping_position_delta(
                displayed_old.alt,
                new_predicted.alt,
            ));
            self.visual_error.pitch = wrapping_angle_delta(displayed_old.pitch, new_predicted.pitch);
            self.visual_error.yaw = wrapping_angle_delta(displayed_old.yaw, new_predicted.yaw);
            self.visual_error.roll = wrapping_angle_delta(displayed_old.roll, new_predicted.roll);
        }
        self.corrections.push(correction_distance);
        if self.corrections.len() > 4096 {
            let excess = self.corrections.len() - 4096;
            self.corrections.drain(..excess);
        }
        ReconciliationReport {
            correction_distance,
            correction_pitch: dpitch,
            correction_yaw: dyaw,
            correction_roll: droll,
            correction_angle_max: max_angle,
            replayed_inputs,
            snapped,
        }
    }

    /// Advance only presentation smoothing. Called once per presented quantum,
    /// independent of whether a new network snapshot arrived.
    pub(crate) fn decay_visual_error(&mut self) {
        self.visual_error.decay();
    }

    /// Predicted ground articulation lanes in the wire lane order the view
    /// conversion consumes: steering, desired/actual turret yaw, and
    /// desired/actual turret pitch. The ownship presentation overrides the
    /// replicated lanes with these so the turret - and every camera glued
    /// to it - tracks input at prediction latency instead of stream rate.
    pub(crate) fn predicted_ground_articulation(&self) -> Option<(u32, u32, u32, i32, i32)> {
        self.ground.as_ref().map(|ground| {
            (
                ground.ai_state.steering_angle(),
                ground.ai_state.desired_turret_yaw,
                ground.ai_state.actual_turret_yaw,
                ground.ai_state.desired_turret_pitch,
                ground.ai_state.actual_turret_pitch,
            )
        })
    }
}

fn wrapping_position_delta(lhs: i64, rhs: i64) -> i32 {
    (lhs as i32).wrapping_sub(rhs as i32)
}

fn wrapping_angle_delta(lhs: u32, rhs: u32) -> i32 {
    lhs.wrapping_sub(rhs) as i32
}

fn horizontal_vertical_distance(dx: i32, dz: i32, da: i32) -> i64 {
    let x = i64::from(dx);
    let z = i64::from(dz);
    let a = i64::from(da);
    ((x * x + z * z + a * a) as f64).sqrt() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_environment() -> PredictionEnvironment<'static> {
        PredictionEnvironment {
            direct_height: &|_, _| 0,
            contact_height: &|_, _| 0,
            wind_x: 0,
            wind_z: 0,
            enhanced_rockets: false,
            vehicle: cg_core::VehicleProfile::COMANCHE,
            platform: cg_core::PlayerPlatform::COMANCHE,
            ground_lock_active: false,
        }
    }

    fn test_object() -> cg_core::Object {
        cg_core::Object {
            generation: 1,
            alive: true,
            behavior: cg_core::object::Behavior::Helicopter,
            unit: None,
            x: 0,
            z: 0,
            alt: 0xe57fc,
            flags: cg_core::object_flags::VALID,
            damage: 0,
            hull: 100,
            age: 0,
            vx: 0,
            vz: 0,
            vy: 0,
            pitch: 0,
            yaw: 0,
            roll: 0,
            rotor: 0,
            blast_radius: 0,
            dynamics: cg_core::helicopter_dynamics::HelicopterDynamics::default(),
        }
    }

    #[test]
    fn input_integrates_on_push_without_network_tick() {
        let environment = flat_environment();
        let mut predictor = OwnshipPredictor::new();
        let authoritative = test_object();
        predictor.rebase(&authoritative, 0, 0, 0, &environment, None);
        let before = predictor.predicted_object().unwrap().clone();
        let mut record = [0u8; 8];
        record[3] = 0xff;
        predictor.push_input(1, record, &environment);
        let after = predictor.predicted_object().unwrap();
        assert_ne!(before.dynamics.collective_eff, after.dynamics.collective_eff);
        assert_eq!(predictor.pending_input_count(), 1);
    }

    #[test]
    fn dead_ownship_input_is_queued_without_live_airframe_integration() {
        let environment = flat_environment();
        let mut predictor = OwnshipPredictor::new();
        let mut authoritative = test_object();
        authoritative.hull = 0;
        predictor.rebase(&authoritative, 0, 0, 0, &environment, None);
        let before = predictor.predicted_object().unwrap().clone();
        let mut record = [0u8; 8];
        record[3] = 0xff;
        predictor.push_input(1, record, &environment);
        let after = predictor.predicted_object().unwrap();
        assert_eq!(after.x, before.x);
        assert_eq!(after.z, before.z);
        assert_eq!(after.alt, before.alt);
        assert_eq!(after.pitch, before.pitch);
        assert_eq!(
            after.dynamics.collective_eff, before.dynamics.collective_eff,
            "dead wreck prediction must not run the live-airframe integrator"
        );
        assert_eq!(predictor.pending_input_count(), 1);
    }

    #[test]
    fn prediction_chases_rebased_weapon_servos_every_input_quantum() {
        let environment = flat_environment();
        let mut predictor = OwnshipPredictor::new();
        let mut authoritative = test_object();
        authoritative.dynamics.gun_elevation = 0;
        authoritative.dynamics.desired_gun_elevation = 0x20_0000;
        predictor.rebase(&authoritative, 0, 0, 0, &environment, None);
        predictor.push_input(1, [0u8; 8], &environment);
        assert_eq!(
            predictor.predicted_object().unwrap().dynamics.gun_elevation,
            0x10_0000,
            "the oracle in-band positional servo closes half its error per predicted quantum"
        );
    }

    #[test]
    fn acked_inputs_are_not_replayed_twice() {
        let environment = flat_environment();
        let mut predictor = OwnshipPredictor::new();
        let authoritative = test_object();
        predictor.rebase(&authoritative, 0, 0, 0, &environment, None);
        let mut record = [0u8; 8];
        record[3] = 0xff;
        predictor.push_input(1, record, &environment);
        predictor.push_input(1, record, &environment);
        assert_eq!(predictor.pending_input_count(), 1);
        let report = predictor.rebase(&authoritative, 1, 1, 1, &environment, None);
        assert_eq!(report.replayed_inputs, 0);
        assert_eq!(predictor.pending_input_count(), 0);
    }

    #[test]
    fn rebase_preserves_existing_visual_smoothing_residue() {
        let environment = flat_environment();
        let mut predictor = OwnshipPredictor::new();
        let mut authoritative = test_object();
        predictor.rebase(&authoritative, 0, 0, 0, &environment, None);
        let mut predicted = predictor.predicted.take().expect("initial rebase creates prediction");
        predicted.x = 100;
        predictor.predicted = Some(predicted);
        predictor.visual_error.x = 20;
        authoritative.x = 90;

        let report = predictor.rebase(&authoritative, 1, 0, 0, &environment, None);

        assert!(!report.snapped);
        assert_eq!(
            predictor.visual_error().x,
            30,
            "the presented old position (100 + 20 residue) must remain continuous at the new 90"
        );
    }

    #[test]
    fn unapplied_edge_survives_rebase_and_applied_edge_is_not_replayed() {
        let environment = flat_environment();
        // Byte 6 bit 0x01 is the one-shot gear actuator pulse. The shared
        // integrator steps the gear rail when the pulse bit is present, so
        // the rail state is physical evidence of which record was replayed.
        let mut edge_record = [0u8; 8];
        edge_record[6] = 0x01;
        let continuous = cg_netproto::continuous_part(edge_record);
        assert_ne!(edge_record, continuous, "the gear pulse is edge content");

        // Scenario A: the snapshot's edge frontier has NOT covered the pulse.
        // The rebase base cannot contain the actuator effect, so the replay
        // must use the edge-bearing record: the rail moves off its base.
        let mut unapplied = OwnshipPredictor::new();
        let base = test_object();
        unapplied.rebase(&base, 0, 0, 0, &environment, None);
        unapplied.push_input(1, [0u8; 8], &environment);
        unapplied.push_input_with_edge(2, continuous, Some((1, edge_record)), &environment);
        unapplied.rebase(&base, 1, 1, 0, &environment, None);
        let unapplied_gear = unapplied.predicted_object().unwrap().dynamics.gear_channel;

        // Scenario B: the edge frontier HAS covered the pulse. The
        // authoritative base already carries the actuator effect; replaying
        // the edge record again would double-apply it, so the replay must use
        // the continuous-only record and the rail stays at its base value.
        let mut applied = OwnshipPredictor::new();
        applied.rebase(&base, 0, 0, 0, &environment, None);
        applied.push_input(1, [0u8; 8], &environment);
        applied.push_input_with_edge(2, continuous, Some((1, edge_record)), &environment);
        applied.rebase(&base, 1, 1, 1, &environment, None);
        let applied_gear = applied.predicted_object().unwrap().dynamics.gear_channel;

        assert_ne!(
            unapplied_gear, base.dynamics.gear_channel,
            "an edge the server has not applied must survive the rebase"
        );
        assert_eq!(
            applied_gear, base.dynamics.gear_channel,
            "an edge the server has applied must not integrate twice"
        );
    }

    #[test]
    fn successive_rebases_before_edge_application_do_not_multiply_the_pulse() {
        let environment = flat_environment();
        let mut edge_record = [0u8; 8];
        edge_record[6] = 0x01;
        let continuous = cg_netproto::continuous_part(edge_record);
        let base = test_object();
        let mut predictor = OwnshipPredictor::new();
        predictor.rebase(&base, 0, 0, 0, &environment, None);
        predictor.push_input_with_edge(1, continuous, Some((1, edge_record)), &environment);
        predictor.rebase(&base, 1, 0, 0, &environment, None);
        let after_first = predictor.predicted_object().unwrap().dynamics.gear_channel;
        predictor.rebase(&base, 2, 0, 0, &environment, None);
        let after_second = predictor.predicted_object().unwrap().dynamics.gear_channel;
        // Each rebase resets to the same edgeless base before replaying, so
        // repeated rebases while the edge is still unapplied must converge to
        // the same single-application result rather than accumulating pulses.
        assert_eq!(after_first, after_second);
        assert_ne!(after_first, base.dynamics.gear_channel);
    }

    #[test]
    fn large_rebase_discontinuity_snaps_visual_error() {
        let environment = flat_environment();
        let mut predictor = OwnshipPredictor::new();
        let mut authoritative = test_object();
        predictor.rebase(&authoritative, 0, 0, 0, &environment, None);
        authoritative.x += i64::from(PREDICT_SNAP_DISTANCE + 1);
        let report = predictor.rebase(&authoritative, 1, 0, 0, &environment, None);
        assert!(report.snapped);
        assert_eq!(predictor.visual_error().x, 0);
        assert_eq!(predictor.snap_count(), 1);
    }

    fn ground_test_profile() -> cg_core::vehicle::GroundVehicleProfile {
        let degrees = cg_mission::oracle_angle_degrees;
        let max_forward_speed = cg_core::vehicle::ground_speed_mph(30);
        cg_core::vehicle::GroundVehicleProfile {
            model_asset: "TEST.AI",
            dead_model_asset: "DEADTEST.AI",
            move_verb: "TNK2",
            chassis: cg_core::vehicle::GroundChassisKind::Tracked,
            hull_override: Some(30),
            drive: cg_core::vehicle::GroundDriveProfile {
                max_forward_speed,
                max_reverse_speed: cg_core::vehicle::ground_speed_mph(10),
                acceleration: (max_forward_speed / 60).max(1),
                brake_deceleration: (max_forward_speed / 20).max(1),
                coast_deceleration: (max_forward_speed / 240).max(1),
                steering_rate: degrees(1) as i32,
                steering_angle_limit: (degrees(1) / 2) as i32,
                pivot_steering: true,
                invert_reverse_steering: true,
            },
            turret: Some(cg_core::vehicle::GroundTurretProfile {
                yaw_min: None,
                yaw_max: None,
                pitch_min: -(degrees(10) as i32),
                pitch_max: degrees(20) as i32,
                pitch_min_side: None,
                gun_rest_elevation: 0,
                yaw_trim_rate: degrees(1) as i32,
                pitch_trim_rate: (degrees(1) / 2) as i32,
                lock_on_rate: degrees(2) as i32,
                center_rate: degrees(2) as i32,
            }),
            scan: cg_core::vehicle::GroundScanProfile::STANDARD,
            weapons: &[],
            collision_damage_scale: cg_core::vehicle::FIXED_ONE,
            camera_height: 0,
            camera_forward: 0,
            camera_eye_lift: None,
            chase_distance: 0,
            max_zoom_x100: 173,
            loadout: None,
        }
    }

    fn ground_environment() -> PredictionEnvironment<'static> {
        PredictionEnvironment {
            direct_height: &|_, _| 0,
            contact_height: &|_, _| 0,
            wind_x: 0,
            wind_z: 0,
            enhanced_rockets: false,
            vehicle: cg_core::VehicleProfile::COMANCHE,
            platform: cg_core::vehicle::PlayerPlatform::Ground(ground_test_profile()),
            ground_lock_active: false,
        }
    }

    fn ground_object() -> cg_core::Object {
        let mut object = test_object();
        object.behavior = cg_core::object::Behavior::Vehicle;
        object.alt = 0;
        object
    }

    fn ground_seed() -> GroundRebaseSeed {
        GroundRebaseSeed {
            actual_speed: 0,
            actual_turn: 0,
            desired_turret_yaw: 0,
            actual_turret_yaw: 0,
            desired_turret_pitch: 0,
            actual_turret_pitch: 0,
            horizontal_radius: 100,
        }
    }

    fn ground_record(input: cg_core::vehicle::GroundControlInput) -> [u8; 8] {
        let mut frame = cg_core::OracleControlFrame::default();
        frame.set_ground_control_input(input);
        frame.bytes
    }

    #[test]
    fn ground_ownship_predicts_drive_and_turret_at_input_latency() {
        let environment = ground_environment();
        let mut predictor = OwnshipPredictor::new();
        predictor.rebase(&ground_object(), 0, 0, 0, &environment, Some(ground_seed()));
        // Throttle-only input must advance the hull immediately on push,
        // without waiting for any network tick - the core prediction
        // contract the input-delay fallback never had.
        let drive = ground_record(cg_core::vehicle::GroundControlInput {
            throttle: 512,
            ..Default::default()
        });
        for seq in 1..=60u32 {
            predictor.push_input(seq, drive, &environment);
        }
        let object = predictor.predicted_object().unwrap();
        assert!(
            object.x != 0 || object.z != 0,
            "tracked forward throttle must displace the hull at input latency"
        );
        // Manual turret trim integrates bit-exactly and the servo chase
        // slews the actual angles behind the desired ones.
        let slew = ground_record(cg_core::vehicle::GroundControlInput {
            turret_yaw: 512,
            ..Default::default()
        });
        for seq in 61..=90u32 {
            predictor.push_input(seq, slew, &environment);
        }
        let (_, desired_yaw, actual_yaw, _, _) = predictor
            .predicted_ground_articulation()
            .expect("ground articulation is predicted");
        assert_ne!(desired_yaw, 0, "turret trim must integrate immediately");
        assert_ne!(actual_yaw, 0, "the servo chase must follow the trim");
    }

    #[test]
    fn ground_rebase_reseeds_articulation_before_replay() {
        let environment = ground_environment();
        let mut predictor = OwnshipPredictor::new();
        predictor.rebase(&ground_object(), 0, 0, 0, &environment, Some(ground_seed()));
        let slew = ground_record(cg_core::vehicle::GroundControlInput {
            turret_yaw: 512,
            ..Default::default()
        });
        predictor.push_input(1, slew, &environment);
        // A rebase carrying a rotated turret reseeds the servo lanes; the
        // still-unacked trim input replays on top, so the result is the
        // seed plus one input's worth of trim - never the pre-rebase drift.
        let mut seed = ground_seed();
        seed.desired_turret_yaw = 0x1000_0000;
        seed.actual_turret_yaw = 0x1000_0000;
        predictor.rebase(&ground_object(), 1, 0, 0, &environment, Some(seed));
        let (_, desired_yaw, actual_yaw, _, _) = predictor
            .predicted_ground_articulation()
            .expect("ground articulation is predicted");
        assert!(
            desired_yaw >= 0x1000_0000,
            "replayed trim may only add to the reseeded angle"
        );
        assert!(
            desired_yaw < 0x1000_0000 + 0x0800_0000,
            "the reseed must dominate the prediction, not the pre-rebase drift"
        );
        assert!(actual_yaw >= 0x1000_0000);
    }

    #[test]
    fn ground_lock_mode_skips_manual_trim_integration() {
        let mut environment = ground_environment();
        let mut predictor = OwnshipPredictor::new();
        predictor.rebase(&ground_object(), 0, 0, 0, &environment, Some(ground_seed()));
        // While a lock is held the desired angles belong to the
        // authoritative tracking baseline, so trim input must not slew the
        // prediction - it applies only after server round-trip.
        environment.ground_lock_active = true;
        let slew = ground_record(cg_core::vehicle::GroundControlInput {
            turret_yaw: 512,
            ..Default::default()
        });
        for seq in 1..=30u32 {
            predictor.push_input(seq, slew, &environment);
        }
        let (_, desired_yaw, _, _, _) = predictor
            .predicted_ground_articulation()
            .expect("ground articulation is predicted");
        assert_eq!(desired_yaw, 0, "locked turrets chase the authoritative baseline only");
    }
}
