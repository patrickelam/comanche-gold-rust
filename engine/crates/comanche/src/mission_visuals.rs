use crate::camera;
use crate::mission_objects::visibility_plot_slot_scaled;
use cg_render::Frame;

/// Prototype missile-view target selection while cg-core lacks the oracle's
/// reciprocal launcher/projectile link array: follow the youngest live
/// ordnance object, the closest available analogue of the most recently
/// fired projectile. The byte-exact link validity predicate lives in camera.rs.
///
/// Candidates are restricted to ordnance the local player owns: in
/// multiplayer every pilot's shots share the object table, and the
/// youngest-any scan let a remote player's launch hijack the camera.
/// `ordnance_owners` is written for every projectile a player slot
/// spawns, so an absent entry means AI/wingman ordnance - also excluded.
pub(crate) fn newest_ordnance_candidate(sim: &cg_core::Sim) -> Option<camera::MissileSnapshot> {
    let local_index = sim.player.map(|id| id.index);
    let mut best: Option<(i64, u32, camera::ObjectSnapshot)> = None;
    for (index, object) in sim.objects.iter_indexed() {
        if !(object.alive && object.behavior.is_ordnance()) {
            continue;
        }
        let owner = sim.ordnance_owner_link(cg_core::ObjectId {
            index,
            generation: object.generation,
        });
        if local_index.is_none() || owner != local_index {
            continue;
        }
        if best
            .as_ref()
            .map(|(age, _, _)| object.age < *age)
            .unwrap_or(true)
        {
            best = Some((object.age, index, camera::ObjectSnapshot::from(object)));
        }
    }
    best.map(|(_, index, object)| camera::MissileSnapshot { index, object })
}

/// Extracted oracle ordnance/effect models for the ordnance render pass.
/// Every member is optional independently - a missing archive entry drops
/// only that visual. Effect models are the byte-verified flipbook quads of
/// the visual-exact spec: their consecutive face records ARE the animation
/// frames, textures palette-resolved at load.
#[derive(Default)]
pub(crate) struct OrdnanceAssets {
    /// `rock_h.3do` - 46-vert detailed rocket, scaled depth < 3 only.
    pub(crate) rocket_h: Option<std::rc::Rc<cg_asset::three_do::Model>>,
    /// `rock_l.3do` - 12-vert textured dart, the rocket at normal range.
    pub(crate) rocket_l: Option<std::rc::Rc<cg_asset::three_do::Model>>,
    /// `bullet.3do` - small yellow tetrahedron, cannon near-range model.
    pub(crate) bullet: Option<std::rc::Rc<cg_asset::three_do::Model>>,
    /// `tra_h.3do` - GLUE smoke-trail ribbon, STRAIL01–05 frames.
    pub(crate) trail: Option<std::rc::Rc<cg_asset::three_do::Model>>,
    /// `flare.3do` - motor-flare screen quad, LF00–07 frames.
    pub(crate) flare: Option<std::rc::Rc<cg_asset::three_do::Model>>,
    /// `airboom.3do` - air explosion flipbook, 3EX_0000–0018.
    pub(crate) airboom: Option<std::rc::Rc<cg_asset::three_do::Model>>,
    /// `dirtboom.3do` - green/snow-theater land explosion flipbook, EXP01–23.
    pub(crate) dirtboom: Option<std::rc::Rc<cg_asset::three_do::Model>>,
    /// `dust.3do` - desert-theater land explosion flipbook, DST_0000–0029.
    pub(crate) dust: Option<std::rc::Rc<cg_asset::three_do::Model>>,
    /// `flames.3do` - persistent fire flipbook, FIRE00–03 looping frames.
    pub(crate) flames: Option<std::rc::Rc<cg_asset::three_do::Model>>,
    /// `deb01.3do` - first CHUNK debris variant.
    pub(crate) deb01: Option<std::rc::Rc<cg_asset::three_do::Model>>,
    /// `emb01.3do` - second CHUNK debris variant.
    pub(crate) emb01: Option<std::rc::Rc<cg_asset::three_do::Model>>,
    /// `wetu.3do` - water explosion flipbook, WET01–16.
    pub(crate) wetu: Option<std::rc::Rc<cg_asset::three_do::Model>>,
    /// `nuke2.3do` - large explosion flipbook, NUKE2_01–48.
    pub(crate) nuke2: Option<std::rc::Rc<cg_asset::three_do::Model>>,
    /// `sparks.3do` - bullet-impact flipbook, SPARK01–07.
    pub(crate) sparks: Option<std::rc::Rc<cg_asset::three_do::Model>>,
    /// `smoke.3do` - persistent smoke-plume flipbook, X000001–032.
    pub(crate) smoke: Option<std::rc::Rc<cg_asset::three_do::Model>>,
}

