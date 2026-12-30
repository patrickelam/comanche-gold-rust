use cg_render::Frame;

use crate::mission_session::MissionView;

/// One model in a mission object's plot assembly. `model_offset` remains
/// the cylindrical tree-clump compatibility path; articulated plot verbs
/// use the byte-decoded assembly role and parent attachment instead.
#[derive(Clone)]
pub(super) struct ObjectRenderPart {
    pub(super) model: std::rc::Rc<cg_asset::three_do::Model>,
    pub(super) model_offset: [i32; 3],
    /// Tree leaf cards are authored as vertical alpha-card clusters centred
    /// on their local origin. Their exact oracle rotation math is undecoded;
    /// cylindrical camera-facing presentation reproduces the card behavior.
    /// Ordinary rigid parts keep the object's yaw.
    pub(super) camera_facing: bool,
    pub(super) assembly: cg_mission::AssemblyPart,
}

/// Player ownship visual model. The oracle airframe is the 24-part
/// theater-selected PLAYER.AI table driven by the byte-exact articulated
/// COMA plot; any other helicopter `.AI` renders through the generic
/// plot-assembly path the mission objects use (HELO/WOLF/CHIN verbs).
pub(crate) struct PlayerModel {
    pub(crate) kind: PlayerModelKind,
    /// Template flag byte bits decoded from the .AI record (plus the
    /// active-object bit set by object spawn). These include good-team
    /// 0x80, high-priority 0x20, air/goal 0x10, and collidable 0x02.
    pub(crate) object_flags: u32,
}

pub(crate) enum PlayerModelKind {
    /// Dense theater-selected part table; indices are the .AI part numbers
    /// the COMA plot addresses directly.
    Coma(Vec<std::rc::Rc<cg_asset::three_do::Model>>),
    /// Generic plot-slot-0 assembly expansion with the verb that drives its
    /// articulation, rendered exactly like a mission-object helicopter.
    Assembly {
        parts: Vec<ObjectRenderPart>,
        plot_verb: String,
    },
}

impl PlayerModel {
    /// The root body model - collision-profile consumers (camera anchors,
    /// TADS extents) read it regardless of assembly kind.
    pub(crate) fn body_model(&self) -> Option<&cg_asset::three_do::Model> {
        match &self.kind {
            PlayerModelKind::Coma(parts) => parts.first().map(|model| model.as_ref()),
            PlayerModelKind::Assembly { parts, .. } => {
                parts.first().map(|part| part.model.as_ref())
            }
        }
    }

    /// Dense COMA part lookup for the byte-exact plot. `None` for generic
    /// assemblies, which never take the COMA path.
    pub(crate) fn coma_part(&self, part_index: usize) -> Option<&cg_asset::three_do::Model> {
        match &self.kind {
            PlayerModelKind::Coma(parts) => parts.get(part_index).map(|model| model.as_ref()),
            PlayerModelKind::Assembly { .. } => None,
        }
    }
}

