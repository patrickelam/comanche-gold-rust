use crate::cli_config::{
    cli_collisions_off, cli_flight_model, cli_show_fps, configured_cockpit_style,
    effective_seat_lateral, CockpitStyle,
};
use crate::cockpit_light::CockpitPanel;
use crate::input::FlightInputIntegrator;
use crate::mission_audio::MissionAudio;
use crate::mission_end::MissionEndFlow;
use crate::mission_objects::PlayerModel;
use crate::mission_objects::{ObjectRenderBinding, ObjectRenderPart};
use crate::mission_session::MissionSession;
use crate::mission_visuals::{OrdnanceAssets, RenderTiming};
use crate::{
    audio, camera, cockpit_light, config_store, hud, input, mfd, music_audio,
};
use cg_asset::AssetSource;
use cg_core::FlightTuning;

// The deterministic mission-construction half lives in `cg-mission-build`,
// the host-neutral crate shared with `cg-server`. Everything below that name
// is re-exported so existing `crate::mission_setup::…` paths keep working.
pub(crate) use cg_mission_build::{
    type_collision_profile, type_model_vertical_extent, MissionStartSlots,
};
use cg_render::{
    cloud_plane_altitude, Camera, CloudLayer, Frame, RenderParams, SkyGradient, Terrain, POS_FRAC,
};
use cg_render::{
    load_atmosphere, palette_remap_table, remap_pixels,
};

/// Interactive mission session: sim-driven player helicopter, rendered from its
/// position. Keyboard input passes through the oracle-style held-time
/// integrator before conversion to semantic axes.
///
/// World-unit conversions: sim and renderer share the oracle's single
/// object-position unit system - 2^19 units per terrain cell horizontally,
/// positions passed verbatim with no bridging conversion
/// (position-units-spec). The raycaster's ×8 fixed point is internal to
/// the voxel marcher.
/// World units per elevation byte are mission-dependent and byte-verified
/// (flight spec §7): the oracle's terrain loader expands each byte as
/// `H << S` where S is the mission header's terrain scale bits; readers
/// divide by 8, so the step is `1 << (S - 3)` object units. Scale-20
/// missions use 0x20000 object units per elevation byte.
pub(crate) fn elev_scale(scale_bits: i32) -> i64 {
    cg_mission_build::elev_scale(scale_bits)
}

/// Load and parse the mission file from the asset stack, if present.
pub(crate) fn load_mission(
    assets: &mut dyn AssetSource,
    stem: &str,
) -> Option<cg_mission::Mission> {
    cg_mission_build::load_mission(assets, stem)
}

pub(crate) fn load_inf(
    assets: &mut dyn AssetSource,
    stem: &str,
) -> Option<cg_mission::InfResources> {
    let inf_bytes = assets.extract(&format!("{stem}.INF")).ok()??;
    Some(cg_mission::parse_inf(&cg_mission::decode_oracle_text_bytes(
        &inf_bytes,
    )))
}

/// Load the preflight data path for one mission token. `.ORD` and `.JIM`
/// are optional presentation resources in the host data layer; the mission
/// header is required because it supplies the default stores, EFAMS flag,
/// and training-mission initialization gate.
pub(crate) fn load_preflight(
    assets: &mut dyn AssetSource,
    stem: &str,
) -> Option<cg_mission::PreflightMission> {
    let mission = load_mission(assets, stem)?;
    let ord_record = assets
        .extract(&format!("{stem}.ORD"))
        .ok()
        .flatten()
        .and_then(|ord_bytes| cg_mission::parse_ord_bytes(&ord_bytes).ok());
    let jim_record = assets
        .extract(&format!("{stem}.JIM"))
        .ok()
        .flatten()
        .and_then(|jim_bytes| cg_mission::parse_jim(&jim_bytes).ok());
    Some(cg_mission::PreflightMission::new(
        &mission.header,
        ord_record,
        jim_record,
    ))
}

/// Load one oracle normal-art/zone-mask cockpit pair, scale both channels at
/// the session resolution, and pack the linear compositor token stream.
pub(crate) fn load_cockpit_pair_named(
    assets: &mut dyn AssetSource,
    palette: &[[u8; 3]; 256],
    blend_table: &[u8],
    adaptation: (u8, u8, [u8; 3]),
    normal_name: &str,
    zone_name: &str,
    width: usize,
    height: usize,
    forward: bool,
) -> Option<CockpitPanel> {
    let normal_bytes = assets.extract(normal_name).ok()??;
    let image = cg_asset::lzp1::decode(&normal_bytes).ok()?;
    // Oracle loader order: the image decoder copies the artwork-local palette
    // to the global working palette, palette adaptation mutates that working
    // copy in place, and only then are the adapted local RGBs nearest-matched
    // into the unadapted mission/master palette.
    let adapted_palette =
        cockpit_light::adapt_palette(&image.palette, adaptation.0, adaptation.1, adaptation.2);
    let remap = palette_remap_table(&adapted_palette, palette);
    // Index zero is the transparency key and must survive master-palette
    // remapping. Viewport marker bytes 0xff/0xfe are control bytes in the
    // source image, not visible cockpit paint; clear them before the filtered
    // scaler can blend them into neighboring panel colors.
    let remapped: Vec<u8> = image
        .pixels
        .iter()
        .map(|&pixel| {
            if pixel == 0 || pixel == u8::MAX || pixel == u8::MAX - 1 {
                0
            } else {
                remap[pixel as usize]
            }
        })
        .collect();
    // The oracle scanner uses marker bytes only to derive viewport rectangles;
    // it then zeroes bytes 0xfe/0xff themselves. It does not flood or clear the
    // measured rectangles: cockpit frame pixels inside a marker bounding box
    // remain visible, while aperture interiors are already transparent zero in
    // the authored artwork.

    let forward_extra_rows = if forward { (height + 16) >> 5 } else { 0 };
    let packed_height = height + forward_extra_rows;
    let scaled_normal = cockpit_light::scale_normal_filtered(
        &remapped,
        image.width,
        image.height,
        width,
        packed_height,
        blend_table,
    );
    let zone_pixels = assets
        .extract(zone_name)
        .ok()
        .flatten()
        .and_then(|zone_bytes| cg_asset::lzp1::decode(&zone_bytes).ok())
        .map(|zone_image| {
            if zone_image.width == image.width && zone_image.height == image.height {
                cockpit_light::scale_zone_nearest(
                    &zone_image.pixels,
                    zone_image.width,
                    zone_image.height,
                    width,
                    packed_height,
                )
            } else {
                vec![0u8; width * packed_height]
            }
        })
        .unwrap_or_else(|| vec![0u8; width * packed_height]);
    Some(cockpit_light::build_panel(
        width,
        packed_height,
        forward_extra_rows * width,
        &scaled_normal,
        &zone_pixels,
    ))
}

/// Load or generate the forward cockpit selected for this host. Non-stock
/// panels are original procedural presentation assets; side/closeup panels
/// continue to use their retail art until those airframe layouts exist.
pub(crate) fn load_forward_cockpit_panel(
    assets: &mut dyn AssetSource,
    palette: &[[u8; 3]; 256],
    blend_table: &[u8],
    adaptation: (u8, u8, [u8; 3]),
    width: usize,
    height: usize,
    style: CockpitStyle,
    fonts: &hud::HudFonts,
    seat_lateral: i32,
) -> Option<CockpitPanel> {
    match style {
        CockpitStyle::Comanche => load_cockpit_pair_named(
            assets,
            palette,
            blend_table,
            adaptation,
            "CC_PIT.PCX",
            "CC_Z.PCX",
            width,
            height,
            true,
        ),
        _ => crate::cockpit_custom::build_panel_for_style(
            style, width, height, palette, fonts, adaptation, seat_lateral,
        ),
    }
}

pub(crate) fn composite_cockpit(
    frame: &mut Frame,
    cockpit: &CockpitPanel,
    lighting_rows: &[u8; 10],
    slide: i32,
    coverage: Option<&mut [u8]>,
) {
    let Some(shade_table) = frame.shade_table.clone() else {
        return;
    };
    cockpit_light::composite_panel_with_coverage(
        &mut frame.pixels,
        frame.width,
        frame.height,
        cockpit,
        &shade_table,
        lighting_rows,
        slide,
        coverage,
    );
}

/// Load the mission first, then use its header to load the exact terrain
/// trio at construction-time scale. The stem path is only a no-mission
/// fallback for renderer experiments.
pub(crate) fn load_mission_and_terrain(
    assets: &mut dyn AssetSource,
    stem: &str,
) -> Option<(Terrain, Box<[[u8; 3]; 256]>, Option<cg_mission::Mission>)> {
    cg_mission_build::load_mission_and_terrain(assets, stem)
}

/// Atmosphere asset names, mission-driven with fallback defaults. The
/// mission header names its sky/cloud files per mission-format.md.
pub(crate) fn atmosphere_names(mission: Option<&cg_mission::Mission>) -> (String, String) {
    let default = ("CLOUDS01.PCX".to_string(), "SKYGRAD1.PCX".to_string());
    match mission {
        Some(mission) => {
            let cloud = mission.header.cloud_layer.trim();
            let sky = mission.header.sky_gradient.trim();
            let cloud_name = if cloud.is_empty() {
                default.0
            } else {
                cloud.to_uppercase()
            };
            let sky_name = if sky.is_empty() {
                default.1
            } else {
                sky.to_uppercase()
            };
            (cloud_name, sky_name)
        }
        None => default,
    }
}

/// Mission header palette adaptation `(gamma/brightness, saturation, RGB
/// gains)`, defaulting to the oracle neutral byte triple outside mission load.
pub(crate) fn mission_palette_adaptation(
    mission: Option<&cg_mission::Mission>,
) -> (u8, u8, [u8; 3]) {
    mission
        .map(|mission| {
            (
                mission.header.gamma as u8,
                mission.header.saturation as u8,
                [
                    mission.header.rgb[0] as u8,
                    mission.header.rgb[1] as u8,
                    mission.header.rgb[2] as u8,
                ],
            )
        })
        .unwrap_or((128, 128, [128; 3]))
}

/// Spawn the single-player placement segment from a mission `.POS` stream.
/// Returns render-model bindings plus the first STARTPOS placement in world
/// units. Type indices are resolved through the mission's ordered `.AI` list.
pub(crate) fn nearest_palette_index(rgb: [u8; 3], palette: &[[u8; 3]; 256]) -> u8 {
    // Oracle solid-color and image registration both resolve through the
    // weighted halved-channel matcher (green dominance, nonzero entries only),
    // not Euclidean RGB distance.
    cg_render::PaletteMatcher::new(palette).nearest(rgb)
}

