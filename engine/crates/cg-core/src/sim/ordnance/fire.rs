use super::*;
use crate::object::object_flags;

const FIRE_QUANTA_MASK: u32 = 15;
const BAY_RAIL_STEP: i32 = 1 << 24;
pub(in crate::sim) const BAY_RAIL_LIMIT: u32 = 1 << 30;
const GEAR_CHANNEL_STEP: i32 = 1 << 24;
const GEAR_CHANNEL_LIMIT: i32 = 5 << 28;
const GEAR_OFFSET_SCALE_NUMERATOR: u64 = 491_517;
const GEAR_OFFSET_INTERCEPT: i32 = (12 << 16) - 3;

/// Deterministic cadence window for one cannon mount. This is the oracle's
/// absolute-tick phase accumulator generalized by the mount's own rate scale
/// and phase offset. At scale 1.0 and offset zero the crossing lands exactly
/// on the oracle's every-8-tick cannon gate.
fn cannon_mount_cadence_window(
    object_phase_tick: i64,
    mount: &crate::vehicle::CannonMountProfile,
) -> bool {
    let rof_scale = i64::from(mount.rof_scale);
    let cadence_period = 8 * i64::from(crate::vehicle::FIXED_ONE);
    let phase_offset = cadence_period * i64::from(mount.cadence_phase_offset) / 256;
    let phase_now = object_phase_tick * rof_scale + phase_offset;
    let phase_prev = (object_phase_tick - 1) * rof_scale + phase_offset;
    phase_now / cadence_period != phase_prev / cadence_period
}

/// Whether any mount in the vehicle's cannon battery reaches a cadence
/// window at `object_phase_tick`. This pure calculation is exported for
/// presentation-only thin-client trigger feedback; authoritative fire
/// acceptance still consumes the concrete mount selection below.
pub fn cannon_fire_cadence_window(
    vehicle: &crate::vehicle::VehicleProfile,
    active_mount: usize,
    object_phase_tick: i64,
) -> bool {
    eligible_cannon_mount(vehicle, active_mount, object_phase_tick).is_some()
}

/// Pick the single mount eligible to fire this tick. Alternating batteries
/// normally stagger their windows by phase; if independently tuned clocks
/// coincide, mount order is the deterministic tiebreak. Side-exclusive
/// batteries consult only the fire-control-selected active side.
fn eligible_cannon_mount(
    vehicle: &crate::vehicle::VehicleProfile,
    active_mount: usize,
    object_phase_tick: i64,
) -> Option<(usize, crate::vehicle::CannonMountProfile)> {
    let mount_count = vehicle.cannon_mount_count();
    if vehicle.cannon_battery_mode == crate::vehicle::CannonBatteryMode::SideExclusive {
        let index = active_mount.min(mount_count - 1);
        return vehicle
            .cannon_mount(index)
            .filter(|mount| cannon_mount_cadence_window(object_phase_tick, mount))
            .map(|mount| (index, mount));
    }
    (0..mount_count)
        .filter_map(|index| {
            vehicle
                .cannon_mount(index)
                .filter(|mount| cannon_mount_cadence_window(object_phase_tick, mount))
                .map(|mount| (index, mount))
        })
        .next()
}