/// Indexed view of the 23-part COMA model table. The player owns a dense
/// theater-selected table; mission objects load through plot assemblies that
/// retain the original .AI part number in every node even when an individual
/// model failed to load.
enum ComaPartTable<'a> {
    Player(&'a PlayerModel),
    Object(&'a [ObjectRenderPart]),
}

impl<'a> ComaPartTable<'a> {
    fn get(&self, part_index: usize) -> Option<&cg_asset::three_do::Model> {
        match self {
            ComaPartTable::Player(models) => models.coma_part(part_index),
            ComaPartTable::Object(parts) => parts
                .iter()
                .find(|part| part.assembly.part_index == part_index)
                .map(|part| part.model.as_ref()),
        }
    }
}

/// COMA's main-rotor sharp/blur selector at 00439530..00439555. The oracle
/// computes `(lift * 5) >> 11`, then increments only the low byte and
/// subtracts the byte-wide ground-contact latch `DAT_004a2d80`. Because the
/// following whole-dword compare clamps every nonzero value to blur state 1,
/// the mixed-width arithmetic simplifies to: airborne airframes always use
/// the blur mesh, while grounded airframes use it once the scaled lift term
/// becomes nonzero. Keep the byte operations explicit here; the edge cases
/// are oracle behavior rather than an ordinary boolean expression.
pub(crate) fn coma_rotor_blur_selected(lift_inst: i32, ground_contact: bool) -> bool {
    let scaled = (lift_inst as u32).wrapping_mul(5) >> 11;
    let low_byte = (scaled as u8)
        .wrapping_add(1)
        .wrapping_sub(u8::from(ground_contact));
    ((scaled & !u32::from(u8::MAX)) | u32::from(low_byte)) != 0
}

pub(crate) fn visual_rotor_angle(angle: u32) -> u32 {
    angle.wrapping_mul(8)
}

fn render_coma_part(
    frame: &mut Frame,
    models: &ComaPartTable<'_>,
    part_index: usize,
    object_pos: (i64, i64, i64),
    root: cg_mission::TransformEntry,
    attachment: Option<usize>,
    joint: cg_mission::TransformEntry,
    pcam: &cg_render::poly::PolyCamera,
    fog_row: Option<(&[u8], u8)>,
    anim_regs: &[u8; 8],
) {
    let Some(part) = models.get(part_index) else {
        return;
    };
    let mut entries = vec![root];
    let mut part_position = object_pos;
    if let Some(attachment_index) = attachment {
        let attachment_offset = models
            .get(0)
            .and_then(|body| body.attachments.get(attachment_index))
            .copied()
            .unwrap_or([0; 3]);
        // Oracle 3DO axes are raw x lateral, raw y longitudinal (positive
        // aft), and raw z vertical. COMA attachment displacements are rotated
        // through the parent body depth (one transform entry) before the
        // child joint is appended for the part render.
        let (disp_x, disp_z, disp_alt) =
            cg_mission::attachment_displacement(
                attachment_offset,
                cg_mission::position_units_for_feet(1) as i32,
                &entries,
                1,
            );
        part_position = (
            part_position.0.wrapping_add(disp_x as i64),
            part_position.1.wrapping_add(disp_z as i64),
            part_position.2.wrapping_add(disp_alt as i64),
        );
        entries.push(joint);
    }
    let attitude: Vec<cg_render::poly::AttitudeEntry> = entries
        .iter()
        .map(|entry| cg_render::poly::AttitudeEntry {
            pitch: entry.pitch,
            roll: entry.roll,
            yaw: entry.yaw,
        })
        .collect();
    let instance = cg_render::poly::Instance {
        model: part,
        x: part_position.0,
        y: part_position.2,
        z: part_position.1,
        yaw: 0,
    };
    cg_render::poly::render_instance_attitude_fogged(
        frame,
        &instance,
        pcam,
        cg_render::voxel_sin,
        cg_render::voxel_cos,
        anim_regs,
        &attitude,
        fog_row,
    );
}

/// Articulated COMA ownship plot. The part ordering and actuator rails are
/// byte-decoded from 00439530: gear doors/struts consume aa92d80, bay doors
/// and pylons consume aa90d80, the tail rotor uses the rotor angle as its
/// pitch joint, and the main rotor uses it as the yaw joint at body
/// attachment B. Control-surface servo inputs not yet represented in
/// cg-core are explicitly zero; the player-visible actuators are exact.
fn render_coma_ownship(
    frame: &mut Frame,
    models: &ComaPartTable<'_>,
    player: &cg_core::Object,
    stores_rail: u32,
    efams: bool,
    pcam: &cg_render::poly::PolyCamera,
    fog_row: Option<(&[u8], u8)>,
    draw_rotors: bool,
) {
    let root = cg_mission::TransformEntry {
        pitch: player.pitch,
        roll: player.roll,
        yaw: player.yaw,
    };
    let zero = cg_mission::TransformEntry::default();
    let object_position = (player.x, player.z, player.alt);
    let gear = player.dynamics.gear_channel;
    let stores = stores_rail as i32;

    // COMA face-animation registers (0043974b/004397a3): register 2 is the
    // stores-rail nonzero byte `DAT_00421cac`, register 3 is the gear-rail
    // nonzero byte `DAT_00421cae`. Gear and bay flipbook faces select their
    // deployed texture frame through these registers; rendering them as zero
    // leaves deployed gear on the retracted (near-invisible) texture frame.
    let mut anim_regs = [0u8; 8];
    if stores != 0 {
        anim_regs[2] = 1;
    }
    if gear != 0 {
        anim_regs[3] = 1;
    }

    // Rotor-head/canopy-detail meshes at body attachments N/O. Their oracle
    // joints include cyclic/control-rate terms; those servo arrays are not
    // yet represented, so the neutral transform is the honest current input.
    render_coma_part(
        frame,
        models,
        14,
        object_position,
        root,
        Some(13),
        zero,
        pcam,
        fog_row,
        &anim_regs,
    );
    render_coma_part(
        frame,
        models,
        14,
        object_position,
        root,
        Some(14),
        zero,
        pcam,
        fog_row,
        &anim_regs,
    );

    // Gear bay interior and internal stores contents are gated directly by
    // nonzero rail state in the oracle plot.
    if gear != 0 {
        render_coma_part(
            frame, models, 4, object_position, root, None, zero, pcam, fog_row, &anim_regs,
        );
    }
    if stores != 0 {
        render_coma_part(
            frame, models, 19, object_position, root, None, zero, pcam, fog_row, &anim_regs,
        );
    }

    // Landing-gear doors are part-table entries 10/11/12 at attachments
    // 8/9/10. Above 0x28000000 the rail residue drives all three door
    // joints; the left side negates roll/yaw exactly as COMA does.
    if gear > 5 << 27 {
        let travel = gear.wrapping_sub(5 << 27) as u32;
        let right = cg_mission::TransformEntry {
            pitch: travel,
            roll: travel,
            yaw: travel,
        };
        render_coma_part(
            frame,
            models,
            10,
            object_position,
            root,
            Some(8),
            right,
            pcam,
            fog_row,
            &anim_regs,
        );
        let left = cg_mission::TransformEntry {
            pitch: travel,
            roll: travel.wrapping_neg(),
            yaw: travel.wrapping_neg(),
        };
        render_coma_part(
            frame,
            models,
            11,
            object_position,
            root,
            Some(9),
            left,
            pcam,
            fog_row,
            &anim_regs,
        );
        let center = cg_mission::TransformEntry {
            pitch: travel,
            roll: 0,
            yaw: 0,
        };
        render_coma_part(
            frame,
            models,
            12,
            object_position,
            root,
            Some(10),
            center,
            pcam,
            fog_row,
            &anim_regs,
        );
    }

    // Gear legs are unconditional in the oracle plot: the `jbe 0x00439900`
    // at 004397bd skips only the door branch, and the leg block reloads the
    // raw rail at 004398e7. At zero rail the rotation is zero and the legs
    // sit in their stowed position inside the fuselage exactly as shipped.
    // Below 0x40000000 the drive is the raw rail; above it COMA's wrapping
    // double-negated calculation reaches 0x20000000 at full deployment.
    let mut drive = gear as u32;
    if gear > 1 << 30 {
        drive = (gear as u32)
            .wrapping_neg()
            .wrapping_mul(2)
            .wrapping_add(3 << 30);
    }
    // 00439902 uses SHR, not SAR, for the side-leg pitch term.
    let pitch = drive >> 3;
    let right = cg_mission::TransformEntry {
        pitch,
        roll: drive,
        yaw: 0,
    };
    render_coma_part(
        frame,
        models,
        5,
        object_position,
        root,
        Some(3),
        right,
        pcam,
        fog_row,
        &anim_regs,
    );
    let mirrored_roll = drive.wrapping_neg();
    let left = cg_mission::TransformEntry {
        pitch,
        roll: mirrored_roll,
        yaw: 0,
    };
    render_coma_part(
        frame,
        models,
        6,
        object_position,
        root,
        Some(4),
        left,
        pcam,
        fog_row,
        &anim_regs,
    );
    // COMA derives the center-leg pitch from the already-mirrored roll:
    // `-(sar(mirrored_roll,4))`, while retaining that mirrored roll.
    let center_pitch = (((mirrored_roll as i32) >> 4).wrapping_neg()) as u32;
    let center = cg_mission::TransformEntry {
        pitch: center_pitch,
        roll: mirrored_roll,
        yaw: 0,
    };
    render_coma_part(
        frame,
        models,
        20,
        object_position,
        root,
        Some(11),
        center,
        pcam,
        fog_row,
        &anim_regs,
    );
    // The keel leg uses part 7 at attachment 5 after roll/yaw are
    // negated back; pitch is not reloaded from the center-leg value.
    let keel = cg_mission::TransformEntry {
        pitch: center_pitch,
        roll: drive,
        yaw: 0,
    };
    render_coma_part(
        frame,
        models,
        7,
        object_position,
        root,
        Some(5),
        keel,
        pcam,
        fog_row,
        &anim_regs,
    );

    // Weapon bay doors exist in both endpoints; nonzero rails additionally
    // expose the pylons. Right side: roll=rail, pitch=rail>>4,
    // yaw=-(rail>>4); left side negates roll/yaw.
    let rail = stores as u32;
    let small = ((rail as i32) >> 4) as u32;
    let right = cg_mission::TransformEntry {
        pitch: small,
        roll: rail,
        yaw: small.wrapping_neg(),
    };
    render_coma_part(
        frame,
        models,
        8,
        object_position,
        root,
        Some(6),
        right,
        pcam,
        fog_row,
        &anim_regs,
    );
    if stores != 0 {
        render_coma_part(
            frame,
            models,
            15,
            object_position,
            root,
            Some(6),
            right,
            pcam,
            fog_row,
            &anim_regs,
        );
    }
    let left = cg_mission::TransformEntry {
        pitch: small,
        roll: rail.wrapping_neg(),
        yaw: small,
    };
    render_coma_part(
        frame,
        models,
        9,
        object_position,
        root,
        Some(7),
        left,
        pcam,
        fog_row,
        &anim_regs,
    );
    if stores != 0 {
        render_coma_part(
            frame,
            models,
            16,
            object_position,
            root,
            Some(7),
            left,
            pcam,
            fog_row,
            &anim_regs,
        );
    }

    // Fuselage, gun, gun box, and nose. COMA drives the barrel with both
    // positional gun servos, the gun box with negated elevation only, and
    // the nose shroud with elevation only - three deliberately different
    // transform entries, not one shared turret joint.
    render_coma_part(
        frame, models, 0, object_position, root, None, zero, pcam, fog_row, &anim_regs,
    );
    let gun_elevation = player.dynamics.gun_elevation as u32;
    let gun_azimuth = player.dynamics.gun_azimuth as u32;
    let barrel_joint = cg_mission::TransformEntry {
        pitch: gun_elevation,
        roll: 0,
        yaw: gun_azimuth,
    };
    render_coma_part(
        frame,
        models,
        13,
        object_position,
        root,
        Some(12),
        barrel_joint,
        pcam,
        fog_row,
        &anim_regs,
    );
    let box_joint = cg_mission::TransformEntry {
        pitch: gun_elevation.wrapping_neg(),
        roll: 0,
        yaw: 0,
    };
    render_coma_part(
        frame,
        models,
        22,
        object_position,
        root,
        Some(12),
        box_joint,
        pcam,
        fog_row,
        &anim_regs,
    );
    let nose_joint = cg_mission::TransformEntry {
        pitch: gun_elevation,
        roll: 0,
        yaw: 0,
    };
    render_coma_part(
        frame,
        models,
        21,
        object_position,
        root,
        Some(17),
        nose_joint,
        pcam,
        fog_row,
        &anim_regs,
    );

    // EFAMS aircraft carry the external module as an unrotated origin part;
    // the oracle gates exactly this draw on the mission/aircraft EFAMS byte.
    if efams {
        render_coma_part(
            frame, models, 18, object_position, root, None, zero, pcam, fog_row, &anim_regs,
        );
    }

    // Tail rotor at attachment C: rotor angle is the pitch transform entry.
    let rotor_angle = visual_rotor_angle(player.dynamics.rotor_angle);
    let tail_joint = cg_mission::TransformEntry {
        pitch: rotor_angle,
        roll: 0,
        yaw: 0,
    };
    if draw_rotors {
        render_coma_part(
            frame,
            models,
            3,
            object_position,
            root,
            Some(2),
            tail_joint,
            pcam,
            fog_row,
            &anim_regs,
        );
    }

    // Main rotor at attachment B: rotor angle is the yaw transform entry.
    // bl1/bl2 are the sharp/blur visual pair selected by COMA's mixed-width
    // lift/ground-contact expression.
    let blur = coma_rotor_blur_selected(
        player.dynamics.lift_inst,
        player.dynamics.ground_contact_prev,
    );
    let rotor_part = if blur { 2 } else { 1 };
    let main_joint = cg_mission::TransformEntry {
        pitch: 0,
        roll: 0,
        yaw: rotor_angle,
    };
    if draw_rotors {
        render_coma_part(
            frame,
            models,
            rotor_part,
            object_position,
            root,
            Some(1),
            main_joint,
            pcam,
            fog_row,
            &anim_regs,
        );
    }
}

/// Player-facing ownship render. The oracle airframe uses the shared
/// byte-decoded COMA plot; any other helicopter renders through the generic
/// plot-assembly half of the mission-object path - the same HELO/WOLF/CHIN
/// articulation NPC helicopters use, driven by the player object's own
/// dynamics lanes (rotor angle, lift-driven blur substitution).
///
/// `tick`/`wind_strength` feed assembly articulation and are only consumed
/// by the generic path; the COMA plot's actuators read the object lanes
/// directly.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_player_ownship(
    frame: &mut Frame,
    models: &PlayerModel,
    player: &cg_core::Object,
    stores_rail: u32,
    efams: bool,
    pcam: &cg_render::poly::PolyCamera,
    fog_row: Option<(&[u8], u8)>,
    tick: i64,
    wind_strength: u32,
    draw_rotors: bool,
    ground_articulation: Option<cg_core::sim::GroundAiState>,
) {
    match &models.kind {
        PlayerModelKind::Coma(_) => {
            let table = ComaPartTable::Player(models);
            render_coma_ownship(frame, &table, player, stores_rail, efams, pcam, fog_row, draw_rotors);
        }
        PlayerModelKind::Assembly { parts, plot_verb } => {
            // Helicopter ownships have no ground AI lane and zero mover
            // rates; player-driven ground vehicles carry the same servoed
            // turret/steering lanes NPC vehicles articulate from, and the
            // TANK/WTNK plot verbs consume them identically.
            // Animated-structure flipbook registers stay zero - the player
            // object has no structure-animation lane.
            render_assembly_parts(
                frame,
                parts,
                plot_verb,
                player,
                None,
                &[0u8; 8],
                pcam,
                tick,
                wind_strength,
                fog_row,
                ground_articulation,
                draw_rotors,
            );
        }
    }
}