/// Per-pass render timings captured for the headless debug-frame harness.
/// The interactive path keeps these as data only; nothing is printed or
/// branching on them per frame.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RenderTiming {
    pub(crate) terrain: std::time::Duration,
    pub(crate) terrain_setup_sky: std::time::Duration,
    pub(crate) terrain_march: std::time::Duration,
    pub(crate) cloud_plane: std::time::Duration,
    pub(crate) objects: std::time::Duration,
    pub(crate) ordnance_effects: std::time::Duration,
    pub(crate) rotate_crop: std::time::Duration,
    pub(crate) whiteout: std::time::Duration,
    pub(crate) cockpit_hud: std::time::Duration,
    pub(crate) sensor_copy: std::time::Duration,
    pub(crate) cockpit_art: std::time::Duration,
    pub(crate) mfd_pages: std::time::Duration,
    pub(crate) output_copy: std::time::Duration,
    pub(crate) total: std::time::Duration,
}

impl RenderTiming {
    pub(crate) fn add_assign(&mut self, other: Self) {
        self.terrain += other.terrain;
        self.terrain_setup_sky += other.terrain_setup_sky;
        self.terrain_march += other.terrain_march;
        self.cloud_plane += other.cloud_plane;
        self.objects += other.objects;
        self.ordnance_effects += other.ordnance_effects;
        self.rotate_crop += other.rotate_crop;
        self.whiteout += other.whiteout;
        self.cockpit_hud += other.cockpit_hud;
        self.sensor_copy += other.sensor_copy;
        self.cockpit_art += other.cockpit_art;
        self.mfd_pages += other.mfd_pages;
        self.output_copy += other.output_copy;
        self.total += other.total;
    }

    pub(crate) fn scaled_micros(value: std::time::Duration, divisor: u32) -> f64 {
        value.as_secs_f64() * 1_000_000.0 / f64::from(divisor.max(1))
    }
}

/// Object state consumed by the ordnance/effect visual pass. TADS renders
/// through the same object-table visual population as the pilot view because
/// oracle scene rendering does not exempt projectiles or impact effects from
/// inset cameras.
#[derive(Clone, Copy)]
pub(crate) struct OrdnanceVisualObject {
    pub(crate) object_index: u32,
    pub(crate) behavior: cg_core::object::Behavior,
    pub(crate) flags: u32,
    pub(crate) x: i64,
    pub(crate) y: i64,
    pub(crate) z: i64,
    pub(crate) vx: i64,
    pub(crate) vy: i64,
    pub(crate) vz: i64,
    pub(crate) age: i64,
    pub(crate) yaw: u32,
    pub(crate) pitch: u32,
    pub(crate) roll: u32,
    /// Effect activity lane; for CHUNK debris bit 0 is the model variant and
    /// bits 1 upward carry the packed visual scale.
    pub(crate) damage: i64,
    /// Blast radius for ordnance, scale lane for persistent fire/smoke.
    pub(crate) blast_radius: i64,
    /// Resolved effect-verb role copied across the presentation boundary.
    pub(crate) effect_role: i64,
    /// Oracle `DAT_00492d80` flipbook frame lane copied across the boundary.
    pub(crate) effect_frame: i32,
}