impl Sim {
    /// Player weapon dispatch at the player object's position in the
    /// ascending object scan. Oracle `sim_frame_step` invokes the PLYR tick
    /// through the same per-slot behavior-vector loop as NPC objects, so the
    /// fire quanta, rail machine, ammunition side effects, and constructors
    /// are interleaved with lower/higher-slot object behavior rather than
    /// batched before or after the scan. `player_snapshot` preserves the
    /// pre-integration launcher position/velocity lanes already modeled by
    /// the split caseD integrator; attitude-only rocket channels are refreshed
    /// from the fire-gate snapshot immediately before construction below.
    pub(in crate::sim) fn process_player_weapon_fire(
        &mut self,
        trigger_events: u32,
        trigger_held: bool,
        stores_toggle: bool,
        player_id: Option<ObjectId>,
        player_snapshot: Option<&crate::object::Object>,
        collision_snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    ) -> Option<(
        crate::object::Object,
        Option<MissileState>,
        // Raw attachment triple plus the pre-integration launcher position
        // for ordnance classes whose 00428b71 mount evaluation runs at the
        // post-attitude-update dispatch point (rockets/guided). Cannon reads
        // the earlier aa190 cache and carries `None`.
        Option<([i32; 3], i64, i64, i64)>,
        // Enhanced-rocket launch lock: the firing lane's `current_target`
        // ObjectId (index + generation) captured at acceptance. `None` for
        // every other class and whenever `enhanced_rockets` is off.
        Option<ObjectId>,
        // Cannon mount index carried temporarily to dispatch-time attitude
        // correction. Non-cannon classes always carry `None`.
        Option<u8>,
    )> {
        // ---- Oracle fire-input processing (weapon-fire-spec §4).
        // Fire quanta accumulate modulo 16 from input EVENTS, independently
        // of the trigger-held level. Ordnance repetition is quantum-driven:
        // there is no rocket/missile periodic mask and no refire cooldown.
        // The quanta are sticky until their weapon-specific consumer, so an
        // event arriving between cannon cadence windows still fires at the
        // next window even if the physical trigger has already been released.
        self.fire_quanta = (self.fire_quanta + trigger_events) & FIRE_QUANTA_MASK;
        if self.radio_message_countdown != 0 {
            self.radio_message_countdown -= 1;
        }
        // Manual bay actuation is the same one-tick control-byte pulse the
        // weapon-fire path uses: it only latches the persistent animation
        // state; endpoint direction reversal belongs to the rail machine.
        // Aircraft without an internal bay have no doors to actuate.
        if stores_toggle && self.player_vehicle.internal_bay {
            self.rail_animating = true;
        }
        // Stores-rail animation (§5): while control bit 0x04 is set the
        // rail steps ±0x01000000 per tick, clamped to the unsigned
        // 0..0x40000000 domain; hitting an endpoint reverses the next
        // travel direction and clears the animation bit.
        if self.rail_animating {
            let step = if self.rail_reversing { -BAY_RAIL_STEP } else { BAY_RAIL_STEP };
            let next_rail = self.stores_rail.wrapping_add(step as u32);
            if next_rail <= BAY_RAIL_LIMIT {
                self.stores_rail = next_rail;
            } else {
                self.rail_reversing = !self.rail_reversing;
                self.rail_animating = false;
            }
        }
        // Class selection for the tick: a nonzero pending hardpoint byte
        // supplies the class even with the trigger quantum cleared - the
        // increment/decrement pair retries the pending class once per tick.
        let mut class = self.selected_weapon;
        if let Some(pending) = self.pending_hardpoint.take() {
            class = pending;
            self.fire_quanta = (self.fire_quanta + 1) & FIRE_QUANTA_MASK;
        }
        // Weapon-category tuning mutes the selected class at acceptance.
        // Every human helicopter lane shares the player profile; the wingman
        // command channel is not a weapon and is never muted.
        let class_muted = weapon_toggle::for_weapon_slot(class)
            .map(|bit| {
                self.tuning.player.weapon_disabled(bit)
                    || self.player_vehicle.disabled_weapons & bit != 0
            })
            .unwrap_or(false);
        let mut projectile_spawn = None;
        // Cannon branch (§4 cadence): selected class zero, no periodic
        // mask other than the byte-exact (tick & 7) == 0 outer gate;
        // trigger-held bit 0x80 substitutes for quanta. Once those two
        // tests pass the oracle clears ALL low-nibble fire quanta before
        // serviceability or ammunition are inspected, so damaged/empty
        // attempts still consume the queued trigger events. The cadence
        // tick is the oracle mission tick: the oracle increments at frame
        // top while this sim increments at the tail of `step`, so the
        // object-phase tick here is self.tick + 1 (same compensation as
        // the wind update and the wingman decision cadence).
        let object_phase_tick = self.tick + 1;
        // Cannon cadence window: the oracle gate is the byte-exact
        // `(tick & 7) == 0` every-8-tick clock. The vehicle profile's
        // rate-of-fire scale compresses/stretches that spacing by phase
        // accumulation against the absolute tick: a window opens whenever
        // `floor(tick * scale / 8)` increments. At the stock scale of 1.0
        // the crossing lands exactly on the oracle's multiples of 8, so
        // stock behavior is bit-identical; scales above 1 fire in tighter
        // windows, below 1 in sparser ones. At most one shot is accepted
        // per tick regardless of how many windows a very fast scale
        // crosses.
        let active_cannon_mount = player_snapshot
            .map(|player| usize::from(player.dynamics.active_cannon_mount))
            .unwrap_or(0);
        let cannon_fire_mount = eligible_cannon_mount(
            &self.player_vehicle,
            active_cannon_mount,
            object_phase_tick,
        );
        let cannon_serviceability = player_id
            .and_then(|id| self.objects.get(id))
            .map(|player| player.dynamics.armament_health)
            .unwrap_or(0);
        if class == WeaponSlot::Cannon
            && !class_muted
            && cannon_fire_mount.is_some()
            && (self.fire_quanta != 0 || trigger_held)
        {
            self.fire_quanta = 0;
            if !(cannon_serviceability > 0
                && (cannon_serviceability > 5 || object_phase_tick & 49 == 0)
                && self.weapons.cannon != 0)
            {
                // A failed serviceability/ammunition attempt ends here; the
                // quantum clear above is the byte-visible side effect.
            } else {
            let (cannon_mount_index, cannon_mount) = cannon_fire_mount
                .unwrap_or((0, self.player_vehicle.primary_cannon_mount()));
            // Oracle odd-count defect: subtracting two preserves parity, so
            // odd counts never reach the zero test - mirrored exactly by
            // plain subtraction here. The `infinite_ammo` lobby modifier
            // freezes the store without disturbing the spawn. Multi-mount
            // batteries still use one shared pool: each firing mount spends
            // its own configured rounds-per-shot from that pool.
            if !self.infinite_ammo() {
                self.weapons.cannon -= cannon_mount.rounds_per_shot;
            }
            let spawn_snapshot = player_snapshot.map(|player| {
                let servos = player.dynamics.cannon_servos(cannon_mount_index);
                let gun_pitch = player
                    .pitch
                    .wrapping_add(servos.elevation as u32);
                let gun_yaw = player
                    .yaw
                    .wrapping_add(servos.azimuth as u32);
                let gun_roll = player.roll;
                let (impulse_x, impulse_z, impulse_y) = cg_mission::rotate_roll_pitch_yaw(
                    0,
                    -BULLET_IMPULSE,
                    0,
                    cg_mission::TransformEntry { pitch: gun_pitch, roll: gun_roll, yaw: gun_yaw },
                );
                // Oracle acceptance copies the precomputed aa190/aa1b8/aa1e0
                // mount position into the constructor globals. That cache is
                // rewritten earlier in the same pre-integration player tick,
                // so evaluating the byte-exact BODY attachment transform here
                // consumes the same position. Gun servo angles articulate only
                // projectile attitude, never this mount position.
                let (mount_x, mount_z, mount_alt) =
                    cannon_mount_position(player, &cannon_mount);
                (
                    mount_x,
                    mount_z,
                    mount_alt,
                    player.vx,
                    player.vz,
                    player.vy,
                    gun_pitch,
                    gun_yaw,
                    gun_roll,
                    impulse_x,
                    impulse_z,
                    impulse_y,
                    servos.elevation,
                    servos.azimuth,
                )
            });
            if let Some((
                spawn_x,
                spawn_z,
                spawn_alt,
                launcher_vx,
                launcher_vz,
                launcher_vy,
                gun_pitch,
                gun_yaw,
                gun_roll,
                impulse_x,
                impulse_z,
                impulse_y,
                servo_pitch,
                servo_yaw,
            )) = spawn_snapshot
            {
                // Oracle cannon acceptance writes DAT_004a6d80[obj] = 4 in
                // the same dispatch block as recoil/projectile construction.
                // The dynamic detection-radius formula reads the byte later
                // in the same caseD object tick, so the signature grows
                // immediately rather than one scan later.
                self.cannon_signature_timer = 4;
                // Recoil is applied to the launcher before the projectile is
                // linked: attitude kick from the gun elevation servo and yaw-rate
                // kick from azimuth, exactly the two byte-decoded terms.
                if let Some(player) = player_id.and_then(|id| self.objects.get_mut(id)) {
                    player.pitch = player.pitch.wrapping_sub((servo_pitch >> 6) as u32);
                    player.dynamics.yaw_rate = player
                        .dynamics
                        .yaw_rate
                        .wrapping_add(servo_yaw >> 11);
                }
                projectile_spawn = Some((crate::object::Object {
                    generation: 0,
                    alive: true,
                    behavior: crate::object::Behavior::Bullet,
                    unit: None,
                    x: spawn_x,
                    z: spawn_z,
                    alt: spawn_alt,
                    // Constructor 004a8bee copies the bullet template's
                    // +0xAD flags byte verbatim: 0x05 = active instance +
                    // neighbor-scan candidate (c1m4 capture: every spawned
                    // bullet carries 0x05). The 0x10 air-goal bit is a
                    // victim-side template flag, not an ordnance spawn bit.
                    flags: object_flags::VALID | object_flags::ORDNANCE,
                    damage: 0,
                    // The player vehicle's cannon payload - oracle
                    // BULLET_PAYLOAD=3 for the Comanche verbatim.
                    hull: cannon_mount.payload,
                    age: 0,
                    vx: (launcher_vx >> 1) + i64::from(impulse_x),
                    vz: (launcher_vz >> 1) + i64::from(impulse_z),
                    vy: (launcher_vy >> 1) + i64::from(impulse_y),
                    pitch: gun_pitch,
                    yaw: gun_yaw,
                    roll: gun_roll,
                    rotor: 0,
                    blast_radius: 0,
                    dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
                }, None, None, None, Some(cannon_mount_index as u8)));
                // The byte-decoded player class-0 constructor has no
                // positional spawn-time report: the oracle ownship report is
                // the flat frontend voice. Networked players still need one
                // another's fire as a world report, so multiplayer epochs add
                // a deterministic presentation event sourced to the firing
                // lane. Single-player construction keeps this oracle output
                // lane empty.
                if self.player_slots.len() >= 2 {
                    let (sound_number, range_class) = self.player_vehicle.cannon_positional_sound();
                    self.positional_sound_events.push(PositionalSoundEvent {
                        spec: PositionalSoundSpec { sound_number, range_class },
                        x: spawn_x,
                        z: spawn_z,
                        alt: spawn_alt,
                        source: player_id,
                    });
                }
            }
            }
        }
        // Artillery dispatch (oracle 004a7ec0/004aaaef class-4 branch at
        // 004abaed..004abb18): unlike the internal ordnance classes,
        // acceptance requires a nonnegative current-target link. The firing
        // position is the owner target-tracking cache, whose stale triple
        // deliberately survives lock loss. One quantum is consumed by every
        // dispatch attempt; the target link and nonzero byte ammunition are
        // the only acceptance gates. Neither the radio/message cooldown nor
        // any active-strike state is inspected, so overlapping strikes are
        // legal on consecutive quanta.
        if self.fire_quanta != 0 && class == WeaponSlot::Artillery && !class_muted {
            self.fire_quanta = (self.fire_quanta.wrapping_sub(1)) & FIRE_QUANTA_MASK;
            let artillery_rounds = self.weapons.artillery as u8;
            if self.current_target.is_some() && artillery_rounds != 0 {
                // DAT_004a5580[obj] is a byte lane: nonzero accepts, then the
                // oracle `dec byte` consumes one unit with 8-bit wraparound.
                // `infinite_ammo` freezes that byte without touching the
                // dispatch side effects.
                if !self.infinite_ammo() {
                    self.weapons.artillery = artillery_rounds.wrapping_sub(1) as i64;
                }
                // Constructor 004ac9f8 writes DAT_004ac9f0 only when its
                // radio/voice prelude is eligible, then spawns the controller
                // unconditionally. The byte decode gates that prelude on a
                // zero cooldown, copilot byte DAT_00436222 equal to zero, and
                // no active trigger/instructor sample in the mixer voices.
                // The lane remains non-authoritative for fire acceptance and
                // tracks only the oracle's 300-tick launch-report cadence.
                if self.radio_message_countdown == 0
                    && self.copilot_byte == 0
                    && !self.instructor_mixer_voice_active
                {
                    self.radio_message_countdown = ARTILLERY_RADIO_REPORT_TICKS;
                    self.direct_voice_events.push(DirectVoiceEvent::ArtilleryLaunchReport);
                }
                // Constructor 004ac9f8 consumes no master-RNG draws: its
                // launch report plays through the direct non-positional
                // sound_play voice (sound 0x14) followed by two queued
                // samples, none of which touches the positional pitch-draw
                // helper, and object allocation 004a7e37 is RNG-free.
                if let Some(id) = self.try_spawn_effect_object(crate::object::Object {
                    generation: 0,
                    alive: true,
                    behavior: crate::object::Behavior::Effect,
                    unit: None,
                    x: self.owner_target_tracking.x,
                    z: self.owner_target_tracking.z,
                    alt: self.owner_target_tracking.y,
                    // Oracle constructor 004ac9f8 writes flags byte 1 even
                    // though the controller has no public visual shape.
                    flags: 1,
                    damage: 0,
                    hull: 50,
                    age: 0,
                    vx: ARTILLERY_INITIAL_DELAY_TICKS,
                    vz: ARTILLERY_RECURRENCE_COUNT,
                    vy: 0,
                    pitch: 0,
                    yaw: 0,
                    roll: 0,
                    rotor: EFFECT_ROLE_ARTILLERY_SPAWNER,
                    blast_radius: 0,
                    dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
                }) {
                    if let Some(player_id) = player_id {
                        self.ordnance_owners
                            .insert(object_key(id.index, id.generation), player_id.index);
                    }
                }
            }
        }
        // Class-5 team handoff (weapon-fire-spec §8). One input quantum is
        // consumed by the common class-4/5/ordnance dispatch, but no wingman
        // ammunition, projectile, or controller exists. The target-slot
        // assignment intentionally happens before self/health/radio rejection
        // in the oracle; consumption is the WING move tick's responsibility.
        if self.fire_quanta != 0 && class == WeaponSlot::Wingman {
            self.fire_quanta = (self.fire_quanta.wrapping_sub(1)) & FIRE_QUANTA_MASK;
            if let Some(target_id) = self.current_target {
                let target_slot = i64::from(target_id.index);
                if target_slot != self.wingman_handoff_target {
                    // Byte-exact ordering: the global handoff lane is updated
                    // before self-target, wingman-health, cooldown, and voice-
                    // queue rejection tests. A rejected first attempt therefore
                    // still becomes the previous-handoff value.
                    self.wingman_handoff_target = target_slot;
                    let wingman = self.operative_wingman_id();
                    let self_target =
                        wingman.is_some_and(|wingman| wingman.index == target_id.index);
                    let wingman_alive = wingman
                        .and_then(|id| self.objects.get(id))
                        .is_some_and(|object| object.hull > 0);
                    if !self_target
                        && wingman_alive
                        && self.radio_message_countdown == 0
                        && !self.instructor_mixer_voice_active
                    {
                        self.radio_message_countdown = WINGMAN_HANDOFF_REPORT_TICKS;
                        self.direct_voice_events
                            .push(DirectVoiceEvent::WingmanHandoffAcknowledge);
                    }
                }
            }
        }
        // Ordnance dispatch (§4/§6): one quantum consumed per tick; no
        // target-lock validity test exists for classes 1/2/3/6.
        if self.fire_quanta != 0
            && !class_muted
            && matches!(class, WeaponSlot::Rockets | WeaponSlot::Stingers | WeaponSlot::Hellfires | WeaponSlot::Sidewinders)
        {
            self.fire_quanta = (self.fire_quanta.wrapping_sub(1)) & FIRE_QUANTA_MASK;
            // Oracle ordnance acceptance shares one hardpoint prelude for
            // rockets, Stingers, Hellfires, and Sidewinders: the parity byte
            // is toggled before the rail gate. Attachment rotation runs only
            // after that gate accepts (or EFAMS bypasses it); closed-rail
            // retries and dry-fire attempts both consume the toggle.
            // The player vehicle generalizes the boolean parity to a mod-N
            // counter across the airframe's hardpoint count; the stock count
            // of two reproduces the oracle parity sequence 1,0,1,0 exactly.
            let hardpoint_count = u32::from(self.player_vehicle.hardpoint_count).max(1);
            self.hardpoint_counter = (self.hardpoint_counter + 1) % hardpoint_count;
            // EFAMS is an airframe capability as well as a loadout boundary:
            // aircraft that cannot carry the external rails never bypass the
            // bay gate or use the external attachments.
            let efams_bypass = self.efams
                && self.player_vehicle.efams_capable
                && class == WeaponSlot::Hellfires;
            // Aircraft without an internal bay carry their stores externally:
            // no doors to wait for, so ordnance dispatches immediately. The
            // cost is permanent exposure in the detection-signature formula.
            let bayless_bypass = !self.player_vehicle.internal_bay;
            if self.stores_rail < BAY_RAIL_LIMIT && !efams_bypass && !bayless_bypass {
                // Rail below maximum: animate the bay open, clear the fire
                // nibble and latch the class in the pending hardpoint byte.
                // The launch proceeds on the first open-rail processing tick.
                self.rail_animating = true;
                self.fire_quanta = 0;
                self.pending_hardpoint = Some(class);
            } else if self.weapons.ammunition(class) > 0 {
                if !self.infinite_ammo() {
                    *self.weapons.ammunition_mut(class) -= 1;
                }
                if let Some(player) = player_snapshot {
                    // The launch counter indexes the vehicle profile's
                    // station table directly: two bay rails on the Comanche
                    // (oracle-exact), four pylons on the Apache. EFAMS fire
                    // keeps the oracle's two-position external table.
                    let rail_index = self.hardpoint_counter as usize;
                    let attachment = if efams_bypass {
                        efams_ordnance_attachment(&self.player_vehicle, rail_index, self.player_theater)
                    } else {
                        internal_ordnance_attachment(&self.player_vehicle, rail_index, self.player_theater)
                    };
                    let spawn_position = ordnance_hardpoint_position(player, attachment);
                    if class == WeaponSlot::Rockets {
                        // Oracle ROCK spawn (FUN_004a8df9, spec §9.5c): the rocket
                        // inherits launcher velocity UNHALVED with no forward
                        // impulse - all acceleration comes from the tick thrust.
                        // Launcher attitude plus the live rocket fire-control
                        // elevation offset (00480d80 + 00476d80) is copied so
                        // thrust integration is aimed from the first integration
                        // tick. The player dispatch at 004abcb9 does not clear
                        // 00476d80; the clearing call at 0045abca belongs to an
                        // AI gun emplacement, not PLYR.
                        // Enhanced rockets consume the same live fire-control
                        // offsets as stock, bounded to ±1.5° vertically and
                        // ±0.5° horizontally; the launch-lock tracker owns
                        // only the residual correction in flight.
                        let (pitch_offset, yaw_offset) = (
                            player.dynamics.rocket_pitch_offset,
                            player.dynamics.rocket_yaw_offset,
                        );
                        projectile_spawn = Some((crate::object::Object {
                            generation: 0,
                            alive: true,
                            behavior: crate::object::Behavior::Projectile,
                            unit: None,
                            x: spawn_position.0,
                            z: spawn_position.1,
                            alt: spawn_position.2,
                            // Constructor 004a8df9 copies the rocket
                            // template's +0xAD flags byte: 0x05 = active +
                            // scan candidate (c1m4 capture: the hp=15 rocket
                            // spawn carries 0x05).
                            flags: object_flags::VALID | object_flags::ORDNANCE,
                            damage: 0,
                            // ROCKET.AI hitpoints - the oracle's damage payload.
                            hull: 15,
                            age: 0,
                            vx: player.vx,
                            vz: player.vz,
                            vy: player.vy,
                            pitch: player
                                .pitch
                                .wrapping_add(pitch_offset as u32),
                            yaw: player
                                .yaw
                                .wrapping_add(yaw_offset as u32),
                            roll: 0,
                            rotor: 0,
                            blast_radius: 0,
                            dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
                        },
                        None,
                        Some((attachment, player.x, player.z, player.alt)),
                        // Enhanced rockets capture the firing lane's live
                        // lock - index AND generation - at acceptance. The
                        // generation makes the lock specific to that exact
                        // object: a reused slot resolves to a different
                        // identity and the rocket stays ballistic. No lock
                        // (or the option off) yields unguided stock flight.
                        if self.enhanced_rockets {
                            self.current_target
                        } else {
                            None
                        },
                        None));
                    } else {
                        let beam_rider = class == WeaponSlot::Hellfires
                            && self.player_vehicle.beam_riding_atgm;
                        let (guided_object, mut missile_state) = Self::guided_spawn(
                            player,
                            spawn_position,
                            class,
                            self.current_target.map(|target| target.index as i64).unwrap_or(-1),
                            player_id.map(|id| id.index as i64).unwrap_or(-1),
                            beam_rider,
                            collision_snapshot,
                        );
                        if self.enhanced_hellfires && class == WeaponSlot::Hellfires && !beam_rider {
                            // Enhanced Hellfires replace the launcher-maintained
                            // HELL guidance law with the same own-link fire-and-forget
                            // law used by the retail GPS/Sidewinder lane, while keeping
                            // the round in the normal Hellfire weapon slot.
                            missile_state.sidewinder = true;
                        }
                        projectile_spawn = Some((
                            guided_object,
                            Some(missile_state),
                            Some((attachment, player.x, player.z, player.alt)),
                            None,
                            None,
                        ));
                    }
                    // Rocket/missile constructors bind persistent object-loop
                    // state instead of emitting a detached launch one-shot.
                }
            }
        }
        projectile_spawn
    }