/// Load one 3DO part into the shared cache, resolving flat colours and
/// external PCX/LZP1 textures into the mission master palette.
pub(crate) fn load_object_model(
    assets: &mut dyn AssetSource,
    model_cache: &mut std::collections::HashMap<String, std::rc::Rc<cg_asset::three_do::Model>>,
    part_name: &str,
    palette: &[[u8; 3]; 256],
    palette_adaptation: (u8, u8, [u8; 3]),
    textured_faces: &mut usize,
    textures_loaded: &mut usize,
    texture_failures: &mut Vec<String>,
) -> Option<std::rc::Rc<cg_asset::three_do::Model>> {
    if let Some(model) = model_cache.get(part_name) {
        return Some(model.clone());
    }
    let Ok(Some(part_bytes)) = assets.extract(part_name) else {
        return None;
    };
    let Ok(mut parsed) = cg_asset::three_do::parse(&part_bytes) else {
        return None;
    };
    for face in &mut parsed.faces {
        if face.texture.is_empty() {
            // Oracle texture-cache registration sends flat-face RGB through
            // the same mission adaptation filter as indexed-image palettes
            // before resolving it into the master palette. Without this the
            // neutral grays used by weapon pylons/stores stay gray in night
            // missions instead of acquiring the mission's green color cast.
            let (brightness, saturation, rgb) = palette_adaptation;
            let adapted = cg_render::adapt_color(face.rgb, brightness, saturation, rgb);
            face.flat_color = nearest_palette_index(adapted, palette);
        } else if face.texture_pixels.is_none() {
            *textured_faces += 1;
            let resolved = (|| {
                let texture_bytes = assets.extract(&face.texture).ok()??;
                let (pixels, width, height, local_palette) = if texture_bytes.starts_with(b"LZP1") {
                    let image = cg_asset::lzp1::decode(&texture_bytes).ok()?;
                    (image.pixels, image.width, image.height, Some(image.palette))
                } else {
                    let image = cg_asset::pcx::decode(&texture_bytes).ok()?;
                    (image.pixels, image.width, image.height, image.palette)
                };
                let pixels = if face.flags & (1 << 7) != 0 {
                    // Hi-color/filter textures bypass the palette remap in the
                    // oracle texture cache. Every byte is transformed as
                    // `(byte >> 2) & 0x3f` and then used as a primary-shade-table
                    // row against the existing framebuffer pixel. This is the
                    // rotor-blur mask semantics; these bytes are not colors.
                    pixels.iter().map(|&byte| (byte >> 2) & 63).collect()
                } else if let Some(local_palette) = local_palette.as_ref() {
                    let (brightness, saturation, rgb) = palette_adaptation;
                    let adapted_palette =
                        cg_render::adapt_palette(local_palette, brightness, saturation, rgb);
                    let mut table = palette_remap_table(&adapted_palette, palette);
                    // Palette index zero is the polygon color key. Keep it
                    // transparent instead of nearest-color remapping the
                    // transparent source texels into a visible master color.
                    table[0] = 0;
                    remap_pixels(&pixels, &table)
                } else {
                    pixels
                };
                Some((pixels, width, height))
            })();
            if let Some((pixels, width, height)) = resolved {
                face.texture_pixels = Some(pixels);
                face.texture_width = width;
                face.texture_height = height;
                *textures_loaded += 1;
            } else if texture_failures.len() < 12 {
                texture_failures.push(format!("{part_name}:{}", face.texture));
            }
        }
    }
    let model = std::rc::Rc::new(parsed);
    model_cache.insert(part_name.to_string(), model.clone());
    Some(model)
}

/// Load the mission header's `Moon-Sun Object` 3DO through the same texture
/// and flat-color palette registration path as other polygon models. A leading
/// `-` or an empty field is the oracle's no-celestial binding.
pub(crate) fn load_celestial_model(
    assets: &mut dyn AssetSource,
    mission: Option<&cg_mission::Mission>,
    palette: &[[u8; 3]; 256],
) -> Option<std::rc::Rc<cg_asset::three_do::Model>> {
    let mission = mission?;
    let object_name = mission.header.sun_object.trim();
    if object_name.is_empty() || object_name.starts_with('-') {
        return None;
    }
    let mut cache = std::collections::HashMap::new();
    let mut textured_faces = 0usize;
    let mut textures_loaded = 0usize;
    let mut texture_failures = Vec::new();
    let model = load_object_model(
        assets,
        &mut cache,
        object_name,
        palette,
        mission_palette_adaptation(Some(mission)),
        &mut textured_faces,
        &mut textures_loaded,
        &mut texture_failures,
    )?;
    if !texture_failures.is_empty() {
        println!(
            "celestial texture failures: {}",
            texture_failures.join(", ")
        );
    }
    Some(model)
}

/// Load the player ownship visual model for the selected aircraft. The
/// oracle airframe (`PLAYER.AI`) keeps the complete theater-selected
/// 24-part table external views drive through the articulated COMA plot -
/// part 23 remains available as the low-detail substitution but is not used
/// at chase range. Any other `.AI` loads through the generic plot-slot-0
/// assembly expansion, the same path mission-object helicopters use.
pub(crate) fn load_player_model(
    assets: &mut dyn AssetSource,
    mission: Option<&cg_mission::Mission>,
    palette: &[[u8; 3]; 256],
    model_asset: &str,
) -> Option<PlayerModel> {
    let theater = mission
        .and_then(|mission| cg_mission::Theater::from_camo(&mission.header.terrain_camo))
        .unwrap_or(cg_mission::Theater::Green);
    let ai_bytes = assets.extract(model_asset).ok()??;
    let objtype = cg_mission::parse_ai(&String::from_utf8_lossy(&ai_bytes), theater).ok()?;
    let mut cache = std::collections::HashMap::new();
    let mut textured_faces = 0usize;
    let mut textures_loaded = 0usize;
    let mut texture_failures = Vec::new();
    let palette_adaptation = mission_palette_adaptation(mission);
    let object_flags = 1 | cg_mission::object_type_flags(&objtype);

    // The COMA plot verb marks the oracle's own 24-part layout; anything
    // else - even a hypothetical custom PLAYER.AI - takes the generic
    // assembly path rather than risking a misindexed dense table.
    let is_coma_layout = objtype
        .plot
        .first()
        .map(|plot| plot.verb.eq_ignore_ascii_case("COMA"))
        .unwrap_or(false)
        && objtype.parts.len() >= 24;

    if is_coma_layout {
        let mut parts = Vec::new();
        for part_name in &objtype.parts {
            parts.push(load_object_model(
                assets,
                &mut cache,
                part_name,
                palette,
                palette_adaptation,
                &mut textured_faces,
                &mut textures_loaded,
                &mut texture_failures,
            )?);
        }
        println!(
            "player model: {model_asset} {theater:?} COMA parts={} textures={textures_loaded}/{textured_faces}",
            parts.len()
        );
        if !texture_failures.is_empty() {
            println!("player texture failures: {}", texture_failures.join(", "));
        }
        return Some(PlayerModel {
            kind: crate::mission_objects::PlayerModelKind::Coma(parts),
            object_flags,
        });
    }

    let mut fallback_plot_warnings = std::collections::HashSet::new();
    let (parts, _) = load_plot_slot(
        assets,
        &mut cache,
        &objtype,
        model_asset,
        palette,
        palette_adaptation,
        &mut textured_faces,
        &mut textures_loaded,
        &mut texture_failures,
        &mut fallback_plot_warnings,
        0,
    );
    if parts.is_empty() {
        return None;
    }
    let plot_verb = objtype
        .plot
        .first()
        .map(|plot| plot.verb.clone())
        .unwrap_or_default();
    println!(
        "player model: {model_asset} {theater:?} assembly verb={plot_verb} parts={} textures={textures_loaded}/{textured_faces}",
        parts.len()
    );
    if !texture_failures.is_empty() {
        println!("player texture failures: {}", texture_failures.join(", "));
    }
    Some(PlayerModel {
        kind: crate::mission_objects::PlayerModelKind::Assembly { parts, plot_verb },
        object_flags,
    })
}

/// Load the high-detail plot assembly for one object type. Used for both
/// live templates and their adjacent dead/wreck replacements; the sim marks
/// the transition and `render_object_binding` selects between the two.
pub(crate) fn load_plot_assembly(
    assets: &mut dyn AssetSource,
    model_cache: &mut std::collections::HashMap<String, std::rc::Rc<cg_asset::three_do::Model>>,
    objtype: &cg_mission::ObjectType,
    type_name: &str,
    palette: &[[u8; 3]; 256],
    palette_adaptation: (u8, u8, [u8; 3]),
    textured_faces: &mut usize,
    textures_loaded: &mut usize,
    texture_failures: &mut Vec<String>,
    fallback_plot_warnings: &mut std::collections::HashSet<(String, String)>,
) -> (Vec<ObjectRenderPart>, i32) {
    load_plot_slot(
        assets,
        model_cache,
        objtype,
        type_name,
        palette,
        palette_adaptation,
        textured_faces,
        textures_loaded,
        texture_failures,
        fallback_plot_warnings,
        0,
    )
}

/// Load the plot assembly for one LOD slot. Slots 1/2 carry the oracle's
/// medium/far simplifications (e.g. tree trunk+clumps collapse into the
/// single `_l` low-detail card model); the slot verbs repeat or degrade
/// per the .AI chain.
#[allow(clippy::too_many_arguments)]
pub(crate) fn load_plot_slot(
    assets: &mut dyn AssetSource,
    model_cache: &mut std::collections::HashMap<String, std::rc::Rc<cg_asset::three_do::Model>>,
    objtype: &cg_mission::ObjectType,
    type_name: &str,
    palette: &[[u8; 3]; 256],
    palette_adaptation: (u8, u8, [u8; 3]),
    textured_faces: &mut usize,
    textures_loaded: &mut usize,
    texture_failures: &mut Vec<String>,
    fallback_plot_warnings: &mut std::collections::HashSet<(String, String)>,
    slot: usize,
) -> (Vec<ObjectRenderPart>, i32) {
    let Some(plot) = objtype.plot.get(slot) else {
        return (Vec::new(), 0);
    };
    let expansion = cg_mission::plot_assembly(plot, objtype.parts.len());
    if expansion.is_empty() {
        return (Vec::new(), 0);
    }
    let plot_verb = plot.verb.to_ascii_uppercase();
    if !cg_mission::plot_verb_has_assembly(&plot_verb)
        && fallback_plot_warnings.insert((type_name.to_ascii_uppercase(), plot_verb.clone()))
    {
        println!("spawn: plot verb {plot_verb} in {type_name} uses base-part fallback");
    }

    let mut loaded = Vec::new();
    let mut base_model = None;
    let mut vertical_extent = 0i32;
    for part in expansion {
        let Some(part_name) = objtype.parts.get(part.part_index) else {
            continue;
        };
        let Some(model) = load_object_model(
            assets,
            model_cache,
            part_name,
            palette,
            palette_adaptation,
            textured_faces,
            textures_loaded,
            texture_failures,
        ) else {
            continue;
        };
        // The type-record binder converts the first listed part's header
        // dword +0x14 from model units into object-position units and stores
        // it at type+0x98. The plot walk still observes that value when the
        // first part participates in expansion, but spawn placement derives
        // it independently below so detail-plot ordering cannot change the
        // type extent.
        if part.part_index == 0 {
            vertical_extent = type_model_vertical_extent(&model);
        }
        if !matches!(part.role, cg_mission::AssemblyRole::TreeClump(_)) && base_model.is_none() {
            base_model = Some(model.clone());
        }
        loaded.push((part, model));
    }
    let parts = loaded
        .into_iter()
        .map(|(part, model)| {
            let model_offset = match part.role {
                cg_mission::AssemblyRole::TreeClump(_) => base_model
                    .as_ref()
                    .and_then(|base| base.attachments.get(part.attachment).copied())
                    .unwrap_or([0; 3]),
                _ => [0; 3],
            };
            ObjectRenderPart {
                model,
                model_offset,
                camera_facing: matches!(part.role, cg_mission::AssemblyRole::TreeClump(_)),
                assembly: part,
            }
        })
        .collect();
    (parts, vertical_extent)
}