/// Mission-placed render assembly keyed by sim object handle.
#[derive(Clone)]
pub(super) struct ObjectRenderBinding {
    pub(super) id: cg_core::object::ObjectId,
    /// Mission type-list index of the live/template visual in `parts`.
    pub(super) type_index: u32,
    /// Adjacent dead type represented by `dead_parts` for in-place oracle
    /// retemplating. Dynamic COLL/TIPS replacements instead use the dead type
    /// as their own `type_index` and leave this field `None`.
    pub(super) dead_type_index: Option<u32>,
    pub(super) display_name: String,
    /// Type-record byte +0xac object class. TADS indexes the oracle's
    /// fixed four-byte caption strings with this value.
    pub(super) object_class: i32,
    pub(super) plot_verb: String,
    /// First plot verb of the adjacent dead/wreck type. Dead objects use
    /// dead-type plot metadata, not the live type's articulation dispatcher.
    pub(super) dead_plot_verb: String,
    pub(super) move_verb: String,
    pub(super) move_rate: Option<i32>,
    pub(super) move_control: Option<i32>,
    pub(super) parts: Vec<ObjectRenderPart>,
    /// Adjacent dead/wreck-template assembly. The sim keeps the object slot
    /// alive and sets OBJECT_DEAD_FLAG when the oracle's type pointer would
    /// have advanced; rendering then swaps the carcass in-place.
    pub(super) dead_parts: Vec<ObjectRenderPart>,
    /// Coarse object radius copied from type record +0xa8 in the oracle:
    /// the average of the first model's horizontal-radius derivation and its
    /// +0x10 extent. `object_visibility_collect` uses radius×0x50 as the
    /// render-culling window; the .AI sound-volume byte is not part of that
    /// polygon-render pass.
    pub(super) cull_radius: i64,
    /// Type-record +0x94 vertical center, `(upper+lower) sar 1`, used by
    /// the oracle TADS camera anchor.
    pub(super) vertical_center: i64,
    /// Type-record +0x9c upper endpoint offset used by the terrain LOS ray.
    pub(super) upper_extent: i64,
    /// Plot-slot cutoffs for slots 0/1 in the .AI's raw numeric units,
    /// compared byte-exactly against high32(DAT_0042988a × camera depth).
    pub(super) lod_cutoffs: [Option<i32>; 2],
    /// Medium/far plot-slot assemblies (verb, parts) for slots 1 and 2.
    /// Empty when the slots expand to nothing or match slot 0.
    pub(super) lod_extra: Vec<(String, Vec<ObjectRenderPart>)>,
    /// The slot's live-type binding captured before a wholesale wreck
    /// retemplate overwrote this entry. Aircraft death morphs the slot to a
    /// fixed wreck type record whose template has no inverse: multiplayer
    /// respawn returns the object to its live type, but the live player
    /// airframe type (sentinel `u32::MAX`) exists in no dead-template table,
    /// so without this preservation the wreck visual would be permanent and
    /// the type-validity render gate would hide the respawned airframe
    /// forever. Boxed to keep the recursive struct sized; the captured
    /// original itself carries `None` here.
    pub(super) live_template: Option<Box<ObjectRenderBinding>>,
}

#[derive(Clone)]
pub(super) struct PartPose {
    pub(super) x: i64,
    pub(super) z: i64,
    pub(super) y: i64,
    pub(super) pitch: u32,
    pub(super) yaw: u32,
    pub(super) roll: u32,
    pub(super) entries: Vec<cg_mission::TransformEntry>,
}

/// Rotate one body-frame offset `(x, longitudinal-z, vertical-y)` through a
/// single object attitude in the polygon vertex transform's plane order:
/// roll in x/y, pitch in z/y, then yaw in x/z, all in the renderer's 2.30
/// fixed-point domain with `>>30` products - the same recurrence
/// `cg_render::poly::rotate_entry_stack` applies to model vertices.
pub(super) fn attitude_rotate_offset(
    offset_x: i64,
    offset_z: i64,
    offset_y: i64,
    pitch: u32,
    roll: u32,
    yaw: u32,
) -> (i64, i64, i64) {
    let (roll_cos, roll_sin) = (cg_render::voxel_cos(roll), cg_render::voxel_sin(roll));
    let (pitch_cos, pitch_sin) = (cg_render::voxel_cos(pitch), cg_render::voxel_sin(pitch));
    let (yaw_cos, yaw_sin) = (cg_render::voxel_cos(yaw), cg_render::voxel_sin(yaw));
    let (mut local_x, mut local_z, mut local_y) = (offset_x, offset_z, offset_y);
    if roll != 0 {
        let rolled_x = (local_x * roll_cos - local_y * roll_sin) >> 30;
        let rolled_y = (local_y * roll_cos + local_x * roll_sin) >> 30;
        local_x = rolled_x;
        local_y = rolled_y;
    }
    if pitch != 0 {
        let pitched_z = (local_z * pitch_cos + local_y * pitch_sin) >> 30;
        let pitched_y = (local_y * pitch_cos - local_z * pitch_sin) >> 30;
        local_z = pitched_z;
        local_y = pitched_y;
    }
    if yaw != 0 {
        let yawed_x = (local_x * yaw_cos + local_z * yaw_sin) >> 30;
        let yawed_z = (local_z * yaw_cos - local_x * yaw_sin) >> 30;
        local_x = yawed_x;
        local_z = yawed_z;
    }
    (local_x, local_z, local_y)
}

fn sum_entries(entries: &[cg_mission::TransformEntry]) -> (u32, u32, u32) {
    let mut pitch = 0u32;
    let mut roll = 0u32;
    let mut yaw = 0u32;
    for entry in entries {
        pitch = pitch.wrapping_add(entry.pitch);
        roll = roll.wrapping_add(entry.roll);
        yaw = yaw.wrapping_add(entry.yaw);
    }
    (pitch, yaw, roll)
}