/// Borrowed ordnance models in the shape needed by the visual pass.
pub(crate) struct OrdnanceVisualAssets<'a> {
    pub(crate) rocket_h: Option<&'a cg_asset::three_do::Model>,
    pub(crate) rocket_l: Option<&'a cg_asset::three_do::Model>,
    pub(crate) bullet: Option<&'a cg_asset::three_do::Model>,
    pub(crate) trail: Option<&'a cg_asset::three_do::Model>,
    pub(crate) flare: Option<&'a cg_asset::three_do::Model>,
    pub(crate) dirtboom: Option<&'a cg_asset::three_do::Model>,
    pub(crate) dust: Option<&'a cg_asset::three_do::Model>,
    pub(crate) flames: Option<&'a cg_asset::three_do::Model>,
    pub(crate) deb01: Option<&'a cg_asset::three_do::Model>,
    pub(crate) emb01: Option<&'a cg_asset::three_do::Model>,
    pub(crate) airboom: Option<&'a cg_asset::three_do::Model>,
    pub(crate) wetu: Option<&'a cg_asset::three_do::Model>,
    pub(crate) nuke2: Option<&'a cg_asset::three_do::Model>,
    pub(crate) sparks: Option<&'a cg_asset::three_do::Model>,
    pub(crate) smoke: Option<&'a cg_asset::three_do::Model>,
}