/// Spawn the mission `.POS` object set through the shared
/// `cg-mission-build` implementation, then assemble the presentation
/// render bindings for the spawned objects. Returns `(models,
/// dead_templates, startpos)` in the same shape the pre-split function did.
pub(crate) fn spawn_mission_objects(
    assets: &mut dyn AssetSource,
    stem: &str,
    mission: Option<&cg_mission::Mission>,
    sim: &mut cg_core::Sim,
    terrain: &Terrain,
    palette: &[[u8; 3]; 256],
) -> (
    Vec<ObjectRenderBinding>,
    std::collections::HashMap<u32, ObjectRenderBinding>,
    MissionStartSlots,
) {
    let spawns = cg_mission_build::spawn_mission_objects(assets, stem, mission, sim, terrain);
    let (models, dead_templates) =
        mission_object_render_bindings(assets, mission, palette, &spawns);
    (models, dead_templates, spawns.startpos)
}

/// Presentation half of mission-object spawn: resolve plot assemblies,
/// dead-type visual templates, and per-object render metrics for every
/// record [`cg_mission_build::spawn_mission_objects`] produced. All sim
/// inputs (collision profiles, dead-type resolution, type facts) come from
/// the spawn records — nothing here feeds back into the simulation.
fn mission_object_render_bindings(
    assets: &mut dyn AssetSource,
    mission: Option<&cg_mission::Mission>,
    palette: &[[u8; 3]; 256],
    spawns: &cg_mission_build::SpawnedMissionObjects,
) -> (
    Vec<ObjectRenderBinding>,
    std::collections::HashMap<u32, ObjectRenderBinding>,
) {
    let mut models = Vec::new();
    let mut dead_templates: std::collections::HashMap<u32, ObjectRenderBinding> =
        std::collections::HashMap::new();
    let Some(mission) = mission else {
        return (models, dead_templates);
    };
    let palette_adaptation = mission_palette_adaptation(Some(mission));
    let mut model_cache: std::collections::HashMap<String, std::rc::Rc<cg_asset::three_do::Model>> =
        std::collections::HashMap::new();
    let mut textured_faces = 0usize;
    let mut textures_loaded = 0usize;
    let mut texture_failures: Vec<String> = Vec::new();
    let mut fallback_plot_warnings: std::collections::HashSet<(String, String)> =
        std::collections::HashSet::new();
    let types = &spawns.types;
    for record in &spawns.objects {
        let objtype = &record.objtype;
        let type_name = mission
            .ai_files
            .get(record.type_index as usize)
            .map(String::as_str)
            .unwrap_or("<unknown>");
        let upper_move = objtype.move_verb.to_uppercase();
        let edit_spawn = upper_move == "EDIT";
        let (mut parts, _) = load_plot_assembly(
            assets,
            &mut model_cache,
            objtype,
            type_name,
            palette,
            palette_adaptation,
            &mut textured_faces,
            &mut textures_loaded,
            &mut texture_failures,
            &mut fallback_plot_warnings,
        );
        if edit_spawn {
            // Plot EDIT (004376bc) is an editor-only placeholder display.
            // The runtime object still occupies its dynamic slot and start
            // table entry, but normal mission rendering must not emit the
            // borrowed cmah_bod placeholder model.
            parts.clear();
        }
        if parts.is_empty() {
            continue;
        }
        let family = cg_mission::move_family(&upper_move);
        let id = record.id;
        let dead_type_index = record.dead_type_index;
        let dead_collision = record.dead_collision;
        let dead_plot_verb = dead_type_index
            .and_then(|index| types.get(index).and_then(|dead| dead.as_ref()))
            .and_then(|dead| dead.plot.first())
            .map(|plot| plot.verb.clone())
            .unwrap_or_default();
        let dead_parts = dead_type_index
            .and_then(|index| {
                types
                    .get(index)
                    .and_then(|dead| dead.as_ref())
                    .map(|dead| (index, dead))
            })
            .map(|(index, dead)| {
                let dead_name = mission
                    .ai_files
                    .get(index)
                    .map(String::as_str)
                    .unwrap_or("<dead>");
                load_plot_assembly(
                    assets,
                    &mut model_cache,
                    dead,
                    dead_name,
                    palette,
                    palette_adaptation,
                    &mut textured_faces,
                    &mut textures_loaded,
                    &mut texture_failures,
                    &mut fallback_plot_warnings,
                )
                .0
            })
            .unwrap_or_default();

        // COLL/TIPS construct their adjacent dead type as a separate dynamic
        // object rather than retemplating the source slot. Keep a type-level
        // visual template for that object even though it has no POS binding of
        // its own; the runtime clones it onto the dynamic object id when the
        // replacement constructor appears in the object table.
        // Aircraft additionally expose every fixed Fall slot (0xe DEADCOPT,
        // then 0x10 DEADEFAM/DEADCOMA) present in the mission type list: the
        // oracle death morph hardcodes the airborne/grounded fixed records
        // rather than the spawn-time adjacent/fallback resolution, so the
        // runtime rebinding needs both templates regardless of which one the
        // resolver happened to pick for this object.
        let mut template_dead_indices: Vec<usize> = Vec::new();
        if let Some(dead_index) = dead_type_index {
            template_dead_indices.push(dead_index);
        }
        if family == cg_mission::MoveFamily::Aircraft {
            for fixed in [14usize, 16usize] {
                let is_fall_slot = types
                    .get(fixed)
                    .and_then(|entry| entry.as_ref())
                    .is_some_and(|dead| {
                        cg_mission::move_family(&dead.move_verb) == cg_mission::MoveFamily::Fall
                    });
                if is_fall_slot && !template_dead_indices.contains(&fixed) {
                    template_dead_indices.push(fixed);
                }
            }
        }
        for dead_index in template_dead_indices {
            let Some(dead) = types.get(dead_index).and_then(|entry| entry.as_ref()) else {
                continue;
            };
            if dead_templates.contains_key(&(dead_index as u32)) {
                continue;
            }
            let template_parts = if Some(dead_index) == dead_type_index {
                dead_parts.clone()
            } else {
                let template_name = mission
                    .ai_files
                    .get(dead_index)
                    .map(String::as_str)
                    .unwrap_or("<dead>");
                load_plot_assembly(
                    assets,
                    &mut model_cache,
                    dead,
                    template_name,
                    palette,
                    palette_adaptation,
                    &mut textured_faces,
                    &mut textures_loaded,
                    &mut texture_failures,
                    &mut fallback_plot_warnings,
                )
                .0
            };
            if template_parts.is_empty() {
                continue;
            }
            let dead_name = mission
                .ai_files
                .get(dead_index)
                .map(String::as_str)
                .unwrap_or("<dead>");
            let dead_lod_extra = [1usize, 2]
                .into_iter()
                .map(|slot| {
                    let (slot_parts, _) = load_plot_slot(
                        assets,
                        &mut model_cache,
                        dead,
                        dead_name,
                        palette,
                        palette_adaptation,
                        &mut textured_faces,
                        &mut textures_loaded,
                        &mut texture_failures,
                        &mut fallback_plot_warnings,
                        slot,
                    );
                    let verb = dead
                        .plot
                        .get(slot)
                        .map(|plot| plot.verb.clone())
                        .unwrap_or_default();
                    (verb, slot_parts)
                })
                .collect();
            let profile = if Some(dead_index) == dead_type_index {
                dead_collision.unwrap_or_else(|| {
                    cg_core::sim::CollisionProfile::fallback(cg_core::object::Behavior::Structure)
                })
            } else {
                dead.parts
                    .first()
                    .and_then(|part_name| {
                        load_object_model(
                            assets,
                            &mut model_cache,
                            part_name,
                            palette,
                            palette_adaptation,
                            &mut textured_faces,
                            &mut textures_loaded,
                            &mut texture_failures,
                        )
                    })
                    .map(|model| type_collision_profile(&model))
                    .unwrap_or_else(|| {
                        cg_core::sim::CollisionProfile::fallback(
                            cg_core::object::Behavior::Structure,
                        )
                    })
            };
            dead_templates.insert(
                dead_index as u32,
                ObjectRenderBinding {
                    id,
                    type_index: dead_index as u32,
                    dead_type_index: None,
                    display_name: dead.display_name.clone(),
                    object_class: dead.object_class,
                    plot_verb: dead
                        .plot
                        .first()
                        .map(|plot| plot.verb.clone())
                        .unwrap_or_default(),
                    dead_plot_verb: String::new(),
                    move_verb: dead.move_verb.clone(),
                    move_rate: dead.move_rate,
                    move_control: dead.move_control,
                    parts: template_parts,
                    dead_parts: Vec::new(),
                    cull_radius: profile.coarse_radius,
                    vertical_center: (profile.upper_extent + profile.lower_extent) >> 1,
                    upper_extent: profile.upper_extent,
                    lod_cutoffs: [
                        dead.plot.first().and_then(|plot| plot.cutoff),
                        dead.plot.get(1).and_then(|plot| plot.cutoff),
                    ],
                    lod_extra: dead_lod_extra,
                    live_template: None,
                },
            );
        }

        // Type-record +0xa8 coarse radius: average of scaled header +0x10
        // and the horizontal radius derived from header +0x1c/+0x20/+0x24/+0x28
        // of the first .AI part slot, exactly as the oracle binder computes it
        // (collision spec §6). The spawn record carries the identical
        // un-fallbacked profile computed during construction.
        let collision = record.first_part_profile;
        let cull_radius = collision.map(|profile| profile.coarse_radius).unwrap_or(0);
        let vertical_center = collision
            .map(|profile| (profile.upper_extent + profile.lower_extent) >> 1)
            .unwrap_or(0);
        let upper_extent = collision.map(|profile| profile.upper_extent).unwrap_or(0);
        let lod_cutoffs = [
            objtype.plot.first().and_then(|plot| plot.cutoff),
            objtype.plot.get(1).and_then(|plot| plot.cutoff),
        ];
        let lod_extra = [1usize, 2]
            .into_iter()
            .map(|slot| {
                let (slot_parts, _) = load_plot_slot(
                    assets,
                    &mut model_cache,
                    objtype,
                    type_name,
                    palette,
                    palette_adaptation,
                    &mut textured_faces,
                    &mut textures_loaded,
                    &mut texture_failures,
                    &mut fallback_plot_warnings,
                    slot,
                );
                let verb = objtype
                    .plot
                    .get(slot)
                    .map(|plot| plot.verb.clone())
                    .unwrap_or_default();
                (verb, slot_parts)
            })
            .collect();

        models.push(ObjectRenderBinding {
            id,
            type_index: record.type_index,
            dead_type_index: dead_type_index.map(|index| index as u32),
            display_name: objtype.display_name.clone(),
            object_class: objtype.object_class,
            plot_verb: objtype
                .plot
                .first()
                .map(|plot| plot.verb.clone())
                .unwrap_or_default(),
            dead_plot_verb,
            move_verb: objtype.move_verb.clone(),
            move_rate: objtype.move_rate,
            move_control: objtype.move_control,
            parts,
            dead_parts,
            cull_radius,
            vertical_center,
            upper_extent,
            lod_cutoffs,
            lod_extra,
            live_template: None,
        });
    }
    println!(
        "spawn: {textures_loaded}/{textured_faces} textured face(s) resolved; failures: {}",
        if texture_failures.is_empty() {
            "none".to_string()
        } else {
            texture_failures.join(",")
        }
    );
    (models, dead_templates)
}