/// Evaluate one node in an articulated assembly. Attachment displacement
/// is rotated through the parent's transform depth before the child's own
/// joint is appended - the central ordering requirement of the oracle plot
/// verbs. Positions are cumulative down the chain.
pub(super) fn evaluate_part_pose(
    parts: &[ObjectRenderPart],
    part_index: usize,
    root_entry: cg_mission::TransformEntry,
    object_pos: (i64, i64, i64),
    state: &cg_mission::ArticulationState,
    memo: &mut Vec<Option<PartPose>>,
) -> Option<PartPose> {
    if let Some(cached_pose) = memo.get(part_index).and_then(|slot| slot.as_ref()) {
        return Some(cached_pose.clone());
    }
    let part = parts.get(part_index)?;
    let joint = cg_mission::assembly_joint(part.assembly.role, state);
    let (base_pos, mut entries) = if let Some(parent_index) = part.assembly.attach_parent {
        let parent = evaluate_part_pose(parts, parent_index, root_entry, object_pos, state, memo)?;
        let parent_part = parts.get(parent_index)?;
        let attachment_offset = parent_part
            .model
            .attachments
            .get(part.assembly.attachment)
            .copied()
            .unwrap_or([0; 3]);
        // Oracle 3DO axes are raw x lateral, raw y longitudinal (positive
        // aft), and raw z vertical. `attachment_displacement` consumes that
        // native vector order x,z,y after the exact SHRD scale extraction.
        let (disp_x, disp_z, disp_alt) = cg_mission::attachment_displacement(
            attachment_offset,
            87_381,
            &parent.entries,
            parent.entries.len(),
        );
        (
            (
                parent.x.wrapping_add(disp_x as i64),
                parent.z.wrapping_add(disp_z as i64),
                parent.y.wrapping_add(disp_alt as i64),
            ),
            parent.entries.clone(),
        )
    } else {
        (object_pos, vec![root_entry])
    };
    if joint != cg_mission::TransformEntry::default() {
        entries.push(joint);
    }
    let (pitch, yaw, roll) = sum_entries(&entries);
    let pose = PartPose {
        x: base_pos.0,
        z: base_pos.1,
        y: base_pos.2,
        pitch,
        yaw,
        roll,
        entries,
    };
    if memo.len() <= part_index {
        memo.resize(part_index + 1, None);
    }
    memo[part_index] = Some(pose.clone());
    Some(pose)
}

pub(super) fn animation_registers(binding: &ObjectRenderBinding, frame: u8) -> [u8; 8] {
    let mut regs = [0u8; 8];
    // The object plot prologue copies the low byte of the object's animated-
    // structure frame cell into the template-selected register. The register
    // table itself is global in the oracle; here it is instance-local because
    // every rendered model carries its own object state.
    let register = binding.move_control.unwrap_or(0) as u8 as usize;
    if (1..=7).contains(&register) {
        regs[register] = frame;
    }
    regs
}

/// One's-complement magnitude exactly as produced by the oracle visibility
/// pass: `sar sign,31; xor magnitude,sign` with no following subtraction.
/// Negative inputs are `abs(v)-1`; positive inputs are unchanged.
#[inline]
fn visibility_abs32(value: i32) -> u32 {
    (value ^ (value >> 31)) as u32
}

#[inline]
fn visibility_imul_high(first: i32, second: i32) -> i32 {
    ((first as i64 * second as i64) >> 32) as i32
}

/// Camera-space forward depth and rightward lateral displacement in the
/// exact integer form used by `object_visibility_collect`. The oracle doubles
/// the wrapped x/z deltas before signed 32×32 multiplication against its
/// amplitude-0x7fffffff trig pair; taking only the high dword makes the net
/// scale approximately world units rather than half units.
fn visibility_depth_lateral(delta_x: i64, delta_z: i64, yaw: u32) -> (i32, i32) {
    let (cos31, sin31) = cg_mission::trig_pair(yaw);
    let x2 = (delta_x as i32).wrapping_mul(2);
    // The oracle forms the z term as camera-z minus object-z before doubling.
    let zneg2 = (delta_z as i32).wrapping_neg().wrapping_mul(2);
    let forward = visibility_imul_high(cos31, zneg2).wrapping_sub(visibility_imul_high(sin31, x2));
    let lateral = visibility_imul_high(cos31, x2).wrapping_add(visibility_imul_high(sin31, zneg2));
    (forward, lateral)
}

pub(super) struct ObjectVisibility {
    octant: u32,
    #[allow(dead_code)]
    pub(super) depth_plus_radius: i32,
    pub(super) slot: usize,
}

/// DAT_004299c9/DAT_004299c8/DAT_0042988a byte chain at 0042c489..0042c5fa.
/// `framebuffer_pitch` is DAT_0045188c and `viewport_width` is DAT_004299c0
/// (the current world aperture). The integer ratio is clamped to three before
/// the +3 bias; DAT_004299c8 is statically one. The final scale is
/// `(zoom_scalar >> 0x18) << (c9 + 1)`.
pub(super) fn object_lod_depth_scale(
    zoom_scalar: u32,
    framebuffer_pitch: i64,
    viewport_width: i64,
) -> u64 {
    if framebuffer_pitch <= 0 || viewport_width <= 0 {
        return 2_048;
    }
    let ratio = ((viewport_width / 2).wrapping_add(framebuffer_pitch) / viewport_width).clamp(0, 3);
    let c9 = ratio as u32 + 3;
    u64::from(zoom_scalar >> 24) << (c9 + 1)
}

/// Round exactly like x87 `FISTP` after `FNINIT` for the finite positive
/// magnitudes used by the zoom trig helper.
fn nearest_even(value: f64) -> i32 {
    value.round_ties_even() as i32
}

/// x87 helper 00453133: sine/cosine at full-turn angle `angle`, scaled by
/// floating-point `0x7fffffff` and rounded to nearest even.
fn object_x87_trig31(angle: u32) -> (i32, i32) {
    let radians = std::f64::consts::PI * f64::from(angle) / (1u32 << 31) as f64;
    let amplitude = i32::MAX as f64;
    (
        nearest_even(radians.sin() * amplitude),
        nearest_even(radians.cos() * amplitude),
    )
}

/// DAT_004298f2 view-plane scale at 0042c673..0042c695. The x87 zoom tangent
/// is q17; the reciprocal multiply is unsigned against the clamped roll
/// cosine lane DAT_004298fa, with the final result multiplied by four. At
/// stock zoom and zero roll this is exactly 0xfc0c rather than unity.
pub(super) fn object_view_plane_scale(zoom_scalar: u32, roll: u32) -> i32 {
    let (fov_sin, fov_cos) = object_x87_trig31(zoom_scalar >> 1);
    if fov_sin <= 0 || fov_cos <= 0 {
        return 0;
    }
    let tan_q17 = ((fov_sin as u64) << 17) / fov_cos as u64;
    let denominator = tan_q17.wrapping_add(2_048);
    if denominator == 0 {
        return 0;
    }
    let reciprocal = (1u64 << 32) / denominator;
    let (_, roll_cos) = cg_render::camera::clamped_roll_trig31(roll);
    if roll_cos <= 0 {
        return 0;
    }
    let high = (reciprocal * roll_cos as u64) >> 32;
    ((high as u32).wrapping_mul(4)) as i32
}

/// Enhanced Render Distance preset levels. Level 0 is stock; each step
/// raises the view-range multiplier applied to terrain mip quality, object
/// LOD/cull distances, and object fog range. The table is the single
/// source of truth shared by the config parser, the Options slider, and
/// the replay flag.
pub(crate) const RENDER_DISTANCE_LEVEL_COUNT: usize = 10;
/// Rational `(num, den)` range multiplier per level: 1.0x, 1.25x, 1.5x,
/// 2.0x, 3.0x, 4.0x, 5.0x, 7.5x, 10.0x, 15.0x.
pub(crate) const RENDER_DISTANCE_SCALE: [(u64, u64); RENDER_DISTANCE_LEVEL_COUNT] = [
    (1, 1),
    (5, 4),
    (3, 2),
    (2, 1),
    (3, 1),
    (4, 1),
    (5, 1),
    (15, 2),
    (10, 1),
    (15, 1),
];
/// Level corresponding to the original boolean enhanced-distance preset.
/// This remains fixed as new high-end levels are added.
pub(crate) const RENDER_DISTANCE_LEGACY_TRUE_LEVEL: u8 = 3;