    /// Complete a player projectile constructor at the player object's
    /// ascending-scan position. The split host caseD integrator cannot yet
    /// stop exactly at the oracle dispatch instruction, so the scan loop calls
    /// this immediately after the player object's integration arm while still
    /// inside that object's turn. The oracle allocator scans upward from slot
    /// 10 and the object loop ascends slot order, so ordnance constructed here
    /// receives its first behavior tick later in this same pass whenever it
    /// claims a higher-numbered slot (the normal case: PLYR occupies 0..9).
    pub(in crate::sim) fn insert_player_projectile_at_scan_point(
        &mut self,
        player_id: Option<ObjectId>,
        projectile_spawn: Option<(
            crate::object::Object,
            Option<MissileState>,
            Option<([i32; 3], i64, i64, i64)>,
            Option<ObjectId>,
            Option<u8>,
        )>,
        collision_snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    ) {
        if let Some((mut projectile, mut missile_state, ordnance_hardpoint, rocket_lock, cannon_mount_index)) =
            projectile_spawn
        {
            // Oracle caseD ordering integrates airframe attitude before weapon
            // dispatch while velocity/position integration continues after it.
            // The split host integrator exposes that exact point as the
            // fire-gate snapshot. Refresh only the rocket's attitude channels;
            // position and velocity retain the pre-integration launch values
            // captured by fire processing above.
            if projectile.behavior == crate::object::Behavior::Projectile && self.flight.is_some() {
                if let Some(player) = player_id.and_then(|id| self.objects.get(id)) {
                    // Enhanced and stock rockets both refresh to fire-gate
                    // attitude plus the live fire-control offsets. Enhanced
                    // offsets are tightly bounded; stock keeps the oracle
                    // vertical-only channel bit-identical.
                    let (pitch_offset, yaw_offset) = (
                        player.dynamics.rocket_pitch_offset,
                        player.dynamics.rocket_yaw_offset,
                    );
                    projectile.pitch = player
                        .dynamics
                        .fire_gate_pitch
                        .wrapping_add(pitch_offset as u32);
                    projectile.yaw = player
                        .dynamics
                        .fire_gate_yaw
                        .wrapping_add(yaw_offset as u32);
                }
            }
            // Cannon tracers share the same dispatch point: constructor
            // 004a8bee reads the airframe attitude globals AFTER the §9.6
            // attitude/forcing block, so projectile pitch/yaw/roll and the
            // rotated launch impulse all use fire-gate attitude plus the gun
            // servos. The mount position and halved launcher velocity were
            // already captured from pre-integration state; only the impulse
            // component is re-rotated here. Oracle object captures confirm
            // projectile yaw equals the post-attitude-integration airframe
            // yaw exactly (gun azimuth zero in the traced window).
            if projectile.behavior == crate::object::Behavior::Bullet {
                if let Some(player) = player_id.and_then(|id| self.objects.get(id)) {
                    let dynamics = &player.dynamics;
                    let servos = dynamics
                        .cannon_servos(cannon_mount_index.map(usize::from).unwrap_or(0));
                    let gun_pitch = dynamics
                        .fire_gate_pitch
                        .wrapping_add(servos.elevation as u32);
                    let gun_yaw = dynamics
                        .fire_gate_yaw
                        .wrapping_add(servos.azimuth as u32);
                    let gun_roll = dynamics.fire_gate_roll;
                    // The spawn-time impulse was rotated through the
                    // pre-integration attitude; recover the halved launcher
                    // velocity lanes by subtracting that impulse, then re-add
                    // the impulse rotated through the dispatch-time attitude.
                    let spawn_entry = cg_mission::TransformEntry {
                        pitch: projectile.pitch,
                        roll: projectile.roll,
                        yaw: projectile.yaw,
                    };
                    let (spawn_impulse_x, spawn_impulse_z, spawn_impulse_y) =
                        cg_mission::rotate_roll_pitch_yaw(0, -BULLET_IMPULSE, 0, spawn_entry);
                    let base_velocity_x = projectile.vx - i64::from(spawn_impulse_x);
                    let base_velocity_z = projectile.vz - i64::from(spawn_impulse_z);
                    let base_velocity_y = projectile.vy - i64::from(spawn_impulse_y);
                    let (dispatch_impulse_x, dispatch_impulse_z, dispatch_impulse_y) =
                        cg_mission::rotate_roll_pitch_yaw(
                            0,
                            -BULLET_IMPULSE,
                            0,
                            cg_mission::TransformEntry {
                                pitch: gun_pitch,
                                roll: gun_roll,
                                yaw: gun_yaw,
                            },
                        );
                    projectile.vx = base_velocity_x + i64::from(dispatch_impulse_x);
                    projectile.vz = base_velocity_z + i64::from(dispatch_impulse_z);
                    projectile.vy = base_velocity_y + i64::from(dispatch_impulse_y);
                    projectile.pitch = gun_pitch;
                    projectile.yaw = gun_yaw;
                    projectile.roll = gun_roll;
                }
            }
            // Ordnance mount displacement: the oracle evaluates 00428b71
            // at the dispatch point - after the airframe attitude update -
            // against the launcher's PRE-integration position. The spawn
            // site computed above used the pre-integration attitude; re-rotate
            // the raw attachment through the fire-gate attitude here.
            if ordnance_hardpoint.is_some() && self.flight.is_some() {
                if let (Some((attachment, base_x, base_z, base_alt)), Some(player)) = (
                    ordnance_hardpoint,
                    player_id.and_then(|id| self.objects.get(id)),
                ) {
                    let dynamics = &player.dynamics;
                    let (displacement_x, displacement_z, displacement_alt) =
                        spawn_mount_displacement(
                            attachment,
                            PLAYER_OBJECT_SCALE,
                            dynamics.fire_gate_pitch,
                            dynamics.fire_gate_roll,
                            dynamics.fire_gate_yaw,
                        );
                    projectile.x = base_x + i64::from(displacement_x);
                    projectile.z = base_z + i64::from(displacement_z);
                    projectile.alt = base_alt + i64::from(displacement_alt);
                    if let Some(mut state) = missile_state {
                        // 004a8594..004a85f0 reads the corrected hardpoint
                        // position: rebuild the launch solution (octagonal
                        // horizontal range plus the missile−launcher vertical
                        // term) and the loft-bias tier it selects.
                        let target_entry = if state.own_target >= 0 {
                            collision_snapshot
                                .iter()
                                .find(|&&(row_index, ..)| row_index as i64 == state.own_target)
                                .copied()
                        } else {
                            None
                        };
                        if let Some((_, target_x, target_z, _, _, _)) = target_entry {
                            let range_delta_x =
                                i64::from(position_delta32(projectile.x, target_x));
                            let range_delta_z =
                                i64::from(position_delta32(projectile.z, target_z));
                            let slant_distance = octagonal_hdist(range_delta_x, range_delta_z)
                                + pseudoabs(i64::from(position_delta32(
                                    projectile.alt,
                                    base_alt,
                                )));
                            state.guidance_range = slant_distance;
                            state.half_range = slant_distance >> 1;
                            let mut loft_bias = i64::from(cg_mission::oracle_angle_degrees(40));
                            if state.half_range <= cg_mission::position_units_for_feet(200) {
                                loft_bias = i64::from(cg_mission::oracle_angle_degrees(20));
                            }
                            if state.half_range <= cg_mission::position_units_for_feet(100) {
                                loft_bias >>= 1;
                            }
                            state.loft_bias = loft_bias;
                        }
                        missile_state = Some(state);
                    }
                }
            }
            // Guided ordnance shares the dispatch-time attitude read:
            // 004a846d copies the launcher's LIVE pitch (+4°) and yaw
            // lanes into the missile's attitude and desired channels,
            // zeroes the missile roll lane, then rotates the -0x355
            // impulse through that freshly written missile attitude via
            // the 00425a60/004258d5 pair. The launcher velocity lanes
            // are pre-integration as for the rocket path above, so only
            // the impulse component is re-rotated here.
            if matches!(
                projectile.behavior,
                crate::object::Behavior::Stinger | crate::object::Behavior::Hellfire
            ) && self.flight.is_some()
            {
                if let Some(player) = player_id.and_then(|id| self.objects.get(id)) {
                    let dynamics = &player.dynamics;
                    let beam_rider = missile_state
                        .as_ref()
                        .is_some_and(|state| state.beam_rider);
                    let missile_pitch = if beam_rider {
                        dynamics
                            .fire_gate_pitch
                            .wrapping_add(dynamics.beam_pitch_offset as u32)
                    } else {
                        dynamics
                            .fire_gate_pitch
                            .wrapping_add(spawning::GUIDED_SPAWN_PITCH_BIAS)
                    };
                    let missile_yaw = if beam_rider {
                        dynamics
                            .fire_gate_yaw
                            .wrapping_add(dynamics.beam_yaw_offset as u32)
                    } else {
                        dynamics.fire_gate_yaw
                    };
                    // The spawn-time impulse was rotated through the
                    // missile's constructor attitude - the biased pitch
                    // stored in projectile.pitch and the spawn yaw - by
                    // the oracle's 004258d5 helper. Recover the launcher
                    // velocity lanes with the identical transform, then
                    // re-add the impulse rotated through the
                    // dispatch-time missile attitude.
                    let (spawn_impulse_x, spawn_impulse_z, spawn_impulse_y) =
                        cg_mission::rotate_roll_pitch_yaw(
                            0,
                            -853,
                            0,
                            cg_mission::TransformEntry {
                                pitch: projectile.pitch,
                                roll: 0,
                                yaw: projectile.yaw,
                            },
                        );
                    let base_velocity_x = projectile.vx - i64::from(spawn_impulse_x);
                    let base_velocity_z = projectile.vz - i64::from(spawn_impulse_z);
                    let base_velocity_y = projectile.vy - i64::from(spawn_impulse_y);
                    let (dispatch_impulse_x, dispatch_impulse_z, dispatch_impulse_y) =
                        cg_mission::rotate_roll_pitch_yaw(
                            0,
                            -853,
                            0,
                            cg_mission::TransformEntry {
                                pitch: missile_pitch,
                                roll: 0,
                                yaw: missile_yaw,
                            },
                        );
                    projectile.vx = base_velocity_x + i64::from(dispatch_impulse_x);
                    projectile.vz = base_velocity_z + i64::from(dispatch_impulse_z);
                    projectile.vy = base_velocity_y + i64::from(dispatch_impulse_y);
                    projectile.pitch = missile_pitch;
                    projectile.yaw = missile_yaw;
                    missile_state = missile_state.map(|mut state| {
                        state.desired_pitch = missile_pitch as i32;
                        state.desired_yaw = missile_yaw;
                        state
                    });
                }
            }
            let constructor_behavior = projectile.behavior;
            // Allocation failure unwinds the oracle constructor before any
            // object-loop, owner-link, or guidance registration side effect.
            if let Some(id) = self.objects.try_spawn(projectile) {
                if matches!(
                    constructor_behavior,
                    crate::object::Behavior::Projectile
                        | crate::object::Behavior::Hellfire
                        | crate::object::Behavior::Stinger
                ) {
                    self.object_sound_loops.insert(
                        object_key(id.index, id.generation),
                        MISSILE_OBJECT_SOUND_LOOP,
                    );
                }
                if let Some(player_id) = player_id {
                    self.ordnance_owners.insert(object_key(id.index, id.generation), player_id.index);
                }
                if let Some(target) = rocket_lock {
                    self.rocket_guidance
                        .insert(object_key(id.index, id.generation), target);
                }
                if let Some(state) = missile_state {
                    if state.owner >= 0 {
                        self.launcher_missile_links.insert(state.owner as u32, id.index);
                    }
                    self.missile_states.insert(id.index, state);
                    // Constructor 004a846d writes DAT_00492d80 = 0 -
                    // clear the flipbook-frame residue the lane map may
                    // still carry from a previous occupant.
                    self.effect_frame_lane.insert(id.index, 0);
                }
            }
        }
    }