/// Current oracle DAT_00460b34 value for a unit. Kill bookkeeping first
/// tests the lane for nonzero and only then decrements it (0043a7f4-825),
/// so the lane bottoms out at zero rather than becoming negative. Radar and
/// map presentation test nonzero.
pub(crate) fn radar_objective_count(sim: &cg_core::Sim, unit: cg_mission::UnitRef) -> i32 {
    sim.objective_lane(unit)
}

/// Global oracle DAT_00460b28 value: the post-load sum of the objective
/// lanes, decremented only when a death occurs while its unit lane is still
/// nonzero.
pub(crate) fn targets_remaining_count(sim: &cg_core::Sim) -> i32 {
    sim.mission_objectives_remaining()
}

pub(crate) fn preload_trigger_sounds(
    assets: &mut dyn AssetSource,
    rules: &[cg_mission::Rule],
) -> std::collections::HashMap<String, Vec<u8>> {
    let mut sounds = std::collections::HashMap::new();
    for rule in rules {
        for action in &rule.actions {
            let asset = match action {
                cg_mission::Verb::Play { asset }
                | cg_mission::Verb::Squa { asset, .. }
                | cg_mission::Verb::Pend { asset, .. } => asset,
                _ => continue,
            };
            let name = asset.as_str_lossy();
            let asset_key = name.to_ascii_uppercase();
            if sounds.contains_key(&asset_key) {
                continue;
            }
            if let Ok(Some(bytes)) = assets.extract(&name) {
                sounds.insert(asset_key, bytes);
            }
        }
    }
    sounds
}

/// Attach the output device and SoundFont synthesis only for interactive
/// missions. Headless sessions still build the logical music sequencer.
pub(crate) fn install_mission_audio(session: &mut MissionSession, assets: &mut dyn AssetSource) {
    // Stage the ownship cannon report asset ahead of every early return:
    // the fire voice belongs to the audio device rather than the music
    // driver, so it must not depend on a successful soundbank load. The
    // player vehicle profile picks the report asset; a missing custom
    // asset falls back to the stock `CANNON.WAV` so the report never
    // silently disappears on a partially-populated archive.
    let cannon_sound = session.mission_config.vehicle.cannon_sound;
    let cannon_bytes = assets
        .extract(cannon_sound)
        .ok()
        .flatten()
        .or_else(|| assets.extract("CANNON.WAV").ok().flatten());
    if let Some(bytes) = cannon_bytes {
        if let Some(decoded) = audio::decode_wav(&bytes) {
            audio::install_ownship_cannon_sample(decoded);
        }
    }
    if session.audio.is_none() {
        session.audio = MissionAudio::new();
        if let Some(audio) = session.audio.as_ref() {
            audio.set_sfx_mixer(session.sfx_mixer);
        }
    }
    if session.music_driver.is_some() {
        return;
    }
    let Some(sequencer) = session.music_sequencer.as_ref() else {
        return;
    };
    let loaded = config_store::load_host_config();
    let mut audio_config = music_audio::MusicAudioConfig::from_config(
        loaded.config.as_ref(),
        &loaded.location.base_dir,
    );
    if let Some(gain) = session.mission_music_gain_override {
        // The oracle's persisted in-game music row M owns interactive volume.
        // The legacy config scalar remains only for direct sessions that never
        // received a preference block.
        audio_config.volume = gain;
    }
    let (driver, warnings) = match music_audio::MidiMusicDriver::load_from_assets(
        assets,
        &sequencer.playlist,
        &audio_config,
    ) {
        Ok(loaded) => loaded,
        Err(e) => {
            println!("mission music disabled: {e}");
            return;
        }
    };
    for warning in warnings {
        println!("mission music warning: {warning}");
    }
    let attached = session
        .audio
        .as_mut()
        .map(|audio| audio.install_music(&driver))
        .unwrap_or(false);
    if attached {
        println!(
            "mission music enabled: {} backend, {} MIDI slot(s), volume {:.2}",
            driver.backend_label(),
            driver.loaded_slots(),
            driver.volume()
        );
        let mut driver = driver;
        if let Some(sequencer) = session.music_sequencer.as_mut() {
            // Attach synthesis to the already-installed startup activation
            // immediately; the oracle stream starts with mission object
            // initialization rather than waiting for the first sim quantum.
            driver.sync(sequencer);
        }
        session.music_driver = Some(driver);
    } else {
        println!("mission music disabled: no audio output/music sink");
    }
}

/// Effective `enhanced_rockets` from a lobby `START` modifier set - the
/// typed seam multiplayer sessions use to install the option before tick
/// 0. The wire carrier is `modifiers.custom_flags["enhanced_rockets"]`:
/// a JSON boolean, or the strings `"true"`/`"false"` for forward
/// compatibility. Absent or malformed values resolve to stock (`false`).
/// `START` is locked before the first lockstep tick and `parse_modifiers`
/// round-trips `custom_flags` verbatim, so every peer computes the same
/// effective option inside `build_mission_session_inner`.
pub(crate) fn start_modifier_enhanced_rockets(
    modifiers: &crate::net_client::LobbyModifiers,
) -> bool {
    start_modifier_custom_flag_bool(modifiers, "enhanced_rockets")
}

/// Effective `enhanced_cannon` from a lobby `START` modifier set. It uses
/// the same tolerant custom-flag wire contract and stock fallback as
/// `enhanced_rockets`; the server injects the authoritative value before
/// tick 0 so every peer resolves the identical cannon fire-control law.
pub(crate) fn start_modifier_enhanced_cannon(
    modifiers: &crate::net_client::LobbyModifiers,
) -> bool {
    start_modifier_custom_flag_bool(modifiers, "enhanced_cannon")
}

/// Effective `enhanced_hellfires` from a lobby `START` modifier set. The
/// server injects the authoritative custom flag before tick 0; every peer
/// then applies the same fire-and-forget law to normal Hellfire launches.
pub(crate) fn start_modifier_enhanced_hellfires(
    modifiers: &crate::net_client::LobbyModifiers,
) -> bool {
    start_modifier_custom_flag_bool(modifiers, "enhanced_hellfires")
}