/// Options-row label for a render-distance slider level. This is shared by
/// the frontend Video page and BAR0's live in-mission Video rows.
pub(crate) fn render_distance_level_label(level: u8) -> &'static str {
    match level.min(RENDER_DISTANCE_LEVEL_COUNT as u8 - 1) {
        0 => "OFF",
        1 => "1.25X",
        2 => "1.5X",
        3 => "2X",
        4 => "3X",
        5 => "4X",
        6 => "5X",
        7 => "7.5X",
        8 => "10X",
        _ => "15X",
    }
}

/// Cycle one render-distance level in the direction used by the menu rows.
pub(crate) fn cycle_render_distance_level(level: u8, forward: bool) -> u8 {
    let count = RENDER_DISTANCE_LEVEL_COUNT as u8;
    let level = level.min(count - 1);
    if forward {
        (level + 1) % count
    } else if level == 0 {
        count - 1
    } else {
        level - 1
    }
}

/// Rational view-range multiplier consumed by the object visibility chain.
/// `expand` scales distances outward (cull window); `attenuate` shrinks the
/// inverse-depth LOD scale by the same factor so fixed cutoff quanta are
/// reached at proportionally greater world depth. Level 0 is the identity
/// and reproduces the byte-exact oracle arithmetic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ObjectRangeScale {
    pub(crate) num: u64,
    pub(crate) den: u64,
}

impl ObjectRangeScale {
    /// Stock oracle range - every comparison is bit-identical to the
    /// unmodified visibility chain.
    pub const STOCK: Self = Self { num: 1, den: 1 };

    /// Scale for a preset level; out-of-range levels clamp to the table.
    pub fn for_level(level: u8) -> Self {
        let (num, den) =
            RENDER_DISTANCE_SCALE[level.min(RENDER_DISTANCE_LEVEL_COUNT as u8 - 1) as usize];
        Self { num, den }
    }

    /// Multiply a distance-domain quantity by the range factor.
    fn expand(&self, value: u64) -> u64 {
        value * self.num / self.den
    }

    /// Shrink an inverse-depth scale by the range factor.
    fn attenuate(&self, value: u64) -> u64 {
        value * self.den / self.num
    }
}

/// Byte-decoded `object_visibility_collect` rejection chain plus the three
/// slot LOD comparisons. This is kept pure so object-class distance tests can
/// exercise the same boundary arithmetic used by rendering.
///
/// `range_scale` is the non-oracle Enhanced Render Distance preset: STOCK is
/// the byte-exact oracle path. Higher levels expand the octagonal/cull
/// window (`radius * 0x50` times the level factor) and attenuate the
/// effective `DAT_0042988a`-space depth scale by the same factor, so every
/// LOD transition and the outer visibility boundary move outward while the
/// oracle comparison order and cutoff constants are preserved.
pub(super) fn visibility_plot_slot_scaled(
    delta_x: i64,
    delta_z: i64,
    delta_alt: i32,
    yaw: u32,
    cull_radius: i64,
    lod_cutoffs: [Option<i32>; 2],
    lod_depth_scale: u64,
    view_plane_scale: i32,
    range_scale: ObjectRangeScale,
) -> Option<ObjectVisibility> {
    let radius32 = cull_radius as u32;
    let radius_i32 = radius32 as i32;
    let cull_window = range_scale.expand(radius32.wrapping_mul(80) as u64);
    let (adx, adz) = (
        visibility_abs32(delta_x as i32),
        visibility_abs32(delta_z as i32),
    );
    let (major, minor) = (adx.max(adz), adx.min(adz));
    let octant = major.wrapping_add((minor >> 4).wrapping_mul(5));
    if adx as u64 >= cull_window || adz as u64 >= cull_window || octant as u64 >= cull_window {
        return None;
    }

    let (forward_depth, lateral) = visibility_depth_lateral(delta_x, delta_z, yaw);
    if forward_depth as i64 > cull_window.min(i32::MAX as u64) as i64 {
        return None;
    }
    let depth_plus_radius = forward_depth.wrapping_add(radius_i32);
    if depth_plus_radius < 0 {
        return None;
    }

    // Horizontal view-plane allowances at 00450b08..00450b3a. The oracle
    // first multiplies lateral displacement by DAT_004298f2 with the
    // signed SHRD-16 product extraction. After that scaling the chain is
    // `scaled-2r > depth+r` or `-scaled-2r > depth+r` rejects.
    let scaled_lateral = ((lateral as i64 * view_plane_scale as i64) >> 16) as i32;
    let two_radii = radius_i32.wrapping_mul(2);
    if scaled_lateral.wrapping_sub(two_radii) > depth_plus_radius
        || scaled_lateral.wrapping_neg().wrapping_sub(two_radii) > depth_plus_radius
    {
        return None;
    }

    // Vertical rejection at 00450b40..00450b62. The oracle's `jbe` after the
    // radius subtraction skips this test whenever abs(dy) <= radius; only a
    // positive excess is quartered and compared against depth plus radius.
    let vertical_abs = visibility_abs32(delta_alt);
    if vertical_abs > radius32 && (((vertical_abs - radius32) >> 2) as i32) > depth_plus_radius {
        return None;
    }

    // DAT_0042988a is per-frame projection state, not a constant: optical
    // zoom changes its high-byte seed and narrow insets change DAT_004299c9
    // through the backing-width/viewport-width ratio. Callers supply the
    // byte-chain value computed by `object_lod_depth_scale`. The enhanced
    // range preset attenuates it so the fixed .AI cutoff quanta are reached
    // at proportionally greater world depth.
    let effective_lod_scale = range_scale.attenuate(lod_depth_scale);
    let scaled = (((depth_plus_radius as u32) as u64 * effective_lod_scale) >> 32) as u32;
    let mut slot = 0usize;
    if let Some(cutoff) = lod_cutoffs[0] {
        if scaled >= cutoff as u32 {
            slot = 1;
        }
    }
    if slot == 1 {
        if let Some(cutoff) = lod_cutoffs[1] {
            if scaled >= cutoff as u32 {
                slot = 2;
            }
        }
    }
    Some(ObjectVisibility {
        octant,
        depth_plus_radius,
        slot,
    })
}

/// Stock-full-viewport zero-roll compatibility wrapper used by pure
/// boundary tests. Runtime rendering passes both per-frame scales
/// explicitly.
#[cfg(test)]
pub(super) fn visibility_plot_slot(
    dx: i64,
    dz: i64,
    dy: i32,
    yaw: u32,
    cull_radius: i64,
    lod_cutoffs: [Option<i32>; 2],
) -> Option<ObjectVisibility> {
    visibility_plot_slot_scaled(
        dx,
        dz,
        dy,
        yaw,
        cull_radius,
        lod_cutoffs,
        0x800,
        0xfc0c,
        ObjectRangeScale::STOCK,
    )
}

/// A render binding is valid only while the fixed object slot still contains
/// the live/dead mission type that binding was built for. Oracle object slots
/// are reused wholesale after retirement; keying visuals only by slot would
/// otherwise make a recycled ordnance slot inherit the prior object's model
/// (for example, a cannon bullet briefly rendered as a hangar).
pub(super) fn object_binding_matches_current_type(
    sim: &cg_core::Sim,
    binding: &ObjectRenderBinding,
) -> bool {
    let Some(object) = sim.objects.get_index(binding.id.index) else {
        return false;
    };
    let current_id = cg_core::object::ObjectId {
        index: binding.id.index,
        generation: object.generation,
    };
    sim.object_type_index(current_id).is_some_and(|current| {
        current == binding.type_index || binding.dead_type_index == Some(current)
    })
}

/// Slot-indexed first-binding table for presentation scans. Object slots are
/// fixed oracle table indices, while render bindings are vector-ordered;
/// keeping only the first entry for a slot exactly preserves the result of
/// the former `.iter().find(binding.id.index == slot)` scan even when a stale
/// mission binding and a dynamically cloned replacement coexist.
pub(super) fn first_object_binding_indices_by_slot(
    object_models: &[ObjectRenderBinding],
) -> [usize; cg_core::object::ORACLE_OBJECT_TABLE_SLOTS] {
    let mut lookup = [usize::MAX; cg_core::object::ORACLE_OBJECT_TABLE_SLOTS];
    for (binding_index, binding) in object_models.iter().enumerate() {
        if let Some(slot) = lookup.get_mut(binding.id.index as usize) {
            if *slot == usize::MAX {
                *slot = binding_index;
            }
        }
    }
    lookup
}