    /// The player object's ascending-scan turn, run ahead of the batched
    /// ground/aircraft AI phases. Oracle `sim_frame_step` invokes the PLYR
    /// tick through the same per-slot behavior-vector loop as NPC objects,
    /// so the player slot's weapon dispatch, caseD airframe integration, and
    /// projectile completion precede every later slot's behavior - including
    /// the shared master-RNG draws those behaviors consume. The object pass
    /// skips this turn when `player_scan_turn_done` is set.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::sim) fn run_player_object_scan_turn(
        &mut self,
        player_id: ObjectId,
        inputs: &SimInputs,
        oracle_input: Option<crate::replay::OracleControlFrame>,
        trigger_events: u32,
        trigger_held: bool,
        stores_toggle: bool,
        has_flight: bool,
        wind_x: i32,
        wind_z: i32,
        collision_snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    ) {
        let player_index = player_id.index;
        let mut case_d_overlap_entry = None;
        let ledger_active = cg_mission::rng_ledger::rng_ledger_enabled();
        if ledger_active {
            cg_mission::rng_ledger::rng_ledger_set_object(i64::from(player_index));
        }
        let pre_integration_player = self.objects.get_index(player_index).cloned();
        let player_generation = pre_integration_player
            .as_ref()
            .map(|object| object.generation)
            .unwrap_or(0);
        let player_key = pre_integration_player
            .as_ref()
            .map(|object| object_key(player_index, object.generation));
        let case_d_upper_extent = pre_integration_player
            .as_ref()
            .map(|object| self.collision_profile_at(player_index, object).upper_extent)
            .unwrap_or_else(|| {
                crate::sim::CollisionProfile::fallback(crate::object::Behavior::Helicopter).upper_extent
            });
        // caseD routes its whole live path - including weapon dispatch -
        // through the hp>0 arm; a dead airframe runs the `hp<=0` head
        // instead until the terrain-contact morph retemplates the verb.
        let player_dead = pre_integration_player
            .as_ref()
            .is_some_and(|object| object.has_live_flags_byte() && object.hull <= 0);
        if !player_dead {
            // caseD `004aadb0..004aae10`: the 256-tick ownship weighted scan
            // runs on entry lanes before weapon dispatch/integration. It is
            // target-neutral except for the adaptive-music alert timer.
            self.player_periodic_music_alert_scan(player_id);
        }
        // Platform branch (player-ground-vehicles spec §4.1): a player-bound
        // ground vehicle runs its own manual-drive scan turn at the same
        // scan position - weapon dispatch, turret servo, and chassis
        // integration replacing the caseD sequence. The branch keys off the
        // object's behavior AND the lane platform so a mixed multiplayer
        // session interprets each slot by its own platform.
        if self.player_platform.is_ground()
            && pre_integration_player.as_ref().is_some_and(|object| {
                object.behavior == crate::object::Behavior::Vehicle
            })
        {
            self.run_player_ground_scan_turn(
                player_id,
                inputs,
                oracle_input,
                trigger_events,
                trigger_held,
                collision_snapshot,
            );
            return;
        }
        let player_projectile_spawn = if player_dead {
            None
        } else {
            self.process_player_weapon_fire(
                trigger_events,
                trigger_held,
                stores_toggle,
                Some(player_id),
                pre_integration_player.as_ref(),
                collision_snapshot,
            )
        };
        let mut slot_live = false;
        // Post-morph turns run the FALL/wreck phase verb at the player's
        // own scan position, exactly like the oracle verb lane - its
        // master-RNG draws must bind ahead of every later slot.
        if let Some(key) = player_key.filter(|key| self.destruction_has_scan_verb(*key)) {
            self.scan_processed_destruction.insert(key);
            let mut visibility = Vec::new();
            self.process_destruction_slot(player_index, player_generation, &mut visibility);
            slot_live = true;
        } else {
            // The `hp<=0` head consumes lanes and emits its counter/burst
            // work before the shared tail; the terrain-contact morph
            // returns early, skipping integration entirely.
            let mut integrate_tail = true;
            if player_dead {
                integrate_tail = self.case_d_death_head(player_index, player_generation);
                if !integrate_tail {
                    // The morph tick ends caseD's turn entirely (the oracle
                    // `return`s) - the retemplated FALL phase verb must not
                    // run until next tick's scan, so the post-scan
                    // destruction pass skips this key.
                    if let Some(key) = player_key {
                        self.scan_processed_destruction.insert(key);
                    }
                }
            }
            // caseD's object-collision sweep (`call 0044fccd` at
            // 004ac502) sits inside the airborne arm of the verb on the
            // tick's entry lanes - decide it here, before the arena
            // borrow below, so the push/kick can land inside the
            // integrator ahead of the §9.9 force adds and position
            // integration, exactly like the oracle's mid-verb writes.
            // The contact arm never reaches the region, so the
            // pre-integration contact test gates the scan out.
            let case_d_decision = if integrate_tail
                && self.collisions_enabled
                && has_flight
                && pre_integration_player.as_ref().is_some_and(|object| {
                    object.has_live_flags_byte()
                        && object.behavior == crate::object::Behavior::Helicopter
                })
            {
                let (scan_x, scan_z, scan_alt) = pre_integration_player
                    .as_ref()
                    .map(|object| (object.x, object.z, object.alt))
                    .unwrap();
                // The aa348 underside lane the arm will hold this tick:
                // for a live hull the gear actuator steps before the
                // contact test inside the verb - reproduce that one-step
                // channel advance; a dead hull's lane is the head's
                // fixed -0xbfffd.
                let gear_offset = self
                    .objects
                    .get_index(player_index)
                    .map(|object| {
                        if object.hull <= 0 {
                            i64::from(object.dynamics.gear_offset)
                        } else {
                            let mut channel = object.dynamics.gear_channel;
                            if object.dynamics.gear_moving {
                                let step: i32 = if object.dynamics.gear_reversing {
                                    -GEAR_CHANNEL_STEP
                                } else {
                                    GEAR_CHANNEL_STEP
                                };
                                let next_channel = channel.wrapping_add(step);
                                if (next_channel as u32) <= GEAR_CHANNEL_LIMIT as u32 {
                                    channel = next_channel;
                                }
                            }
                            i64::from(
                                ((((channel as u32 as u64) * GEAR_OFFSET_SCALE_NUMERATOR) >> 32) as u32 as i32)
                                    .wrapping_neg()
                                    .wrapping_sub(GEAR_OFFSET_INTERCEPT),
                            )
                        }
                    })
                    .unwrap_or(0);
                let terrain_height = self
                    .flight
                    .as_ref()
                    .map(|services| (services.terrain_height)(scan_x as i32, scan_z as i32))
                    .unwrap_or(0);
                if scan_alt <= i64::from(terrain_height) - gear_offset {
                    collisions::CaseDCollisionDecision::Miss
                } else {
                    self.case_d_collision_scan(player_index, scan_x, scan_z, scan_alt, gear_offset)
                }
            } else {
                collisions::CaseDCollisionDecision::Miss
            };
            let case_d_push = match &case_d_decision {
                collisions::CaseDCollisionDecision::Push { hit, .. } => Some(*hit),
                _ => None,
            };
            if let Some(object) = self.objects.get_mut_index(player_index) {
                if object.has_live_flags_byte() {
                    slot_live = true;
                    if ledger_active {
                        cg_mission::rng_ledger::rng_ledger_set_object(i64::from(player_index));
                    }
                    if !integrate_tail {
                        // Contact morph turn: caseD returned inside the
                        // head - no servo or integration tail runs.
                    } else if matches!(object.behavior, crate::object::Behavior::Helicopter)
                        && has_flight
                    {
                        let flight = self.flight.as_ref().unwrap();
                        let collisions_enabled = self.collisions_enabled;
                        let sim_tick = self.tick;
                        let mission_ended = self.mission_ended;
                        let control_record = self.oracle_control_record.as_mut();
                        let ground_contact_height = self.ground_contact_height.as_deref();
                        let player_vehicle = self.player_vehicle;
                        // caseD-entry lanes: the object-collision query runs inside
                        // the same tick before position integration.
                        let case_d_entry = (object.x, object.z, object.alt);
                        aircraft::integrate_helicopter_object_arm(
                            object,
                            true,
                            flight,
                            inputs.flight,
                            inputs.altitude_lock,
                            oracle_input,
                            inputs.gear_toggle,
                            inputs.rotor_toggle,
                            sim_tick,
                            collisions_enabled,
                            wind_x,
                            wind_z,
                            &mut self.wind.rng,
                            mission_ended,
                            control_record,
                            ground_contact_height,
                            case_d_upper_extent,
                            case_d_push,
                            &player_vehicle,
                        );
                        if collisions_enabled {
                            case_d_overlap_entry = Some(case_d_entry);
                        }
                    } else {
                        object.x = wrapped_position_add(object.x, object.vx);
                        object.z = wrapped_position_add(object.z, object.vz);
                    }
                }
            }
            // Victim half of the in-verb collision response plus the
            // Sim-owned lanes the arm cannot reach (004ac6ee..004ac73a):
            // the countdown cell, the kill-source marker on the subject,
            // and the scan victim's trip through the central damage
            // body with the attacker's payload temporarily 2. The
            // post-loop phase drains `deferred_case_d_collisions` for
            // the deck/hover responses and skips this subject's rescan.
            match case_d_decision {
                collisions::CaseDCollisionDecision::Push { hit, victim_pulse } => {
                    if hit.damaging {
                        self.force_damage_countdown(player_index);
                        let hull_after = self
                            .objects
                            .get_index(player_index)
                            .map(|object| object.hull)
                            .unwrap_or(0);
                        if hull_after <= 0 {
                            // `49ed80[edi] = edi` fires whenever the
                            // post-kick hull is <= 0 - including an
                            // already-dead hull (004ac703 `jle`).
                            if let Some(generation) =
                                self.objects.get_index(player_index).map(|object| object.generation)
                            {
                                if let Some(state) = self
                                    .destruction
                                    .get_mut(&object_key(player_index, generation))
                                {
                                    state.damage_source = i64::from(player_index);
                                }
                            }
                        }
                        if let Some(unit) =
                            self.objects.get_index(player_index).and_then(|object| object.unit)
                        {
                            if unit.0 < 64 {
                                self.unit_attacked[unit.0 as usize] = 1;
                            }
                        }
                        if let Some(victim) =
                            self.objects.get_mut_index(hit.victim_index)
                        {
                            victim.hull -= victim_pulse;
                            victim.damage += victim_pulse;
                            if let Some(unit) = victim.unit {
                                if unit.0 < 64 {
                                    self.unit_attacked[unit.0 as usize] = 1;
                                }
                            }
                        }
                        self.force_damage_countdown(hit.victim_index);
                    }
                    self.deferred_case_d_collisions
                        .push((player_index, collisions::DeferredCaseDCollision::Applied));
                }
                collisions::CaseDCollisionDecision::AboveDeck {
                    victim: victim_index,
                    hdist: horizontal_distance,
                    sx: subject_x,
                    sz: subject_z,
                    vx: victim_x,
                    vz: victim_z,
                    vflags: victim_flags,
                    hradius: horizontal_radius,
                } => {
                    self.deferred_case_d_collisions.push((
                        player_index,
                        collisions::DeferredCaseDCollision::AboveDeck {
                            victim: victim_index,
                            hdist: horizontal_distance,
                            sx: subject_x,
                            sz: subject_z,
                            vx: victim_x,
                            vz: victim_z,
                            vflags: victim_flags,
                            hradius: horizontal_radius,
                        },
                    ));
                }
                collisions::CaseDCollisionDecision::Land {
                    victim: victim_index,
                    deck_alt: deck_altitude,
                    vclass: victim_class,
                } => {
                    self.deferred_case_d_collisions.push((
                        player_index,
                        collisions::DeferredCaseDCollision::Land {
                            victim: victim_index,
                            deck_alt: deck_altitude,
                            vclass: victim_class,
                        },
                    ));
                }
                collisions::CaseDCollisionDecision::Miss => {
                    // The player's caseD verb ran this turn whether or not
                    // the airborne arm's sweep did - on contact/death-morph
                    // turns the oracle never scans at all, so the post-loop
                    // phase must not rescan this subject on stale lanes.
                    self.deferred_case_d_collisions
                        .push((player_index, collisions::DeferredCaseDCollision::Applied));
                }
            }
        }
        if let Some((entry_x, entry_z, entry_alt)) = case_d_overlap_entry {
            if let Some(subject) = self.objects.get_index(player_index) {
                if let Some(clearance) = self.case_d_overlap_clearance(
                    player_index,
                    subject,
                    entry_x,
                    entry_z,
                    entry_alt,
                    collision_snapshot,
                ) {
                    if let Some(object) = self.objects.get_mut_index(player_index) {
                        object.dynamics.agl = clearance as i32;
                    }
                }
            }
        }
        if slot_live {
            self.insert_player_projectile_at_scan_point(
                Some(player_id),
                player_projectile_spawn,
                collision_snapshot,
            );
        }
    }
}