fn start_modifier_custom_flag_bool(
    modifiers: &crate::net_client::LobbyModifiers,
    key: &str,
) -> bool {
    match modifiers.custom_flags.get(key) {
        Some(serde_json::Value::Bool(value)) => *value,
        Some(serde_json::Value::String(text)) => text.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

pub(crate) fn build_mission_session(
    assets: &mut dyn AssetSource,
    stem: &str,
    mult: usize,
) -> (MissionSession, Box<[[u8; 3]; 256]>) {
    build_mission_session_sized(assets, stem, 320 * mult, 200 * mult)
}

pub(crate) fn build_mission_session_sized(
    assets: &mut dyn AssetSource,
    stem: &str,
    width: usize,
    height: usize,
) -> (MissionSession, Box<[[u8; 3]; 256]>) {
    build_mission_session_sized_with_loadout(
        assets,
        stem,
        width,
        height,
        None,
        cg_core::VehicleProfile::COMANCHE,
    )
}

/// Build a mission session, optionally applying the preflight screen's final
/// stores over the mission-header defaults. This is the host integration
/// point for the oracle ordering in 00436930: the override is consumed while
/// the mission table is copied into the sim, before POS/object or player
/// construction runs.
pub(crate) fn build_mission_session_sized_with_loadout(
    assets: &mut dyn AssetSource,
    stem: &str,
    width: usize,
    height: usize,
    preflight_stores: Option<cg_mission::LoadoutStores>,
    vehicle: cg_core::VehicleProfile,
) -> (MissionSession, Box<[[u8; 3]; 256]>) {
    build_mission_session_inner(
        assets,
        stem,
        width,
        height,
        preflight_stores,
        1,
        0,
        None,
        None,
        None,
        vehicle,
        Vec::new(),
        cg_core::PlayerPlatform::COMANCHE,
        Vec::new(),
    )
}

/// Interactive single-player launch with the full platform selection -
/// the preflight aircraft page's ground rows resolve through this entry
/// point so a BRDM/BMP-2 selection constructs the ground platform instead
/// of falling back to an airframe.
pub(crate) fn build_mission_session_with_platform(
    assets: &mut dyn AssetSource,
    stem: &str,
    width: usize,
    height: usize,
    preflight_stores: Option<cg_mission::LoadoutStores>,
    platform: cg_core::PlayerPlatform,
) -> (MissionSession, Box<[[u8; 3]; 256]>) {
    build_mission_session_inner(
        assets,
        stem,
        width,
        height,
        preflight_stores,
        1,
        0,
        None,
        None,
        None,
        platform.aircraft_or_comanche(),
        Vec::new(),
        platform,
        Vec::new(),
    )
}

/// Replay entry point: identical to [`build_mission_session_sized_with_loadout`]
/// but the gameplay-tuning profile is resolved from `tuning` instead of
/// `comanche.cfg` - replay callers pass `GameplayTuning::stock()` for oracle
/// comparisons or an explicit `--gameplay-tuning` profile for opt-in runs.
/// `enhanced_hellfires` is likewise explicit so local enhancement config
/// never contaminates oracle comparisons.
pub(crate) fn build_mission_session_with_tuning(
    assets: &mut dyn AssetSource,
    stem: &str,
    width: usize,
    height: usize,
    preflight_stores: Option<cg_mission::LoadoutStores>,
    tuning: cg_core::sim::GameplayTuning,
    enhanced_hellfires: bool,
) -> (MissionSession, Box<[[u8; 3]; 256]>) {
    build_mission_session_inner(
        assets,
        stem,
        width,
        height,
        preflight_stores,
        1,
        0,
        None,
        Some(tuning),
        Some(enhanced_hellfires),
        // Replay/harness construction always flies the oracle airframe;
        // aircraft selection is an interactive single-player input only.
        cg_core::VehicleProfile::COMANCHE,
        Vec::new(),
        cg_core::PlayerPlatform::COMANCHE,
        Vec::new(),
    )
}

/// Multiplayer session construction entry: `player_count` player
/// helicopters spawn into the oracle's reserved object slots 0..=9 from
/// consecutive STARTPOS slots, and `local_slot` selects which one is this
/// host's ownship. `modifiers` are the lobby's `START`-locked tuning -
/// identical bytes on every peer, applied inside the inner builder before
/// lane snapshots capture the clean post-setup state. All existing
/// single-player entry points funnel through the same inner builder with
/// the one-player defaults.
pub(crate) fn build_mission_session_multiplayer(
    assets: &mut dyn AssetSource,
    stem: &str,
    width: usize,
    height: usize,
    preflight_stores: Option<cg_mission::LoadoutStores>,
    player_count: u32,
    local_slot: usize,
    modifiers: &crate::net_client::LobbyModifiers,
) -> (MissionSession, Box<[[u8; 3]; 256]>) {
    build_mission_session_multiplayer_with_aircraft(
        assets,
        stem,
        width,
        height,
        preflight_stores,
        player_count,
        local_slot,
        modifiers,
        &[],
    )
}

/// Multiplayer construction carrying the START-locked per-lane aircraft
/// selections: `lane_aircraft` is parallel to the sorted lane order with
/// each entry the roster aircraft id (embedded shared roster) or `None`
/// for the roster Comanche. Unresolvable ids fall back to the same roster
/// Comanche - the server validates selections at locking time, so this is
/// defense in depth against a truncated/migrated roster. The baked shared
/// roster is the only authority here.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_mission_session_multiplayer_with_aircraft(
    assets: &mut dyn AssetSource,
    stem: &str,
    width: usize,
    height: usize,
    preflight_stores: Option<cg_mission::LoadoutStores>,
    player_count: u32,
    local_slot: usize,
    modifiers: &crate::net_client::LobbyModifiers,
    lane_aircraft: &[Option<String>],
) -> (MissionSession, Box<[[u8; 3]; 256]>) {
    let lanes = player_count.clamp(1, 10) as usize;
    // Per-lane platform resolution: the START-locked ids are aircraft-roster
    // or ground-roster keys in one shared namespace. Aircraft ids resolve
    // first so a future overlapping key keeps the legacy interpretation;
    // unresolved ids fall back to the oracle Comanche exactly like before.
    let slot_platforms: Vec<cg_core::PlayerPlatform> = (0..lanes)
        .map(|lane| {
            lane_aircraft
                .get(lane)
                .and_then(|id| id.as_deref())
                .map(|id| {
                    if let Some(aircraft) = cg_aircraft::resolve_profile(id) {
                        cg_core::PlayerPlatform::Aircraft(aircraft)
                    } else if let Some(ground) = cg_vehicles::resolve_profile(id) {
                        cg_core::PlayerPlatform::Ground(ground)
                    } else {
                        cg_core::PlayerPlatform::COMANCHE
                    }
                })
                .unwrap_or(cg_core::PlayerPlatform::COMANCHE)
        })
        .collect();
    let slot_vehicles: Vec<cg_core::VehicleProfile> = slot_platforms
        .iter()
        .map(|platform| platform.aircraft_or_comanche())
        .collect();
    // The local lane's platform drives ownship presentation: model asset,
    // cockpit composition, prediction profile, and HUD geometry all key
    // off the session-level selection.
    let local_platform = slot_platforms
        .get(local_slot)
        .copied()
        .unwrap_or(cg_core::PlayerPlatform::COMANCHE);
    let local_vehicle = local_platform.aircraft_or_comanche();
    let (mut session, palette) = build_mission_session_inner(
        assets,
        stem,
        width,
        height,
        preflight_stores,
        lanes,
        local_slot,
        Some(modifiers),
        None,
        None,
        local_vehicle,
        slot_vehicles,
        local_platform,
        slot_platforms,
    );
    if player_count <= 1 {
        // A solo client on a server lobby still steps through
        // `step_multiplayer`, which requires the lane install - the inner
        // builder only installs lanes for count > 1 so the ordinary
        // single-player path stays untouched.
        if let Some(id) = session.sim.player {
            session.sim.init_player_slots(&[id], 0);
        }
    }
    (session, palette)
}

#[allow(clippy::too_many_arguments)]
fn build_mission_session_inner(
    assets: &mut dyn AssetSource,
    stem: &str,
    width: usize,
    height: usize,
    preflight_stores: Option<cg_mission::LoadoutStores>,
    player_count: usize,
    local_slot: usize,
    mp_modifiers: Option<&crate::net_client::LobbyModifiers>,
    tuning_override: Option<cg_core::sim::GameplayTuning>,
    enhanced_hellfires_override: Option<bool>,
    vehicle: cg_core::VehicleProfile,
    slot_vehicles: Vec<cg_core::VehicleProfile>,
    platform: cg_core::PlayerPlatform,
    slot_platforms: Vec<cg_core::PlayerPlatform>,
) -> (MissionSession, Box<[[u8; 3]; 256]>) {
    // configuration: tuning and keybinds are data - file first, oracle
    // defaults underneath. Frontend and pause-menu edits write back to the
    // same file; this construction path never treats save variables as the
    // authority when an explicit config key exists.
    let config = config_store::load_config();
    let mut tuning = FlightTuning::from_config(config.as_ref());
    // `--flight-model easy|advanced` anywhere on the command line overrides
    // the config file - the oracle Options-screen variable `I` as a CLI
    // selection. Both models share the caseD physics integrator; the flag
    // selects input-layer processing, damping response, and assist policy.
    if let Some(model) = cli_flight_model() {
        tuning.flight_model = model;
    }
    let keybinds = input::unified_keybinds(config.as_ref());
    let gamepad_settings = input::GamepadSettings::from_config(config.as_ref());
    let see_blades_from_inside = config
        .as_ref()
        .is_some_and(|config| config.bool_or("camera", "see_blades_from_inside", false));
    // The view-cycle list is local presentation data: camera selection never
    // enters the simulation input stream, so multiplayer peers may carry
    // different lists without diverging.
    let view_cycle = config
        .as_ref()
        .and_then(|config| config.get("camera", "view_cycle"))
        .map(camera::parse_view_cycle)
        .unwrap_or_else(|| camera::DEFAULT_VIEW_CYCLE.to_vec());
    // Zoom presets are local presentation data for the same reason as the
    // view cycle: optical zoom never enters the simulation input stream.
    let zoom_presets = config
        .as_ref()
        .and_then(|config| config.get("zoom", "zoom_presets"))
        .map(camera::parse_zoom_presets)
        .filter(|presets| !presets.is_empty())
        .unwrap_or_else(|| camera::DEFAULT_ZOOM_PRESETS.to_vec());

    // Gameplay enhancements install once here, before tick 0. Single-player
    // honors `[enhancements]` in comanche.cfg; multiplayer ignores local
    // config entirely - the lobby START modifiers are the deterministic
    // authority every peer resolves identically (see
    // `start_modifier_enhanced_rockets`). Replay runners pass explicit
    // enhancement overrides so oracle comparisons always run stock unless the
    // replay itself opts in.
    let (gameplay_tuning, sim_modifiers, ammo_multiplier, enhanced_rockets, enhanced_cannon, enhanced_hellfires) =
        match mp_modifiers {
            Some(modifiers) => (
                modifiers.gameplay_tuning.clone(),
                cg_core::SimModifiers {
                    player_damage_scale: modifiers.player_damage_scale,
                    enemy_damage_scale: modifiers.enemy_damage_scale,
                    infinite_ammo: modifiers.infinite_ammo,
                    invulnerable_players: modifiers.invulnerable_players,
                },
                modifiers.ammo_multiplier,
                start_modifier_enhanced_rockets(modifiers),
                start_modifier_enhanced_cannon(modifiers),
                start_modifier_enhanced_hellfires(modifiers),
            ),
            None => (
                Some(tuning_override.unwrap_or_else(|| {
                    config_store::tuning_from_config(config.as_ref())
                })),
                cg_core::SimModifiers::default(),
                1.0,
                config.as_ref().is_some_and(|config| {
                    config.bool_or("enhancements", "enhanced_rockets", false)
                }),
                config.as_ref().is_some_and(|config| {
                    config_store::enhanced_cannon_from_config(config)
                }),
                enhanced_hellfires_override.unwrap_or_else(|| {
                    config.as_ref().is_some_and(|config| {
                        config.bool_or(
                            "enhancements",
                            config_store::ENHANCED_HELLFIRES_KEY,
                            false,
                        )
                    })
                }),
            ),
        };
    // `--collisions-off` / `--no-collisions` anywhere on the command line:
    // collision damage and object-impact response are disabled for testing.
    let collisions_enabled = !cli_collisions_off();
    if !collisions_enabled {
        println!("collisions disabled: no terrain-impact or object-collision damage");
    }
    // Gameplay tuning profiles install once here, before tick 0, under the
    // same authority rule as `enhanced_rockets`: multiplayer resolves ONLY
    // the lobby START modifiers - an absent profile is the server-defined
    // stock, never the client's local `[tuning]` config; single-player
    // reads `comanche.cfg`. `parse_modifiers` rejects malformed profiles,
    // so every peer that reaches this line carries identical values.
    //
    // The deterministic sim half - mission/terrain load, POS object spawn,
    // player fleet, flight/terrain services, triggers, and objective lanes -
    // is the shared `cg-mission-build` implementation `cg-server` also calls.
    let options = cg_mission_build::MissionBuildOptions {
        player_count,
        local_slot,
        // `init_player_slots` installs the lockstep lanes only for
        // multiplayer; interactive single-player sessions keep the ordinary
        // `step` path untouched exactly like the legacy builder.
        install_player_lanes: player_count > 1,
        flight_tuning: tuning,
        gameplay_tuning,
        sim_modifiers,
        ammo_multiplier,
        enhanced_rockets,
        enhanced_cannon,
        enhanced_hellfires,
        preflight_stores,
        collisions_enabled,
        // The interactive menu launch path resolves the player's configured
        // aircraft selection into this profile; replay entries pin the
        // oracle Comanche explicitly. Multiplayer resolves the local lane
        // from the START-locked roster and carries every lane's airframe
        // in `slot_vehicles` so per-slot spawn facts and lockstep behavior
        // lanes follow each pilot's selection.
        vehicle,
        slot_vehicles,
        platform,
        slot_platforms,
    };
    let build = cg_mission_build::build_mission(assets, stem, &options)
        .expect("terrain must load from asset stack");
    let cg_mission_build::MissionBuild {
        sim,
        terrain,
        palette,
        mission,
        spawns,
        player_object_ids,
        player_collision,
        player_objtype,
        player_slot_objtypes,
        player_slot_collisions,
        ..
    } = build;

    let (cloud_name, sky_name) = atmosphere_names(mission.as_ref());
    let atmosphere = load_atmosphere(assets, &cloud_name, &sky_name, &palette);
    // Cloud altitude: mission header carries cloud_layer_feet and the
    // lowest-elevation reference in feet. Fallback to a 300-foot layer when
    // the mission doesn't say.
    let cloud_altitude = mission
        .as_ref()
        .map(|mission| {
            // Oracle exact conversion, consumed directly in world units by
            // the shared-unit cloud plane: object units are
            // (cloud feet - lowest elevation feet) * 87_381.
            cloud_plane_altitude(mission.header.cloud_layer_feet, mission.header.lowest_elevation)
        })
        .unwrap_or(300 * 87_381);
    let (sky, clouds) = match atmosphere {
        Some(atmosphere) => (
            Some(SkyGradient::from_strip(
                atmosphere.sky_strip_height,
                &atmosphere.sky_strip,
                height,
            )),
            Some(CloudLayer::new(
                atmosphere.cloud_size,
                cloud_altitude,
                &atmosphere.cloud_texels,
                atmosphere.cloud_dark_inversion,
                atmosphere.shade_table.clone(),
            )),
        ),
        None => (None, None),
    };
    let star_field = mission
        .as_ref()
        .map(|mission| mission.header.star_field.trim())
        .filter(|name| !name.is_empty() && *name != "-")
        .and_then(|name| assets.extract(name).ok().flatten());
    let celestial_object = load_celestial_model(assets, mission.as_ref(), &palette);
    let celestial_is_sun = mission
        .as_ref()
        .map(|mission| {
            let name = mission.header.sun_object.trim_start();
            name.starts_with('S') || name.starts_with('s')
        })
        .unwrap_or(false);

    // Mission placements spawn inside `build_mission` above; the render
    // bindings are the presentation half of that same construction pass.
    let (mut object_models, dead_object_templates) =
        mission_object_render_bindings(assets, mission.as_ref(), &palette, &spawns);
    // Ownship presentation facts key off the full platform: a ground
    // selection renders the vehicle's own .AI assembly (BRDM/BMP-2) and
    // never the helicopter cockpit artwork, which is airframe-specific
    // oracle content with no ground analogue.
    let ground_profile = platform.ground();
    let presentation_model_asset = ground_profile
        .map(|ground| ground.model_asset)
        .unwrap_or(vehicle.model_asset);
    let player_model = load_player_model(assets, mission.as_ref(), &palette, presentation_model_asset);
    let player_damage_diagram = player_model.as_ref().and_then(|model| {
        match &model.kind {
            crate::mission_objects::PlayerModelKind::Coma(_) => None,
            crate::mission_objects::PlayerModelKind::Assembly { .. } => {
                crate::damage_diagram::build_player_damage_diagram(model)
            }
        }
    });

    // Remote players render through the same articulated assembly as a
    // mission WINGMAN object, so every pilot sees the other helicopters
    // flying and firing in-world. Every slot except the local ownship gets
    // a binding - the ownship renders through the player-model path, with
    // cockpit visibility governed by camera dispatch's blade-detail rule.
    // Multiplayer pilots may fly different airframes: each slot binds the
    // type record its vehicle spawned with (`player_slot_objtypes`), so a
    // Hind lane renders the Hind model rather than the fleet-default
    // Comanche. Geometry loads memoize per type record - a uniform roster
    // still loads its models exactly once.
    if player_count > 1 {
        let mut model_cache = std::collections::HashMap::new();
        let palette_adaptation = mission_palette_adaptation(mission.as_ref());
        let mut textured_faces = 0usize;
        let mut textures_loaded = 0usize;
        let mut texture_failures = Vec::new();
        let mut fallback_plot_warnings = std::collections::HashSet::new();
        // Memo keyed by type-record identity: (parts, lod_extra, collision
        // extents, cutoffs) per distinct slot objtype.
        struct SlotGeometry {
            parts: Vec<ObjectRenderPart>,
            lod_extra: Vec<(String, Vec<ObjectRenderPart>)>,
            cull_radius: i64,
            vertical_center: i64,
            upper_extent: i64,
            lod_cutoffs: [Option<i32>; 2],
        }
        let mut geometry_memo: Vec<(*const cg_mission::ObjectType, SlotGeometry)> = Vec::new();
        for (slot_index, &id) in player_object_ids.iter().enumerate() {
            if slot_index == local_slot {
                continue;
            }
            let slot_objtype = player_slot_objtypes
                .get(slot_index)
                .and_then(|entry| entry.as_deref())
                .or(player_objtype.as_deref());
            let slot_collision = player_slot_collisions
                .get(slot_index)
                .copied()
                .flatten()
                .or(player_collision);
            let Some(objtype) = slot_objtype else { continue };
            let memo_key = objtype as *const cg_mission::ObjectType;
            if !geometry_memo.iter().any(|(key, _)| *key == memo_key) {
                let (parts, _) = load_plot_slot(
                    assets,
                    &mut model_cache,
                    objtype,
                    "PLAYER",
                    &palette,
                    palette_adaptation,
                    &mut textured_faces,
                    &mut textures_loaded,
                    &mut texture_failures,
                    &mut fallback_plot_warnings,
                    0,
                );
                let lod_extra: Vec<(String, Vec<ObjectRenderPart>)> = [1usize, 2]
                    .into_iter()
                    .map(|lod| {
                        let (slot_parts, _) = load_plot_slot(
                            assets,
                            &mut model_cache,
                            objtype,
                            "PLAYER",
                            &palette,
                            palette_adaptation,
                            &mut textured_faces,
                            &mut textures_loaded,
                            &mut texture_failures,
                            &mut fallback_plot_warnings,
                            lod,
                        );
                        let verb = objtype
                            .plot
                            .get(lod)
                            .map(|plot| plot.verb.clone())
                            .unwrap_or_default();
                        (verb, slot_parts)
                    })
                    .collect();
                let (cull_radius, vertical_center, upper_extent) = slot_collision
                    .map(|profile| {
                        (
                            i64::from(profile.coarse_radius),
                            i64::from((profile.upper_extent + profile.lower_extent) >> 1),
                            i64::from(profile.upper_extent),
                        )
                    })
                    .unwrap_or((0, 0, 0));
                geometry_memo.push((
                    memo_key,
                    SlotGeometry {
                        parts,
                        lod_extra,
                        cull_radius,
                        vertical_center,
                        upper_extent,
                        lod_cutoffs: [
                            objtype.plot.first().and_then(|plot| plot.cutoff),
                            objtype.plot.get(1).and_then(|plot| plot.cutoff),
                        ],
                    },
                ));
            }
            let Some((_, geometry)) = geometry_memo.iter().find(|(key, _)| *key == memo_key)
            else {
                continue;
            };
            object_models.push(ObjectRenderBinding {
                id,
                type_index: u32::MAX,
                dead_type_index: None,
                display_name: objtype.display_name.clone(),
                object_class: objtype.object_class,
                plot_verb: objtype
                    .plot
                    .first()
                    .map(|plot| plot.verb.clone())
                    .unwrap_or_default(),
                dead_plot_verb: String::new(),
                move_verb: objtype.move_verb.clone(),
                move_rate: objtype.move_rate,
                move_control: objtype.move_control,
                parts: geometry.parts.clone(),
                dead_parts: Vec::new(),
                cull_radius: geometry.cull_radius,
                vertical_center: geometry.vertical_center,
                upper_extent: geometry.upper_extent,
                lod_cutoffs: geometry.lod_cutoffs,
                lod_extra: geometry.lod_extra.clone(),
                live_template: None,
            });
        }
    }
    let mut sound_assets = std::collections::HashMap::new();
    if let Some(mission) = mission.as_ref() {
        // trigger_compile_all performs exactly two passes over one continuous
        // rule ordinal stream: the mission's first trigger section, then the
        // executable's built-in wingman/alert stream at 00462c1d. Later
        // IF-led mission sections are unreachable oracle data, not additional
        // trigger passes. The rules and objective lanes were already
        // installed inside `build_mission`; this pass only needs the rule
        // list for sound preloading.
        let (rules, mission_rule_count) =
            cg_mission_build::compile_mission_trigger_rules(mission);
        println!(
            "trigger rules compiled: {} mission + {} embedded",
            mission_rule_count,
            rules.len() - mission_rule_count
        );
        sound_assets = preload_trigger_sounds(assets, &rules);
        // Weapon-fire voices: sound 12 cannon.wav is the per-shot cannon
        // report; sound 0x12 missile.wav is hardcoded by every rocket and
        // guided-missile spawn (audio-assets-spec).
        for name in [
            "FIRE.WAV",
            "EXPLODE.WAV",
            "ROTOR.KDA",
            "GEAR.KDA",
            "DOOR.KDA",
            "INSIDE.WAV",
            "COMANCHE.WAV",
            "TANK.WAV",
            "GUN.WAV",
            "TANKBOOM.WAV",
            "CANNON.WAV",
            "MISSILE.WAV",
            "WARNLOCK.WAV",
            "WARNTORQ.WAV",
            "ARTIL.WAV",
            "WATEREXP.WAV",
            "CPLT029.WAV",
            "BASE012.WAV",
            "WING061.WAV",
            "HITBYMIS.WAV",
        ] {
            if let Ok(Some(bytes)) = assets.extract(name) {
                sound_assets.insert(name.to_string(), bytes);
            }
        }
        println!("trigger sounds preloaded: {}", sound_assets.len());
    }

    let inf_resources = load_inf(assets, stem);
    // DAT_00417a00-shaped palette-pair translucency table. Cockpit normal
    // art consumes it during the filtered resolution scaler; polygon deferred
    // blend classes share the same immutable table later.
    let blend_table = std::sync::Arc::new(cg_harness::build_palette_blend_table(&palette));
    let cockpit_adaptation = mission_palette_adaptation(mission.as_ref());
    let cockpit_style = configured_cockpit_style(&vehicle);
    let hud_fonts = hud::HudFonts::load(assets);
    // Ground platforms have no helicopter cockpit: the oracle panel
    // artwork is airframe-specific content, so every cockpit surface
    // stays unloaded and the camera starts on the external chase view
    // instead of the pilot seat (player-ground-vehicles spec §4.7).
    let ground_platform = ground_profile.is_some();
    let cockpit = if ground_platform {
        None
    } else {
        load_forward_cockpit_panel(
            assets,
            &palette,
            &blend_table,
            cockpit_adaptation,
            width,
            height,
            cockpit_style,
            &hud_fonts,
            effective_seat_lateral(&vehicle),
        )
    };
    let cockpit_left = if ground_platform {
        None
    } else {
        load_cockpit_pair_named(
            assets,
            &palette,
            &blend_table,
            cockpit_adaptation,
            "CC_LT.PCX",
            "CC_LTZ.PCX",
            width,
            height,
            false,
        )
    };
    let cockpit_right = if ground_platform {
        None
    } else {
        load_cockpit_pair_named(
            assets,
            &palette,
            &blend_table,
            cockpit_adaptation,
            "CC_RT.PCX",
            "CC_RTZ.PCX",
            width,
            height,
            false,
        )
    };
    let cockpit_close = if ground_platform {
        None
    } else {
        load_cockpit_pair_named(
            assets,
            &palette,
            &blend_table,
            cockpit_adaptation,
            "CC_WIN.PCX",
            "CC_WINZ.PCX",
            width,
            height,
            false,
        )
    };
    println!(
        "cockpit art: forward={} left={} right={} close={}",
        cockpit.is_some(),
        cockpit_left.is_some(),
        cockpit_right.is_some(),
        cockpit_close.is_some(),
    );
    let sun_slope = mission.as_ref().map(|mission| mission.header.sun_slope).unwrap_or(25);
    let sun_pitch_angle = cockpit_light::sun_pitch_angle(sun_slope, terrain.scale_bits() as i32);
    // DAT_00424280 is initialized data in WC3.EXE (bytes 00 00 00 c0).
    // No mission-load writer is needed for the normal forward cockpit path.
    let sun_bearing = 3u32 << 30;
    let terrain_occlusion: std::sync::Arc<[u8]> =
        cockpit_light::build_terrain_occlusion_grid(&terrain).into();
    println!(
        "hud fonts: 8={} 12={} 16={} 24={} 32={}",
        hud_fonts.hud8.is_some(),
        hud_fonts.hud12.is_some(),
        hud_fonts.hud16.is_some(),
        hud_fonts.hud24.is_some(),
        hud_fonts.hud32.is_some(),
    );
    // Shipping FONTMGR bank entries 0..=3 in load order. BAR0 begins with
    // `|0`; the resolution-class byte is added to that digit before indexing
    // the bank, exactly as in the oracle renderer.
    let mut menu_bar_fonts = [None, None, None, None];
    for (slot, name) in
        menu_bar_fonts
            .iter_mut()
            .zip(["helv8.FNT", "helv12.FNT", "helv24.FNT", "HUD5.FNT"])
    {
        *slot = assets
            .extract(name)
            .ok()
            .flatten()
            .and_then(|bytes| cg_asset::parse_fnt(&bytes).ok());
    }
    println!(
        "menu bar fonts: helv8={} helv12={} helv24={} hud5={}",
        menu_bar_fonts[0].is_some(),
        menu_bar_fonts[1].is_some(),
        menu_bar_fonts[2].is_some(),
        menu_bar_fonts[3].is_some(),
    );
    // Oracle standard-colour table entries, resolved into the mission
    // palette. The byte-proven default H-key colour mode 0 is white primary
    // with light-gray secondary (hud-geometry-spec §6.2); warning is the
    // salmon/red emphasis and inset the dark gray of the TD-box inner pass.
    let (primary_rgb, secondary_rgb) = hud::HudColorMode::default().rgb();
    let hud_colors = hud::HudColors {
        primary: nearest_palette_index(primary_rgb, &palette),
        secondary: nearest_palette_index(secondary_rgb, &palette),
        warning: nearest_palette_index([255, 103, 103], &palette),
        warning_dim: nearest_palette_index([146, 49, 49], &palette),
        inset: nearest_palette_index([84, 84, 84], &palette),
    };
    let hud_color = hud_colors.primary;
    let mfd_color = nearest_palette_index([0, 180, 0], &palette);
    let mfd_dark = nearest_palette_index([0, 55, 0], &palette);
    let mfd_bright_green = nearest_palette_index([51, 255, 51], &palette);
    let mfd_healthy = nearest_palette_index([29, 146, 29], &palette);
    let mfd_damaged = nearest_palette_index([250, 240, 63], &palette);
    let mfd_destroyed = nearest_palette_index([255, 103, 103], &palette);
    // Ordnance effect palette indices, resolved once per session: oracle
    // tracer warm yellow-white, smoke-trail gray, explosion core/mid/rim,
    // and the motor-flare bright yellow-white.
    let ordnance_colors = cg_render::effects::OrdnanceColors {
        tracer: nearest_palette_index(cg_render::effects::TRACER_RGB, &palette),
        smoke: nearest_palette_index([161, 161, 161], &palette),
        fire_core: nearest_palette_index([255, 248, 192], &palette),
        fire_mid: nearest_palette_index([255, 151, 79], &palette),
        fire_smoke: nearest_palette_index([84, 69, 58], &palette),
        flare: nearest_palette_index([255, 255, 144], &palette),
    };
    // Oracle precipitation palette setup at 0045878f first passes the snow
    // and rain RGB probes through the mission palette adaptation filter
    // (0041b4f1), then nearest-matches the adapted colors into the master
    // palette.
    let weather_colors = cg_render::WeatherColors::resolve(
        &palette,
        cockpit_adaptation.0,
        cockpit_adaptation.1,
        cockpit_adaptation.2,
    );
    // The lobby `weather_override` replaces the mission-header snowfall
    // dword identically on every peer.
    let weather_mode = mp_modifiers
        .and_then(|mission| mission.weather_override)
        .unwrap_or_else(|| mission.as_ref().map(|mission| mission.header.snowfall).unwrap_or(0));
    let weather = cg_render::WeatherSystem::new(weather_mode, width, weather_colors);
    // Ordnance visual models - the byte-verified oracle assets of the
    // visual-exact spec: projectile bodies (high/low detail pair), the
    // effect flipbook quads, the GLUE smoke-trail ribbon, the motor-flare
    // card, and the cannon bullet. Face textures resolve through the same
    // PCX/LZP1 pipeline as mission object textures; the effect models'
    // consecutive face records are the flipbook frames.
    let mut ordnance_cache = std::collections::HashMap::new();
    let mut ordnance_textured = 0usize;
    let mut ordnance_tex_loaded = 0usize;
    let mut ordnance_tex_failures = Vec::new();
    let ordnance_palette_adaptation = mission_palette_adaptation(mission.as_ref());
    let mut load_ordnance = |name: &str| {
        load_object_model(
            assets,
            &mut ordnance_cache,
            name,
            &palette,
            ordnance_palette_adaptation,
            &mut ordnance_textured,
            &mut ordnance_tex_loaded,
            &mut ordnance_tex_failures,
        )
    };
    let ordnance_assets = OrdnanceAssets {
        rocket_h: load_ordnance("rock_h.3do"),
        rocket_l: load_ordnance("rock_l.3do"),
        bullet: load_ordnance("bullet.3do"),
        trail: load_ordnance("tra_h.3do"),
        flare: load_ordnance("flare.3do"),
        airboom: load_ordnance("airboom.3do"),
        dirtboom: load_ordnance("dirtboom.3do"),
        dust: load_ordnance("dust.3do"),
        flames: load_ordnance("flames.3do"),
        deb01: load_ordnance("deb01.3do"),
        emb01: load_ordnance("emb01.3do"),
        wetu: load_ordnance("wetu.3do"),
        nuke2: load_ordnance("nuke2.3do"),
        sparks: load_ordnance("sparks.3do"),
        smoke: load_ordnance("smoke.3do"),
    };
    if !ordnance_tex_failures.is_empty() {
        println!(
            "ordnance texture failures: {}",
            ordnance_tex_failures.join(", ")
        );
    }
    // Mission music playlist: the header `Music` field's first significant
    // character selects `<letter>.MPL` (aliases 0→D, 1→N). C1M1 uses `A`,
    // so the oracle plays A.MPL - pad lead-in into the looping flight row
    // with adaptive combat/dire/scary transitions. The logical sequencer is
    // constructed here; interactive entry points install the SoundFont
    // synthesis driver separately so headless diagnostics need no audio device.
    let music_sequencer = mission.as_ref().and_then(|mission| {
        let mpl_name = cg_mission::playlist_name(&mission.header.music);
        match assets.extract(&mpl_name) {
            Ok(Some(bytes)) => {
                let text = String::from_utf8_lossy(&bytes);
                match cg_mission::parse_mpl(&text) {
                    Ok(playlist) => {
                        println!(
                            "music playlist {mpl_name} loaded ({} slots)",
                            playlist.slots.len()
                        );
                        let mut sequencer = cg_mission::MusicSequencer::new(playlist);
                        // Oracle mission object initialization starts row 0
                        // and appends row 1 before the first adaptive-music
                        // scan/update. Keeping that ordering here prevents a
                        // first-tick adaptive queue from retroactively using
                        // stream-cue frontiers already passed during startup.
                        sequencer.start_mission();
                        Some(sequencer)
                    }
                    Err(e) => {
                        println!("music playlist {mpl_name}: {e}");
                        None
                    }
                }
            }
            Ok(None) => {
                println!("music playlist {mpl_name} absent from asset stack");
                None
            }
            Err(e) => {
                println!("music playlist {mpl_name}: extract error {e}");
                None
            }
        }
    });
    let music_adaptive = music_sequencer
        .as_ref()
        .map(|_| cg_mission::AdaptiveMusic::new());
    let player_initial_hp = sim
        .player
        .and_then(|id| sim.objects.get(id))
        .map(|object| object.hull)
        .unwrap_or(500);
    // The forward cockpit world viewport is vertically shorter than the
    // framebuffer. Oracle camera seeding centers in that viewport
    // (`(H>>1)*S`), not in the full framebuffer and not in the legacy 45%
    // raster fraction. The pitch-smoothed panel slide is applied per frame.
    let base_horizon = (crate::cockpit_custom::viewport_rects_for_style(
        cockpit_style,
        width as i32,
        height as i32,
        effective_seat_lateral(&vehicle),
    )
    .forward_world
    .h
        / 2)
    .max(1);
    let mut camera_system = camera::CameraSystem::new();
    camera_system.see_blades_from_inside = see_blades_from_inside;
    camera_system.set_seat_lateral_offset(effective_seat_lateral(&vehicle));
    if let Some(ground) = ground_profile {
        // Ground vehicles open on the external chase view: there is no
        // cockpit to sit in, and the oracle cockpit-seat camera position
        // has no meaning inside a ground hull. The mode bytes remain
        // user-selectable afterwards exactly like an airframe. The boom
        // tuning comes from the roster profile: a shorter pullback and a
        // height raise that lifts the camera over the hull.
        camera_system.select_mode(camera::MODE_CHASE);
        camera_system.set_chase_tuning(ground.chase_distance, ground.camera_height);
        camera_system.set_ground_attitude_smoothing();
    }
    // Gunsight magnification cap is roster data per platform; the camera's
    // zoom floor is the scalar that cap converts to, so the manual zoom keys
    // and the preset stepper share the same travel.
    camera_system.set_zoom_floor(camera::zoom_preset_scalar(
        100,
        sim.player_platform.max_zoom_x100(),
    ));
    let shade_table = clouds
        .as_ref()
        .map(|clouds| std::sync::Arc::new(clouds.shade_table.clone()));
    // CPU Original renders terrain, sky, clouds, objects, and ordnance
    // straight into the output-sized frame with roll in their ray/projection
    // seeds. CPU Enhanced owns a separate lazily resized overscan frame for
    // its unrolled source image; leaving it 1x1 here keeps the canonical CPU
    // and GPU paths from paying that allocation.
    let mut world_frame = Frame::new(width, height);
    world_frame.blend_table = Some(blend_table.clone());
    world_frame.shade_table = shade_table.clone();
    // Recording starts with the mission itself in the oracle. Generation
    // zero is written before the first input quantum so a restarted playback
    // has the same startup preload shape as the live recording stream.
    let demo_recorder = crate::mission_session::new_interactive_recorder(
        stem,
        &sim,
        512,
        camera_system.mode(),
    );
    let session = MissionSession {
        // Immutable mission-load configuration must be captured before the
        // `sim` move below; multiplayer thin-client mode reads it instead of the
        // never-stepped startup sim.
        mission_config: crate::mission_session::MissionConfig::from_sim(&sim),
        terrain,
        sim,
        keybinds,
        input_integrator: FlightInputIntegrator::default(),
        gamepad_settings,
        menu_pad_nav: input::MenuPadNav::default(),
        camera_system,
        view_cycle,
        // The camera opens unzoomed - already at the head of the sorted
        // preset list - so the first step press selects the second entry
        // rather than re-applying the unzoomed view.
        zoom_preset_index: usize::from(zoom_presets.len() > 1),
        zoom_presets,
        // Oracle keyboard throttle centres at 0x200 - the neutral detent
        // the recentering logic writes. Starting at full-down forced the
        // player to hold collective-up continuously.
        collective: 512,
        altitude_lock_active: false,
        altitude_modal: None,
        wingman_orders_modal: false,
        previous_mapper_collective: 128,
        // `[enhancements] rocket_burst_mode` - non-oracle input-mapping
        // preset. Unlike the gameplay enhancements above it needs no
        // multiplayer/replay authority split: it only reshapes live local
        // input into ordinary oracle fire events, and playback injects
        // below the mapper entirely, so every session type can share the
        // file value. Absent or stock means exact pass-through.
        rocket_burst_mode: config_store::EnhancementSettings::from_config(config.as_ref())
            .rocket_burst_mode,
        rocket_burst: crate::mission_session::rocket_burst::RocketBurstInput::default(),
        panel_pitch_smoothed: 0,
        target_persistence_timer: 22,
        target_persistence_id: None,
        rotor_instrument_ticks: 120,
        hud_agl_sample: 0,
        hud_agl_ema: 0,
        hud_agl_marker: 0,
        base_horizon,
        cam: Camera {
            x: 512 << POS_FRAC,
            z: 900 << POS_FRAC,
            alt: 120,
            angle: 0,
            roll: 0,
            horizon: base_horizon,
        },
        frame: world_frame,
        enhanced_roll_frame: Frame::new(1, 1),
        pre_panel_scratch: Vec::new(),
        blend_table,
        shade_table,
        params: RenderParams::default(),
        // `[enhancements] terrain_distance`/`object_distance` - non-oracle
        // presentation preset levels, 0 (stock) by default and migrated
        // per-channel from the legacy `enhanced_render_distance` slider.
        // Interactive sessions honor the local config; replay runners
        // explicitly override these fields so oracle comparisons always
        // run the stock path unless the caller opts in.
        terrain_distance_level: config_store::EnhancementSettings::from_config(config.as_ref())
            .terrain_distance_level,
        object_distance_level: config_store::EnhancementSettings::from_config(config.as_ref())
            .object_distance_level,
        sky,
        clouds,
        weather,
        weather_visual_rng: cg_render::WeatherVisualRng::new(),
        star_field,
        star_twinkle_seed: cg_render::STARFIELD_SEED_INIT,
        celestial_object,
        celestial_is_sun,
        object_models,
        dead_object_templates,
        radar_terrain_mask: mission
            .as_ref()
            .map(|mission| mission.header.line_of_sight_byte != 0)
            .unwrap_or(false),
        player_model,
        player_damage_diagram,
        player_world: (0, 0, 0),
        inf: inf_resources,
        message: None,
        end_flow: MissionEndFlow::new(),
        // Retail plaintext debrief script: same WC3.MNU load the frontend
        // performs, repeated here because mission sessions are built
        // outside the menu shell (CLI launches, replays, lockstep). The
        // script is small; parsing per session is negligible next to the
        // terrain/asset load.
        debrief_pages: assets
            .extract("WC3.MNU")
            .ok()
            .flatten()
            .map(|bytes| crate::fontmgr::MnuTables::parse(&crate::fontmgr::decode_script_bytes(&bytes)))
            .as_ref()
            .and_then(crate::mission_end::DebriefPages::from_tables),
        pilot_name: String::new(),
        end_mission_command_pending: false,
        demo_recorder,
        replay_pump: None,
        recording_input_backlog: crate::mission_session::InputBacklog::default(),
        playback_entered: false,
        mp_respawn_requested: false,
        mp_death_noticed: false,
        mp_spectator_camera_restore_mode: None,
        mp_weapon_slot: None,
        mp_tm_memory_mode: None,
        mp_tm_priority_mode: None,
        mp_peer_left_reported: 0,
        mp_roster_names: Vec::new(),
        player_dead_since: -1,
        active_mp_session: None,
        mp_input_backlog: crate::mission_session::InputBacklog::default(),
        mp_diag_frames: 0,
        mp_diag_advance_micros: 0,
        mp_diag_advance_max_micros: 0,
        mp_diag_render_micros: 0,
        mp_diag_corr_max: 0,
        mp_input_visible_start: None,
        mp_diag_input_visible_micros: 0,
        mp_diag_input_visible_max_micros: 0,
        mp_diag_input_visible_count: 0,
        mp_last_frame_complete: None,
        mp_diag_frame_interval_micros: 0,
        mp_diag_frame_interval_max_micros: 0,
        mp_diag_frame_interval_count: 0,
        mp_diag_frame_interval_over_25ms: 0,
        mp_mission_view: None,
        presented_quanta_total: 1,
        presented_quanta_index: 0,
        diag_prev_camera_pose: None,
        fire_feedback: crate::mission_session::FireFeedback::default(),
        warnlock_cadence: crate::mission_session::WarnlockCadence::default(),
        warntorq_cadence: crate::mission_session::WarnlockCadence::default(),
        pause: None,
        edit_menu_enabled: false,
        mission_type_byte: mission
            .as_ref()
            .map(|mission| mission.header.mission_type as u8)
            .unwrap_or(0),
        cheat_counter: 0,
        cheat_entry: None,
        cheat_mercenary_active: false,
        sim_frozen: false,
        host_request: None,
        waypoint_names: mission
            .as_ref()
            .map(|mission| mission.waypoints.iter().map(|waypoint| waypoint.name.clone()).collect())
            .unwrap_or_default(),
        cockpit_adaptation,
        cockpit_style,
        seat_lateral_offset: effective_seat_lateral(&vehicle),
        cockpit,
        cockpit_left,
        cockpit_right,
        cockpit_close,
        sun_pitch_angle,
        sun_bearing,
        terrain_occlusion,
        hud_fonts,
        menu_bar_fonts,
        hud_colors,
        hud_color,
        hud_color_mode: hud::HudColorMode::default(),
        palette: palette.clone(),
        // Oracle initial detail level is 3 (full HUD) - the retail shipped
        // C3.SAV preference default; decode-huddetail findings. The detail
        // key cycles 0->1->2->3->0, matching the increment-and-wrap handler.
        hud_detail: 3,
        mfd_color,
        mfd_dark,
        mfd_bright_green,
        mfd_healthy,
        mfd_damaged,
        mfd_destroyed,
        mfd_pages: mfd::PageState::default(),
        map_zoom: mfd::MAP_ZOOM_INITIAL,
        map_detail: 0,
        teammate_cycle: -1,
        sensor_remap: mfd::build_sensor_remap(&palette),
        ordnance_colors,
        ordnance_assets,
        sound_assets,
        audio: None,
        sfx_mixer: audio::SfxMixer::default(),
        pending_preference_audio: Vec::new(),
        control_config_dirty: false,
        camera_config_dirty: false,
        configured_resolution: (width, height),
        video_config_dirty: false,
        gpu_renderer_config_dirty: false,
        anti_aliasing_config_dirty: false,
        render_distance_config_dirty: false,
        sound_volume_index: 5,
        in_game_music_index: 2,
        menu_music_index: 3,
        mission_music_gain_override: None,
        rotor_loop: None,
        rotor_loop_sound_number: 0,
        ground_engine_loop: None,
        ground_engine_loop_sound_number: 0,
        object_loop_voices: std::collections::HashMap::new(),
        music_sequencer,
        music_adaptive,
        music_driver: None,
        player_initial_hp,
        view: camera::CameraPose::direct(&camera::ObjectSnapshot {
            x: 0,
            z: 0,
            alt: 0,
            vx: 0,
            vz: 0,
            vy: 0,
            yaw: 0,
            pitch: 0,
            roll: 0,
            vertical_offset: 0,
            radius: 0,
            table_index: u32::MAX,
        }),
        // Show FPS: the Options → Video row persists `[video] show_fps`;
        // `--fps`/`--show-fps` remains an override that forces the readout
        // on regardless of the file. Replay callers re-pin the field after
        // construction so comparison frames stay clean unless requested.
        show_fps: cli_show_fps()
            || config
                .as_ref()
                .is_some_and(|config| config.bool_or("video", config_store::SHOW_FPS_KEY, false)),
        fps_window_start: web_time::Instant::now(),
        fps_frames: 0,
        fps_value: 0,
        frame_timing: crate::mission_session::FrameTimingAccum::default(),
        // Mission construction is canonical/headless-safe CPU Original.
        // Interactive shell constructors immediately overlay the configured
        // presentation renderer; replay and diagnostic callers must not
        // inherit that interactive default here.
        renderer_mode: crate::cli_config::RendererMode::CpuOriginal,
        gpu_msaa: config_store::EnhancementSettings::from_config(config.as_ref()).gpu_msaa,
        gpu_fxaa: config_store::EnhancementSettings::from_config(config.as_ref()).gpu_fxaa,
        gpu_capabilities: cg_shell::GpuDisplayCapabilities::default(),
        gpu_renderer: None,
        gpu_fallback_reported: false,
        presentation_time_pause_pending: false,
        gpu_overlay_viewport: (0, 0, 0, 0),
        gpu_overlay_coverage: Vec::new(),
        gpu_black_index: nearest_palette_index([0, 0, 0], &palette),
        gpu_tads_viewport: None,
        gpu_tads_target: None,
        gpu_sensor_viewport: None,
        last_render_timing: RenderTiming::default(),
    };
    (session, palette)
}