/// Resolve the first vector binding for one object-table slot through a table
/// built by [`first_object_binding_indices_by_slot`].
pub(super) fn first_object_binding_for_slot<'a>(
    object_models: &'a [ObjectRenderBinding],
    lookup: &[usize],
    slot: u32,
) -> Option<&'a ObjectRenderBinding> {
    lookup
        .get(slot as usize)
        .copied()
        .and_then(|binding_index| object_models.get(binding_index))
}

/// Exclusive presentation owner for the local player object's external visual.
///
/// The live player airframe is not an ordinary object binding in the local
/// cockpit path: CPU and GPU rendering both have a special articulated
/// PLAYER.AI/COMA pass. Once destruction retemplates that same object slot to
/// a wreck record, the ordinary binding owns the visual instead. The decision
/// is deliberately type-driven rather than hull/death-flag driven: a falling
/// dead airframe still uses the articulated live model until the authoritative
/// type morphs to the wreck record, while a respawn returns to the live
/// sentinel/unregistered player type and restores this pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlayerVisualOwner {
    /// No current-generation live object exists for the local player handle.
    Absent,
    /// The live player airframe type owns the visual through the articulated
    /// PLAYER.AI/COMA pass.
    ArticulatedOwnship,
    /// A mission/destruction type (grounded or airborne wreck) owns the visual
    /// through the ordinary object-render binding.
    ObjectBinding,
}

/// Resolve the exclusive local-player visual owner from the authoritative
/// presentation view. `u32::MAX` is the explicitly registered player sentinel;
/// the network view normalizes it to `None`, so both denote the live airframe.
pub(crate) fn player_visual_owner(view: &MissionView) -> PlayerVisualOwner {
    let Some(player_id) = view.player else {
        return PlayerVisualOwner::Absent;
    };
    let Some(entry) = view.object_by_generation(player_id) else {
        return PlayerVisualOwner::Absent;
    };
    if !entry.object.alive {
        return PlayerVisualOwner::Absent;
    }
    match entry.type_index {
        None | Some(u32::MAX) => PlayerVisualOwner::ArticulatedOwnship,
        Some(_) => PlayerVisualOwner::ObjectBinding,
    }
}

/// The object passed to the special articulated ownship render paths, or
/// `None` when the camera is a cockpit/interior view, when the wreck/object
/// binding owns the slot, or when no current-generation visual exists. The
/// camera gate lives in this shared decision so CPU and GPU extraction cannot
/// diverge over cockpit, external, death-camera, and respawn views.
pub(crate) fn articulated_player_visual_object<'a>(
    view: &'a MissionView,
    external_camera: bool,
) -> Option<&'a cg_core::Object> {
    if !external_camera || player_visual_owner(view) != PlayerVisualOwner::ArticulatedOwnship {
        return None;
    }
    view.player_object().map(|entry| &entry.object)
}

/// Wholesale in-place retemplate of one render binding to the slot's current
/// runtime type. Death morphs rebind the slot to the wreck template, first
/// preserving the replaced live binding so the transition is reversible:
/// multiplayer respawn returns the object to its live type, which has no
/// dead-template table entry (the player airframe sentinel type never does),
/// so the restore arm is the only path that can bring the live visual back.
/// Returns whether the binding changed.
pub(super) fn retemplate_binding(
    binding: &mut ObjectRenderBinding,
    current: u32,
    dead_object_templates: &std::collections::HashMap<u32, ObjectRenderBinding>,
) -> bool {
    if let Some(template) = dead_object_templates.get(&current) {
        let live_template = binding.live_template.clone().or_else(|| {
            let mut original = binding.clone();
            original.live_template = None;
            Some(Box::new(original))
        });
        *binding = template.clone();
        binding.live_template = live_template;
        return true;
    }
    if let Some(live) = binding.live_template.clone() {
        if live.type_index == current {
            *binding = (*live).clone();
            return true;
        }
    }
    false
}

/// Clone type-level dead/rubble templates onto replacement objects spawned
/// after mission load. Slots are the deduplication key because oracle object
/// identity is slot-based; the type check above is what prevents a recycled
/// slot from inheriting an unrelated model.
pub(super) fn sync_dynamic_object_render_bindings_into(
    sim: &cg_core::Sim,
    object_models: &mut Vec<ObjectRenderBinding>,
    dead_object_templates: &std::collections::HashMap<u32, ObjectRenderBinding>,
) {
    // In-place retemplate follow-up: the oracle aircraft death morphs the
    // slot to fixed type records (airborne 0x10, grounded helicopter 0xe)
    // rather than the spawn-time adjacent/fallback dead resolution, so a
    // single `dead_type_index` cannot cover every death path. When the
    // live binding no longer matches either of its baked-in types, rebind
    // the slot wholesale from the runtime type's template. The rewrite is
    // idempotent - after it, `type_index` is the current type - and it
    // preserves vector position for the first-binding lookup contract.
    object_models.retain_mut(|binding| {
        let Some(object) = sim.objects.get_index(binding.id.index) else {
            return true;
        };
        if !object.alive {
            return true;
        }
        let current_id = cg_core::object::ObjectId {
            index: binding.id.index,
            generation: object.generation,
        };
        let current_type_matches = sim.object_type_index(current_id).is_some_and(|current| {
            current == binding.type_index || binding.dead_type_index == Some(current)
        });
        if object.generation != binding.id.generation {
            // A generation change means the oracle slot now contains a new
            // entity. A same-type binding is type-level geometry and may be
            // rekeyed to that entity, but the previous entity's preserved
            // live-template chain must never cross the identity boundary.
            // Different-type bindings are retired so they cannot occupy the
            // slot and starve the new occupant's fresh template below.
            if !current_type_matches {
                return false;
            }
            binding.live_template = None;
            binding.id = current_id;
            return true;
        }
        let Some(current) = sim.object_type_index(current_id) else {
            return true;
        };
        if current == binding.type_index || binding.dead_type_index == Some(current) {
            return true;
        }
        if retemplate_binding(binding, current, dead_object_templates) {
            binding.id = current_id;
        }
        true
    });
    let mut bound_slots = object_models
        .iter()
        .map(|binding| binding.id.index)
        .collect::<std::collections::HashSet<_>>();
    for (object_index, object) in sim.objects.iter_indexed() {
        if !object.alive || bound_slots.contains(&object_index) {
            continue;
        }
        let object_id = cg_core::object::ObjectId {
            index: object_index,
            generation: object.generation,
        };
        let Some(type_index) = sim.object_type_index(object_id) else {
            continue;
        };
        let Some(template) = dead_object_templates.get(&type_index) else {
            continue;
        };
        let mut binding = template.clone();
        binding.id = object_id;
        object_models.push(binding);
        bound_slots.insert(object_index);
    }
}

/// View-driven form of dynamic render-binding synchronization. The
/// multiplayer thin client never steps its startup mirror, so destruction
/// replacement objects and in-place type morphs exist only in the network
/// replica/view. The type
/// transition rules are identical to the sim-driven form; entity identity is
/// stricter because the wire contract defines an object as `(index,
/// generation)`. Player airframes intentionally carry the sentinel type
/// `u32::MAX`; after strict generation matching that sentinel is safe
/// because slot reuse bumps the generation.
pub(super) fn sync_dynamic_object_render_bindings_view(
    view: &MissionView,
    object_models: &mut Vec<ObjectRenderBinding>,
    dead_object_templates: &std::collections::HashMap<u32, ObjectRenderBinding>,
) {
    object_models.retain_mut(|binding| {
        let Some(entry) = view.object(binding.id.index) else {
            return true;
        };
        if !entry.object.alive {
            return true;
        }
        let current = entry.type_index.unwrap_or(u32::MAX);
        let current_type_matches =
            current == binding.type_index || binding.dead_type_index == Some(current);
        if entry.generation != binding.id.generation {
            // Wire identity is strict: a new generation is a different entity
            // even when packet loss/reordering hid the retirement. Rekey only
            // type-compatible geometry and deliberately drop the old entity's
            // preserved live-template chain; otherwise retire the stale
            // binding so the fresh-entity pass below can bind this slot.
            if !current_type_matches {
                return false;
            }
            binding.live_template = None;
            binding.id = entry.id();
            return true;
        }
        if current_type_matches {
            return true;
        }
        if retemplate_binding(binding, current, dead_object_templates) {
            binding.id = entry.id();
        }
        true
    });
    let mut bound_slots = object_models
        .iter()
        .map(|binding| binding.id.index)
        .collect::<std::collections::HashSet<_>>();
    for entry in &view.objects {
        if !entry.object.alive || bound_slots.contains(&entry.index) {
            continue;
        }
        let Some(type_index) = entry.type_index else {
            continue;
        };
        let Some(template) = dead_object_templates.get(&type_index) else {
            continue;
        };
        let mut binding = template.clone();
        binding.id = entry.id();
        object_models.push(binding);
        bound_slots.insert(entry.index);
    }
}