/// Draw live ordnance objects and their effect objects into an independent
/// scene render. This is the TADS/inset equivalent of the pilot-view ordnance
/// pass: oracle `scene_render_compositor` buckets and plots all visible object
/// table entries, so bullets, rocket bodies/trails, and impact flipbooks are
/// part of the target-camera feed rather than HUD-only overlays.
pub(crate) fn draw_ordnance_visual_objects(
    frame: &mut Frame,
    pcam: &cg_render::poly::PolyCamera,
    ordnance_cam: &cg_render::effects::OrdnanceProjection,
    objects: &[OrdnanceVisualObject],
    assets: &OrdnanceVisualAssets<'_>,
    colors: cg_render::effects::OrdnanceColors,
    ordnance_scale: i32,
    tracer_lod_scale: u64,
    tracer_view_plane_scale: i32,
    tracer_range_scale: crate::mission_objects::ObjectRangeScale,
    hidden_ordnance: Option<u32>,
) {
    // FLARE.3DO frame textures, faces 0..7 = LF00..LF07.
    let flare_frames: [Option<(&[u8], usize, usize)>; 8] = if let Some(flare) = assets.flare {
        let mut frames: [Option<(&[u8], usize, usize)>; 8] = [None; 8];
        for (slot, face) in frames.iter_mut().zip(flare.faces.iter()) {
            if let Some(pixels) = face.texture_pixels.as_ref() {
                if face.texture_width != 0 && face.texture_height != 0 {
                    *slot = Some((pixels.as_slice(), face.texture_width, face.texture_height));
                }
            }
        }
        frames
    } else {
        [None; 8]
    };
    let zero_regs = [0u8; 8];
    for object in objects {
        if hidden_ordnance == Some(object.object_index) {
            continue;
        }
        match object.behavior {
            cg_core::object::Behavior::Projectile
            | cg_core::object::Behavior::Hellfire
            | cg_core::object::Behavior::Stinger => {
                let feet = ordnance_cam
                    .project(object.x, object.y, object.z)
                    .map(|(_, _, camera_z)| camera_z / i64::from(cg_core::sim::PLAYER_OBJECT_SCALE))
                    .unwrap_or(i64::MAX);
                let model = if feet < 30 * ordnance_scale as i64 {
                    assets.rocket_h.or(assets.rocket_l)
                } else {
                    assets.rocket_l.or(assets.rocket_h)
                };
                if let Some(model) = model {
                    let inst = cg_render::poly::Instance {
                        model,
                        x: object.x,
                        y: object.y,
                        z: object.z,
                        yaw: object.yaw,
                    };
                    cg_render::poly::render_instance_pose(
                        frame,
                        &inst,
                        pcam,
                        cg_render::voxel_sin,
                        cg_render::voxel_cos,
                        &zero_regs,
                        object.pitch,
                        object.roll,
                    );
                }
                if let Some((screen_x, screen_y, camera_z)) =
                    ordnance_cam.project(object.x, object.y, object.z)
                {
                    cg_render::effects::draw_motor_flare_textured_scaled(
                        frame,
                        screen_x,
                        screen_y,
                        camera_z,
                        ordnance_cam.focal_x(),
                        ordnance_cam.depth_scale(),
                        &flare_frames,
                    );
                }
            }
            cg_core::object::Behavior::Bullet => {
                // TRACER.AI plot hierarchy byte-exactly: the visibility
                // depth is camera-forward depth plus BULL radius 0xaaaa8,
                // scaled by DAT_0042988a before comparison with 4/12. The
                // slots are 1PRT polygon bolt, NDOT cross, then FDOT pixel;
                // there is no feet-based or resolution-based threshold.
                let dx = cg_render::object_delta32(object.x - pcam.x);
                let dz = cg_render::object_delta32(object.z - pcam.z);
                let dy = cg_render::object_delta32(object.y - pcam.y) as i32;
                let Some(visibility) = visibility_plot_slot_scaled(
                    dx,
                    dz,
                    dy,
                    pcam.yaw,
                    cg_render::effects::TRACER_VISIBILITY_RADIUS as i64,
                    [
                        Some(cg_render::effects::TRACER_MODEL_CUTOFF as i32),
                        Some(cg_render::effects::TRACER_DOT_CUTOFF as i32),
                    ],
                    tracer_lod_scale,
                    tracer_view_plane_scale,
                    tracer_range_scale,
                ) else {
                    continue;
                };
                let lod = match visibility.slot {
                    0 => cg_render::effects::TracerLod::Model,
                    1 => cg_render::effects::TracerLod::NearDot,
                    _ => cg_render::effects::TracerLod::FarDot,
                };
                if lod == cg_render::effects::TracerLod::Model {
                    if let Some(model) = assets.bullet {
                        let inst = cg_render::poly::Instance {
                            model,
                            x: object.x,
                            y: object.y,
                            z: object.z,
                            yaw: object.yaw,
                        };
                        cg_render::poly::render_instance_pose(
                            frame,
                            &inst,
                            pcam,
                            cg_render::voxel_sin,
                            cg_render::voxel_cos,
                            &zero_regs,
                            object.pitch,
                            object.roll,
                        );
                    }
                } else if let Some((screen_x, screen_y, camera_z)) =
                    ordnance_cam.project(object.x, object.y, object.z)
                {
                    cg_render::effects::draw_tracer_dot_oracle(
                        frame,
                        screen_x,
                        screen_y,
                        lod,
                        colors.tracer,
                        Some(ordnance_cam.depth_key(camera_z)),
                    );
                }
            }
            cg_core::object::Behavior::Debris => {
                // CHUNK.AI is the non-camera-facing 1PR2 polygon plot. The
                // constructor's frame bit selects between the two authored
                // fragment models; bits above it carry the randomized visual
                // scale lane packed by cg-core.
                let model = if object.damage & 1 == 0 {
                    assets.deb01.or(assets.emb01)
                } else {
                    assets.emb01.or(assets.deb01)
                };
                if let Some(model) = model {
                    let scale = (object.damage >> 1).max(0);
                    let scale = if scale == 0 { 87_381 } else { scale };
                    let inst = cg_render::poly::Instance {
                        model,
                        x: object.x,
                        y: object.y,
                        z: object.z,
                        yaw: object.yaw,
                    };
                    cg_render::poly::render_instance_attitude_fogged_scaled(
                        frame,
                        &inst,
                        pcam,
                        cg_render::voxel_sin,
                        cg_render::voxel_cos,
                        &zero_regs,
                        &[cg_render::poly::AttitudeEntry {
                            pitch: object.pitch,
                            roll: object.roll,
                            yaw: object.yaw,
                        }],
                        None,
                        scale,
                    );
                }
            }
            cg_core::object::Behavior::Effect => {
                // Type-0xd FIRE and the type-4 smoke emitter children use
                // custom tick vectors rather than the ordinary BOOM countdown.
                // Their scale lane is oracle object state in blast_radius and
                // their frame lane is DAT_00492d80 (`effect_frame`). The
                // oracle spin lane is residue for these constructors, so it
                // is neither the role nor the animation frame.
                if object.effect_role == cg_core::sim::EFFECT_ROLE_FIRE {
                    if let Some(model) = assets.flames {
                        cg_render::effects::draw_flipbook_effect_scaled(
                            frame,
                            ordnance_cam,
                            model,
                            object.x,
                            object.y,
                            object.z,
                            i64::from(object.effect_frame),
                            object.blast_radius,
                        );
                    }
                    continue;
                }
                if object.effect_role == cg_core::sim::EFFECT_ROLE_SMOKE_EMITTER {
                    continue;
                }
                if object.effect_role == cg_core::sim::EFFECT_ROLE_SMOKE_CHILD {
                    if let Some(model) = assets.smoke {
                        cg_render::effects::draw_flipbook_effect_scaled(
                            frame,
                            ordnance_cam,
                            model,
                            object.x,
                            object.y,
                            object.z,
                            i64::from(object.effect_frame),
                            object.blast_radius,
                        );
                    }
                    continue;
                }
                let Some(kind) = cg_core::weapons::EffectKind::from_object_flags(object.flags)
                else {
                    continue;
                };
                let frame_index = kind.frame_at(object.age);
                match kind {
                    cg_core::weapons::EffectKind::SmokeTrail => {
                        if let Some(model) = assets.trail {
                            cg_render::effects::draw_glue_trail(
                                frame,
                                ordnance_cam,
                                model,
                                object.x,
                                object.y,
                                object.z,
                                object.vx,
                                object.vy,
                                object.vz,
                                frame_index,
                            );
                        }
                    }
                    cg_core::weapons::EffectKind::Smoke => {
                        if let Some(model) = assets.smoke {
                            cg_render::effects::draw_flipbook_effect(
                                frame,
                                ordnance_cam,
                                model,
                                object.x,
                                object.y,
                                object.z,
                                frame_index,
                            );
                        }
                    }
                    cg_core::weapons::EffectKind::DirtBoom
                    | cg_core::weapons::EffectKind::DustBoom
                    | cg_core::weapons::EffectKind::AirBoom
                    | cg_core::weapons::EffectKind::WetBoom
                    | cg_core::weapons::EffectKind::NukeBoom
                    | cg_core::weapons::EffectKind::DirtHit => {
                        let model = match kind {
                            cg_core::weapons::EffectKind::DirtBoom => assets.dirtboom,
                            cg_core::weapons::EffectKind::DustBoom => {
                                assets.dust.or(assets.dirtboom)
                            }
                            cg_core::weapons::EffectKind::AirBoom => assets.airboom,
                            cg_core::weapons::EffectKind::WetBoom => assets.wetu,
                            cg_core::weapons::EffectKind::NukeBoom => assets.nuke2,
                            cg_core::weapons::EffectKind::DirtHit => assets.sparks,
                            _ => None,
                        };
                        if let Some(model) = model {
                            cg_render::effects::draw_flipbook_effect(
                                frame,
                                ordnance_cam,
                                model,
                                object.x,
                                object.y,
                                object.z,
                                frame_index,
                            );
                        }
                    }
                }
            }
            _ => continue,
        }
    }
}