/// Render one generic plot assembly's parts for an object - the shared
/// inner half of `render_object_binding` after visibility/LOD/dead-template
/// selection, also used directly by the non-COMA player ownship path.
/// TIRE/TANK/HELO/WOLF/SOCK/PUMP evaluate the byte-decoded cumulative
/// attachment chain and per-role joint rotations; rigid assemblies place
/// parts through the tree-clump compatibility offsets.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_assembly_parts(
    frame: &mut Frame,
    parts: &[ObjectRenderPart],
    plot_verb: &str,
    object: &cg_core::object::Object,
    move_rate: Option<i32>,
    anim_regs: &[u8; 8],
    pcam: &cg_render::poly::PolyCamera,
    tick: i64,
    wind_strength: u32,
    fog_row: Option<(&[u8], u8)>,
    ground_articulation: Option<cg_core::sim::GroundAiState>,
    draw_rotors: bool,
) {
    let verb_is = |name: &str| plot_verb.eq_ignore_ascii_case(name);
    let articulated = [
        "TIRE", "TANK", "WTNK", "2SA6", "NANU", "SHAL", "HELO", "WOLF", "CHIN", "CHI2", "PROP",
        "SOCK", "PUMP",
    ]
    .iter()
    .any(|name| verb_is(name));

    // Dynamic oracle articulation inputs available in the current runtime.
    // TIRE consumes the raw DAT_00474d80 actual-steering lane (the plot
    // itself negates it); TANK consumes the actual servoed turret yaw and
    // gun elevation lanes. Objects without ground AI keep zero articulation.
    let pump_rate = if verb_is("PUMP") {
        move_rate.unwrap_or(0).max(0) as u32
    } else {
        0
    };
    let pump_theta = pump_rate
        .wrapping_shl(19)
        .wrapping_mul(tick.max(0) as u32);
    // integrate_airframe maintains the oracle's aa84d80-style wrapping
    // rotor-angle accumulator; multiplying the instantaneous rail by tick
    // would be wrong during spool-up/down.
    let rotor_angle = visual_rotor_angle(object.dynamics.rotor_angle);
    let gust_strength = wind_strength;
    let (steering, turret_yaw, gun_elevation) = ground_articulation
        .map(|ground| {
            (
                ground.steering_angle(),
                ground.actual_turret_yaw,
                ground.actual_turret_pitch as u32,
            )
        })
        .unwrap_or((0, 0, 0));
    // NANU/SHAL/TNK2-family radar movers advance their object radar lane by
    // `rate << 0x13` per tick (byte-confirmed in the SHAL move prologue).
    // With a zero spawn lane the wrapping accumulator is exactly rate-step
    // times tick modulo 2^32. This lane is deliberately separate from the
    // steering-angle lane used by wheeled steering plots.
    let radar_rate = if verb_is("2SA6") || verb_is("NANU") || verb_is("SHAL") {
        move_rate.unwrap_or(0).max(0) as u32
    } else {
        0
    };
    let radar_spin = radar_rate
        .wrapping_shl(19)
        .wrapping_mul(tick.max(0) as u32);
    let state = cg_mission::ArticulationState {
        steering,
        turret_yaw,
        gun_elevation,
        rotor_angle,
        radar_spin,
        // HELO booleanizes DAT_00494d80 as `(lift_state >>> 9) >= 1`;
        // lift_inst is the flight model's aa94d80 equivalent.
        rotor_blur: (object.dynamics.lift_inst as u32) >= 512,
        wind_yaw: object.yaw,
        sock_joints: [
            // The SOCK behavior spring-chases joint1 in object.rotor; joints
            // two and three are direct assignments of the gust function.
            object.rotor as u32,
            cg_mission::sock_joint23(gust_strength),
            cg_mission::sock_joint23(gust_strength),
        ],
        pump_theta,
    };
    let root_entry = cg_mission::TransformEntry {
        pitch: object.pitch,
        roll: object.roll,
        // SOCK's pole is yaw-independent; wind yaw enters at fabric joint 1.
        yaw: if verb_is("SOCK") { 0 } else { object.yaw },
    };
    let object_pos = (object.x, object.z, object.alt);
    let mut memo: Vec<Option<PartPose>> = vec![None; parts.len()];

    for (part_index, part) in parts.iter().enumerate() {
        if !draw_rotors
            && matches!(
                part.assembly.role,
                cg_mission::AssemblyRole::MainRotor { .. }
                    | cg_mission::AssemblyRole::TailRotor { .. }
                    | cg_mission::AssemblyRole::CoaxialRotor { .. }
            )
        {
            continue;
        }
        if !cg_mission::assembly_role_visible(part.assembly.role, &state) {
            continue;
        }
        let mut pose_x = object.x;
        let mut pose_z = object.z;
        let mut pose_alt = object.alt;
        let mut pose_pitch = object.pitch;
        let mut pose_roll = object.roll;
        let mut pose_yaw = object.yaw;
        let mut attitude_entries = Vec::new();

        if articulated {
            if let Some(pose) =
                evaluate_part_pose(parts, part_index, root_entry, object_pos, &state, &mut memo)
            {
                pose_x = pose.x;
                pose_z = pose.z;
                pose_alt = pose.y;
                pose_pitch = pose.pitch;
                pose_yaw = pose.yaw;
                pose_roll = pose.roll;
                attitude_entries = pose
                    .entries
                    .iter()
                    .map(|entry| cg_render::poly::AttitudeEntry {
                        pitch: entry.pitch,
                        roll: entry.roll,
                        yaw: entry.yaw,
                    })
                    .collect();
            }
        } else {
            let offset_x = (part.model_offset[0] as i64 * 87_381) >> 16;
            let offset_y = (part.model_offset[1] as i64 * 87_381) >> 16;
            let offset_z = (part.model_offset[2] as i64 * 87_381) >> 16;
            let local_x = offset_x;
            let local_z = offset_y;
            let local_y = offset_z;
            // Part offsets are body-frame displacements from the object
            // origin, so they must follow the SAME roll/pitch/yaw attitude
            // the vertex transform applies - in the oracle plane order
            // (roll x/y, pitch z/y, then yaw x/z). A yaw-only offset leaves
            // tree-clump canopies at their upright attachment points while
            // the trunk's TIPS/TOWR pitch topple rotates the trunk vertices,
            // which is the detached-foliage fall apart. At zero pitch/roll
            // the roll and pitch planes are exact identities, so standing
            // trees keep bit-identical placement.
            let (local_x, local_z, local_y) = attitude_rotate_offset(
                local_x,
                local_z,
                local_y,
                object.pitch,
                object.roll,
                object.yaw,
            );
            pose_x += local_x;
            pose_z += local_z;
            pose_alt += local_y;
        }

        let use_attitude_stack = articulated && !attitude_entries.is_empty();
        let instance = cg_render::poly::Instance {
            model: &part.model,
            x: pose_x,
            y: pose_alt,
            z: pose_z,
            yaw: if use_attitude_stack {
                0
            } else if part.camera_facing {
                pcam.yaw
            } else {
                pose_yaw
            },
        };
        if use_attitude_stack {
            cg_render::poly::render_instance_attitude_fogged(
                frame,
                &instance,
                pcam,
                cg_render::voxel_sin,
                cg_render::voxel_cos,
                anim_regs,
                &attitude_entries,
                fog_row,
            );
        } else {
            cg_render::poly::render_instance_pose_fogged(
                frame,
                &instance,
                pcam,
                cg_render::voxel_sin,
                cg_render::voxel_cos,
                anim_regs,
                pose_pitch,
                pose_roll,
                fog_row,
            );
        }
    }
}

/// Render one mission object's plot assembly. Tree clumps retain their
/// camera-facing compatibility path; TIRE/TANK/HELO/WOLF/SOCK/PUMP evaluate the
/// byte-decoded cumulative attachment chain and per-role joint rotations.
///
/// The oracle's polygon-render visibility pass (`object_visibility_collect`,
/// 00450a71) first rejects objects outside an octagonal radius×0x50 window
/// using major+5/16·minor. It then rejects forward depths beyond that window
/// or behind the camera radius, applies the view-plane radius allowances, and
/// stores camera-forward depth plus the object radius (clamped at zero); the
/// plot passes select the three LOD routines by high32(DAT_0042988a × depth).
/// In the normal cockpit frame DAT_0042988a is 0x800. The sound-volume
/// byte at DAT_00466d80 belongs to the positional-audio/marker pass
/// 004b2978, not this polygon object cull. `fog` carries the mission shade table and terrain maximum march distance in cells; every part then
/// renders through the matching haze row so distant objects fade exactly like
/// the terrain.
pub(super) fn render_object_binding(
    frame: &mut Frame,
    binding: &ObjectRenderBinding,
    object: &cg_core::object::Object,
    structure_animation_frame: u8,
    pcam: &cg_render::poly::PolyCamera,
    tick: i64,
    wind_strength: u32,
    fog: Option<(&[u8], i32)>,
    ground_articulation: Option<cg_core::sim::GroundAiState>,
    aircraft_articulation: Option<cg_core::sim::AircraftAiState>,
    player_lane_efams: bool,
    lod_depth_scale: u64,
    view_plane_scale: i32,
    range_scale: ObjectRangeScale,
) {
    // Object positions live in the signed-dword object position space.
    // The visual terrain period is eight times smaller; using it here would
    // teleport objects across repeat segments.
    let delta_x = cg_render::object_delta32(object.x - pcam.x);
    let delta_z = cg_render::object_delta32(object.z - pcam.z);
    // Byte-exact signed-dword chain at 00450ae3..00450b66, shared with the
    // regression tests through `visibility_plot_slot`. Unlike the former
    // permissive path, objects behind the camera radius or outside the
    // oracle's view-plane allowances never enter the plot.
    let delta_alt = cg_render::object_delta32(object.alt - pcam.y) as i32;
    let Some(visibility) = visibility_plot_slot_scaled(
        delta_x,
        delta_z,
        delta_alt,
        pcam.yaw,
        binding.cull_radius,
        binding.lod_cutoffs,
        lod_depth_scale,
        view_plane_scale,
        range_scale,
    ) else {
        return;
    };
    let octant = visibility.octant;
    let slot = visibility.slot;
    let fog_row = fog.map(|(table, max_dist_cells)| {
        (
            table,
            cg_render::voxel::distance_fog_level_world(octant as i64, max_dist_cells),
        )
    });
    let dead = object.flags & cg_core::sim::OBJECT_DEAD_FLAG != 0 && !binding.dead_parts.is_empty();
    let live_parts: &[ObjectRenderPart] = if slot == 0 {
        &binding.parts
    } else {
        let lod_parts = &binding.lod_extra[slot - 1].1;
        if lod_parts.is_empty() {
            &binding.parts
        } else {
            lod_parts
        }
    };
    let parts: &[ObjectRenderPart] = if dead {
        &binding.dead_parts
    } else {
        live_parts
    };
    let plot_verb = if dead {
        binding.dead_plot_verb.as_str()
    } else if slot == 0 {
        binding.plot_verb.as_str()
    } else {
        binding.lod_extra[slot - 1].0.as_str()
    };
    let anim_regs = animation_registers(binding, structure_animation_frame);

    // High-detail COMA is a direct 23-part plot rather than a small regular
    // attachment chain. Mission WINGMAN objects use the same byte-decoded
    // part ordering and actuator rails as external ownship rendering; their
    // stores rail lives in the NPC WING state rather than the player-global
    // stores rail. The EFAMS module is a player-lane loadout choice, so NPC
    // COMA receives false while multiplayer player objects receive their own
    // replicated lane state.
    if !dead && slot == 0 && plot_verb.eq_ignore_ascii_case("COMA") {
        let table = ComaPartTable::Object(parts);
        let stores_rail = aircraft_articulation
            .map(|state| state.wing_aux_rail as u32)
            .unwrap_or(0);
        render_coma_ownship(frame, &table, object, stores_rail, player_lane_efams, pcam, fog_row, true);
        return;
    }

    render_assembly_parts(
        frame,
        parts,
        plot_verb,
        object,
        binding.move_rate,
        &anim_regs,
        pcam,
        tick,
        wind_strength,
        fog_row,
        ground_articulation,
        true,
    );
}

#[cfg(test)]
mod tests {
    use super::{
        animation_registers, coma_rotor_blur_selected, cycle_render_distance_level,
        render_distance_level_label, visual_rotor_angle, ObjectRangeScale, ObjectRenderBinding,
    };

    fn animated_binding(move_control: Option<i32>) -> ObjectRenderBinding {
        ObjectRenderBinding {
            id: cg_core::ObjectId { index: 0, generation: 1 },
            type_index: 0,
            dead_type_index: None,
            display_name: String::new(),
            object_class: 0,
            plot_verb: String::new(),
            dead_plot_verb: String::new(),
            move_verb: String::new(),
            move_rate: None,
            move_control,
            parts: Vec::new(),
            dead_parts: Vec::new(),
            cull_radius: 0,
            vertical_center: 0,
            upper_extent: 0,
            lod_cutoffs: [None, None],
            lod_extra: Vec::new(),
            live_template: None,
        }
    }

    #[test]
    fn render_distance_levels_preserve_existing_indexes_and_reach_15x() {
        assert_eq!(render_distance_level_label(6), "5X");
        assert_eq!(render_distance_level_label(7), "7.5X");
        assert_eq!(render_distance_level_label(8), "10X");
        assert_eq!(render_distance_level_label(9), "15X");
        assert_eq!(
            ObjectRangeScale::for_level(6),
            ObjectRangeScale { num: 5, den: 1 }
        );
        assert_eq!(
            ObjectRangeScale::for_level(7),
            ObjectRangeScale { num: 15, den: 2 }
        );
        assert_eq!(
            ObjectRangeScale::for_level(8),
            ObjectRangeScale { num: 10, den: 1 }
        );
        assert_eq!(
            ObjectRangeScale::for_level(9),
            ObjectRangeScale { num: 15, den: 1 }
        );
        assert_eq!(cycle_render_distance_level(8, true), 9);
        assert_eq!(cycle_render_distance_level(9, true), 0);
        assert_eq!(cycle_render_distance_level(0, false), 9);
    }

    #[test]
    fn animation_registers_copy_object_frame_into_template_selected_lane() {
        let binding = animated_binding(Some(5));
        assert_eq!(animation_registers(&binding, 3)[5], 3);
        assert_eq!(animation_registers(&binding, 7)[5], 7);
        assert_eq!(
            animation_registers(&animated_binding(Some(261)), 7)[5],
            7
        );
        assert!(animation_registers(&binding, 7)[..5]
            .iter()
            .all(|value| *value == 0));
        assert!(animation_registers(&binding, 7)[6..]
            .iter()
            .all(|value| *value == 0));

        for invalid in [None, Some(0), Some(8)] {
            assert_eq!(animation_registers(&animated_binding(invalid), 7), [0; 8]);
        }
    }

    #[test]
    fn coma_rotor_blur_matches_mixed_width_ground_contact_selector() {
        assert!(!coma_rotor_blur_selected(0, true));
        assert!(!coma_rotor_blur_selected(409, true));
        assert!(coma_rotor_blur_selected(410, true));
        assert!(coma_rotor_blur_selected(0, false));
        assert!(coma_rotor_blur_selected(409, false));
        assert!(coma_rotor_blur_selected(0x2000, true));
    }

    #[test]
    fn visual_rotor_angle_is_presentation_scaled_and_wrapping() {
        assert_eq!(visual_rotor_angle(0x0100_0000), 0x0800_0000);
        assert_eq!(visual_rotor_angle(0x3000_0000), 0x8000_0000);
    }
}
