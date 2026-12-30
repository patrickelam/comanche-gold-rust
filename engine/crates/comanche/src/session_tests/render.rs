use super::*;
use crate::mission_objects::retemplate_binding;

fn render_binding_for_test(
    id: cg_core::ObjectId,
    type_index: u32,
    dead_type_index: Option<u32>,
) -> ObjectRenderBinding {
    ObjectRenderBinding {
        id,
        type_index,
        dead_type_index,
        display_name: "TEST".to_string(),
        object_class: 0,
        plot_verb: String::new(),
        dead_plot_verb: String::new(),
        move_verb: String::new(),
        move_rate: None,
        move_control: None,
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

fn view_with_single_object(type_index: Option<u32>, generation: u32) -> MissionView {
    let mut sim = cg_core::Sim::new();
    sim.objects.spawn(test_object(cg_core::object::Behavior::Structure));
    let mut view = MissionView::from_sim(&sim);
    let entry = &mut view.objects[0];
    entry.type_index = type_index;
    entry.generation = generation;
    entry.object.generation = generation;
    view
}

fn dead_templates_for_test(type_indices: &[u32]) -> std::collections::HashMap<u32, ObjectRenderBinding> {
    type_indices
        .iter()
        .map(|&type_index| {
            (
                type_index,
                render_binding_for_test(
                    cg_core::ObjectId {
                        index: 0,
                        generation: 0,
                    },
                    type_index,
                    None,
                ),
            )
        })
        .collect()
}

#[test]
fn render_bindings_do_not_follow_reused_slots_into_unregistered_ordnance() {
    let mut sim = cg_core::Sim::new();
    let structure_id = sim
        .objects
        .spawn(test_object(cg_core::object::Behavior::Structure));
    sim.register_object_type(structure_id, test_registration(21, Some(22)));
    let live_binding = render_binding_for_test(structure_id, 21, Some(22));
    assert!(object_binding_matches_current_type(&sim, &live_binding));

    sim.objects
        .get_mut(structure_id)
        .unwrap()
        .retire_kill_self();
    let bullet_id = sim
        .objects
        .spawn(test_object(cg_core::object::Behavior::Bullet));
    assert_eq!(
        bullet_id.index, structure_id.index,
        "the oracle allocator reuses the first vacant slot"
    );
    assert_ne!(bullet_id.generation, structure_id.generation);
    assert!(
        !object_binding_matches_current_type(&sim, &live_binding),
        "a recycled unregistered ordnance slot must not inherit the hangar/structure model",
    );
}

#[test]
fn render_bindings_match_dynamic_dead_replacement_types() {
    let mut sim = cg_core::Sim::new();
    let replacement_id = sim
        .objects
        .spawn(test_object(cg_core::object::Behavior::Structure));
    sim.register_object_type(replacement_id, test_registration(22, None));
    let dead_binding = render_binding_for_test(replacement_id, 22, None);
    assert!(
        object_binding_matches_current_type(&sim, &dead_binding),
        "a cloned replacement template matches the object's registered dead type",
    );
    let wrong_live_binding = render_binding_for_test(replacement_id, 21, Some(24));
    assert!(
        !object_binding_matches_current_type(&sim, &wrong_live_binding),
        "unrelated live/dead type pairs do not render the replacement object",
    );

    let mut templates = std::collections::HashMap::new();
    templates.insert(22u32, dead_binding.clone());
    let mut bindings = Vec::new();
    sync_dynamic_object_render_bindings_into(&sim, &mut bindings, &templates);
    assert_eq!(
        bindings.len(),
        1,
        "the unbound replacement receives a cloned template"
    );
    assert_eq!(bindings[0].id, replacement_id);
    assert_eq!(bindings[0].type_index, 22);
    sync_dynamic_object_render_bindings_into(&sim, &mut bindings, &templates);
    assert_eq!(
        bindings.len(),
        1,
        "slot deduplication keeps synchronization idempotent"
    );
}

/// Multiplayer respawn reverses the in-place wreck retemplate: the player
/// airframe's live sentinel type exists in no dead-template table, so the
/// only way back is the preserved live binding. Without restoration the
/// wreck visual (and the type-validity render gate's rejection) was
/// permanent and the respawned peer never rendered.
#[test]
fn retemplate_binding_restores_live_visual_after_respawn() {
    let player_id = cg_core::ObjectId {
        index: 3,
        generation: 0,
    };
    let mut binding = render_binding_for_test(player_id, u32::MAX, None);
    let wreck_template = render_binding_for_test(player_id, 0x10, None);
    let mut templates = std::collections::HashMap::new();
    templates.insert(0x10u32, wreck_template);

    // Death morphs the slot to the fixed airborne-wreck type record.
    assert!(retemplate_binding(&mut binding, 0x10, &templates));
    assert_eq!(binding.type_index, 0x10, "death rebinds to the wreck template");
    assert!(
        binding.live_template.is_some(),
        "the live airframe binding is preserved across the wreck retemplate"
    );

    // Respawn returns the object to the sentinel live type, which has no
    // template entry: the binding must restore the preserved live visual.
    assert!(retemplate_binding(&mut binding, u32::MAX, &templates));
    assert_eq!(binding.type_index, u32::MAX, "respawn restores the live airframe binding");
    assert!(binding.live_template.is_none(), "the restored binding is the pristine live visual");

    // A second death/respawn cycle recaptures and restores again.
    assert!(retemplate_binding(&mut binding, 0x10, &templates));
    assert!(retemplate_binding(&mut binding, u32::MAX, &templates));
    assert_eq!(binding.type_index, u32::MAX);

    // Unknown types with no live-binding relationship leave the binding
    // untouched (ordnance/debris types in the same slot must not inherit it).
    assert!(retemplate_binding(&mut binding, 0x10, &templates));
    assert!(!retemplate_binding(&mut binding, 0x777, &templates));
    assert_eq!(binding.type_index, 0x10);
}

#[test]
fn sim_binding_sync_retires_stale_generation_and_binds_recycled_occupant() {
    let mut sim = cg_core::Sim::new();
    let original = sim
        .objects
        .spawn(test_object(cg_core::object::Behavior::Structure));
    sim.register_object_type(original, test_registration(21, None));
    let mut bindings = vec![render_binding_for_test(original, 21, None)];
    let mut templates = std::collections::HashMap::new();
    templates.insert(
        22u32,
        render_binding_for_test(original, 22, None),
    );

    sim.objects.get_mut(original).unwrap().retire_kill_self();
    let recycled = sim
        .objects
        .spawn(test_object(cg_core::object::Behavior::Structure));
    assert_eq!(recycled.index, original.index);
    assert_ne!(recycled.generation, original.generation);
    sim.register_object_type(recycled, test_registration(22, None));

    sync_dynamic_object_render_bindings_into(&sim, &mut bindings, &templates);
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].id, recycled);
    assert_eq!(bindings[0].type_index, 22);
    assert!(bindings[0].live_template.is_none());
}

#[test]
fn first_binding_lookup_preserves_vector_order_for_reused_slots() {
    let stale = render_binding_for_test(
        cg_core::ObjectId {
            index: 7,
            generation: 0,
        },
        21,
        Some(22),
    );
    let dynamic = render_binding_for_test(
        cg_core::ObjectId {
            index: 7,
            generation: 1,
        },
        22,
        None,
    );
    let other = render_binding_for_test(
        cg_core::ObjectId {
            index: 8,
            generation: 0,
        },
        23,
        None,
    );
    let bindings = vec![stale, dynamic, other];
    let lookup = first_object_binding_indices_by_slot(&bindings);

    assert_eq!(
        first_object_binding_for_slot(&bindings, &lookup, 7)
            .expect("slot 7 binding")
            .type_index,
        21,
        "the indexed scan keeps the first vector binding even after slot reuse"
    );
    assert_eq!(
        first_object_binding_for_slot(&bindings, &lookup, 8)
            .expect("slot 8 binding")
            .type_index,
        23,
        "independent dynamic bindings remain reachable"
    );
    assert!(first_object_binding_for_slot(&bindings, &lookup, 9).is_none());
}

#[test]
fn shared_cpu_gpu_player_visual_owner_follows_type_lifecycle_and_identity() {
    let mut sim = cg_core::Sim::new();
    let player_id = sim
        .objects
        .spawn_player(test_object(cg_core::object::Behavior::Helicopter));
    sim.player = Some(player_id);
    sim.register_object_type(player_id, test_registration(u32::MAX, None));
    let mut view = MissionView::from_sim(&sim);

    assert_eq!(player_visual_owner(&view), PlayerVisualOwner::ArticulatedOwnship);
    assert!(articulated_player_visual_object(&view, true).is_some());
    assert!(
        articulated_player_visual_object(&view, false).is_none(),
        "cockpit/interior views never use the external articulated ownship pass"
    );

    // The network view normalizes the registered player sentinel type to
    // `None`; both representations mean the live articulated airframe.
    view.objects[0].type_index = None;
    assert_eq!(player_visual_owner(&view), PlayerVisualOwner::ArticulatedOwnship);

    // A dead falling airframe remains the articulated visual until the
    // authoritative type morphs. Hull/death flags alone do not transfer
    // ownership to the ordinary binding.
    view.objects[0].object.hull = 0;
    view.objects[0].object.flags |= cg_core::sim::OBJECT_DEAD_FLAG;
    assert_eq!(player_visual_owner(&view), PlayerVisualOwner::ArticulatedOwnship);

    for wreck_type in [0x10, 0x0e] {
        view.objects[0].type_index = Some(wreck_type);
        for _ in 0..300 {
            assert_eq!(player_visual_owner(&view), PlayerVisualOwner::ObjectBinding);
            assert!(articulated_player_visual_object(&view, true).is_none());
        }
    }

    // Respawn returns the same entity to the live sentinel/unregistered type;
    // the shared CPU/GPU decision immediately gives ownership back to the
    // articulated pass.
    view.objects[0].type_index = None;
    view.objects[0].object.hull = 1;
    view.objects[0].object.flags &= !cg_core::sim::OBJECT_DEAD_FLAG;
    assert_eq!(player_visual_owner(&view), PlayerVisualOwner::ArticulatedOwnship);
    assert!(articulated_player_visual_object(&view, true).is_some());

    // A stale lane handle must not resolve to a new-generation occupant, and
    // a retired object owns no visual at all.
    view.objects[0].generation += 1;
    view.objects[0].object.generation += 1;
    assert_eq!(player_visual_owner(&view), PlayerVisualOwner::Absent);
    let current_id = view.objects[0].id();
    view.player = Some(current_id);
    view.objects[0].object.alive = false;
    assert_eq!(player_visual_owner(&view), PlayerVisualOwner::Absent);
}

#[test]
fn view_binding_sync_rekeys_same_type_and_replaces_different_type_generation_reuse() {
    let templates = dead_templates_for_test(&[21, 22]);

    // Same-type reuse: the type-level geometry may serve the new entity, but
    // its identity is rekeyed and no prior live-template chain is retained.
    let view = view_with_single_object(Some(21), 1);
    let stale_id = cg_core::ObjectId {
        index: view.objects[0].index,
        generation: 0,
    };
    let mut bindings = vec![render_binding_for_test(stale_id, 21, Some(22))];
    sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].id.generation, 1);
    assert_eq!(bindings[0].type_index, 21);
    assert!(bindings[0].live_template.is_none());

    // Different-type reuse: the old binding is retired first, then the new
    // occupant receives its own fresh template rather than inheriting or
    // retemplating the old entity's chain.
    let mut view = view_with_single_object(Some(22), 1);
    let mut bindings = vec![render_binding_for_test(stale_id, 21, None)];
    sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].id.generation, 1);
    assert_eq!(bindings[0].type_index, 22);
    assert!(bindings[0].live_template.is_none());

    // If the new occupant has no dynamic template, the stale visual must vanish
    // instead of occupying the slot or passing the generation-aware draw gate.
    let mut bindings = vec![render_binding_for_test(stale_id, 21, None)];
    view.objects[0].type_index = Some(0x777);
    sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
    assert!(bindings.is_empty());
}

#[test]
fn view_binding_sync_survives_missed_retirement_and_never_transfers_live_templates() {
    let templates = dead_templates_for_test(&[0x10, 22]);

    // A missing intermediate retirement update leaves the old binding dormant;
    // once the recycled occupant arrives, it is replaced rather than blocking
    // the slot through the first-binding lookup.
    let mut view = view_with_single_object(Some(21), 0);
    let original_id = cg_core::ObjectId {
        index: view.objects[0].index,
        generation: 0,
    };
    let mut bindings = vec![render_binding_for_test(original_id, 21, None)];
    view.objects.clear();
    sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
    assert_eq!(bindings.len(), 1);
    view = view_with_single_object(Some(22), 1);
    sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].id.generation, 1);
    assert_eq!(bindings[0].type_index, 22);

    // Retemplate a live binding to a wreck, then reuse the slot at the wreck
    // type. Rekeying that same-type geometry is allowed only after dropping
    // the previous entity's preserved live template.
    let mut view = view_with_single_object(Some(21), 0);
    let mut bindings = vec![render_binding_for_test(original_id, 21, None)];
    sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
    view.objects[0].type_index = Some(0x10);
    sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
    assert_eq!(bindings[0].type_index, 0x10);
    assert!(bindings[0].live_template.is_some());
    view.objects[0].generation = 1;
    view.objects[0].object.generation = 1;
    sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].id.generation, 1);
    assert_eq!(bindings[0].type_index, 0x10);
    assert!(bindings[0].live_template.is_none());

    // If the recycled entity matches only the *preserved* live type, the
    // binding must be retired instead: that nested chain belongs to the old
    // entity and must not become the unrelated occupant's visual.
    let mut view = view_with_single_object(Some(21), 0);
    let mut bindings = vec![render_binding_for_test(original_id, 21, None)];
    sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
    view.objects[0].type_index = Some(0x10);
    sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
    view.objects[0].type_index = Some(21);
    view.objects[0].generation = 1;
    view.objects[0].object.generation = 1;
    sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
    assert!(bindings.is_empty());
}

#[test]
fn view_binding_sync_respawn_cycle_restores_remote_live_visual_twice() {
    let templates = dead_templates_for_test(&[0x10]);
    let mut view = view_with_single_object(None, 0);
    let player_id = cg_core::ObjectId {
        index: view.objects[0].index,
        generation: 0,
    };
    let mut bindings = vec![render_binding_for_test(player_id, u32::MAX, None)];

    for cycle in 0..2 {
        assert_eq!(bindings[0].type_index, u32::MAX, "cycle {cycle} starts live");
        view.objects[0].type_index = Some(0x10);
        sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
        assert_eq!(bindings[0].type_index, 0x10, "cycle {cycle} death retemplates to wreck");
        assert!(bindings[0].live_template.is_some());
        for _ in 0..300 {
            sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
            assert_eq!(bindings.len(), 1);
            assert_eq!(bindings[0].type_index, 0x10);
        }
        view.objects[0].type_index = None;
        sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
        assert_eq!(bindings[0].type_index, u32::MAX, "cycle {cycle} respawn restores live visual");
        assert!(bindings[0].live_template.is_none());
    }
}

#[test]
fn view_binding_sync_local_ownship_wreck_binding_does_not_reclaim_respawn_visual() {
    let templates = dead_templates_for_test(&[0x10]);
    let mut view = view_with_single_object(None, 0);
    view.player = Some(view.objects[0].id());
    let mut bindings = Vec::new();

    // The local live ownship starts with no ordinary binding; only death
    // clones the wreck template onto the slot.
    sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
    assert!(bindings.is_empty());
    view.objects[0].type_index = Some(0x10);
    sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].type_index, 0x10);
    assert_eq!(player_visual_owner(&view), PlayerVisualOwner::ObjectBinding);

    // Respawn restores articulated ownership. The leftover wreck binding fails
    // its type gate and is not retemplated into a competing live visual.
    view.objects[0].type_index = None;
    sync_dynamic_object_render_bindings_view(&view, &mut bindings, &templates);
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].type_index, 0x10);
    assert_eq!(player_visual_owner(&view), PlayerVisualOwner::ArticulatedOwnship);
    assert!(articulated_player_visual_object(&view, true).is_some());
}

fn multiplayer_remote_cpu_frame(efams: bool) -> Option<Vec<u8>> {
    let Some(mut vfs) = regression_asset_vfs() else {
        return None;
    };
    let (mut session, _palette) = crate::mission_setup::build_mission_session_multiplayer(
        &mut vfs,
        "C1M1",
        320,
        200,
        None,
        2,
        0,
        &crate::net_client::LobbyModifiers::default(),
    );
    let remote_id = session
        .sim
        .player_slot_object(1)
        .expect("two-player session has a remote pilot");
    let mut mission_view = MissionView::from_sim(&session.sim);
    mission_view.player_slots[1].efams = efams;
    let remote = mission_view
        .object_by_generation(remote_id)
        .expect("remote pilot exists in the view")
        .object
        .clone();
    session.mp_mission_view = Some(std::rc::Rc::new(mission_view));

    // Yaw zero looks along negative z in the oracle object chain. Put the
    // cockpit camera south of the remote helicopter at its center altitude
    // so this test measures the ordinary CPU object pass rather than the
    // special local-ownship pass.
    session.cam.x = remote.x;
    session.cam.z = remote.z + 100 * 87_381;
    session.cam.alt = remote.alt;
    session.cam.angle = 0;
    session.player_world = (remote.x, remote.alt, remote.z + 100 * 87_381);
    session.view.pitch = 0;
    session.view.roll = 0;

    let mut indexed = vec![0u8; session.frame.width * session.frame.height];
    session.render(&mut indexed);
    Some(indexed)
}

#[test]
fn cpu_object_pass_consumes_remote_player_lane_efams() {
    let Some(without_efams) = multiplayer_remote_cpu_frame(false) else {
        return;
    };
    let with_efams = multiplayer_remote_cpu_frame(true)
        .expect("assets present for the first CPU EFAMS frame but not its repeat");
    let changed = without_efams
        .iter()
        .zip(&with_efams)
        .filter(|(before, after)| before != after)
        .count();
    assert!(
        changed > 20,
        "remote lane EFAMS must visibly alter the CPU object pass; changed={changed}"
    );
}

#[test]
fn gpu_renderer_mode_preserves_scripted_sim_while_overlay_frame_differs() {
    let Some(cpu) =
        mission_scenario_digest_with_renderer("C1M2", 640, 480, 60, true, RendererMode::CpuOriginal)
    else {
        return;
    };
    let Some(gpu) =
        mission_scenario_digest_with_renderer("C1M2", 640, 480, 60, true, RendererMode::Gpu)
    else {
        panic!("assets present for the CPU scripted run but not its GPU-mode repeat");
    };
    assert_eq!(
        cpu.0, gpu.0,
        "GPU presentation mode must not alter the simulation digest"
    );
    assert_ne!(
        cpu.1, gpu.1,
        "interactive GPU mode now skips the duplicated CPU world underlay; its indexed frame is overlay-only"
    );
    assert_eq!(cpu.2, gpu.2, "scripted ordnance behavior must be unchanged");
    assert!(
        cpu.2 > 0,
        "the comparison scenario must exercise live ordnance"
    );
    assert_eq!(
        cpu.3, 0,
        "CPU mode must not expose GPU overlay transparency"
    );
    assert!(
        gpu.3 > 0,
        "GPU mode must expose transparent world pixels for the cockpit/HUD overlay composite"
    );
}

#[test]
fn cpu_enhanced_banked_render_uses_deterministic_overscan_compositing() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let width = 640usize;
    let height = 480usize;
    let roll = 0x1000_0000u32 as i32;
    let mut build = |renderer_mode| {
        let (mut session, _) = build_mission_session_sized(&mut vfs, "C1M1", width, height);
        session.renderer_mode = renderer_mode;
        session.view.roll = roll;
        session
    };
    let mut original = build(RendererMode::CpuOriginal);
    let mut enhanced = build(RendererMode::CpuEnhanced);
    let mut enhanced_repeat = build(RendererMode::CpuEnhanced);

    let mut original_indexed = vec![0u8; width * height];
    original.render(&mut original_indexed);
    let mut enhanced_indexed = vec![0u8; width * height];
    enhanced.render(&mut enhanced_indexed);
    let mut enhanced_repeat_indexed = vec![0u8; width * height];
    enhanced_repeat.render(&mut enhanced_repeat_indexed);

    assert_eq!(
        (original.enhanced_roll_frame.width, original.enhanced_roll_frame.height),
        (1, 1),
        "CPU Original must never allocate or populate the enhanced overscan frame"
    );
    assert!(
        enhanced.enhanced_roll_frame.width > width && enhanced.enhanced_roll_frame.height > height,
        "banked CPU Enhanced rendering must use an overscanned unrolled source frame; source={}x{} output={width}x{height}",
        enhanced.enhanced_roll_frame.width,
        enhanced.enhanced_roll_frame.height
    );
    let _ = session_frame_digest(&original, &original_indexed);
    assert_eq!(
        session_frame_digest(&enhanced, &enhanced_indexed),
        session_frame_digest(&enhanced_repeat, &enhanced_repeat_indexed),
        "fresh identical CPU Enhanced sessions must composite identical banked frames"
    );
    let finite_depth = enhanced
        .frame
        .depth
        .iter()
        .filter(|depth| **depth != u32::MAX)
        .count();
    assert!(
        finite_depth > width * height / 10,
        "the compositor must carry substantial world depth into the output frame; finite_depth={finite_depth}"
    );
}

#[test]
fn gpu_direct_target_box_uses_live_position_without_changing_cpu_or_memory_semantics() {
    let cached = (10, 20, 30);
    let live = (110, 120, 130);
    assert_eq!(
        hud_target_position_for_renderer(RendererMode::Gpu, false, cached, live),
        live,
        "GPU direct-lock presentation tracks the same live object position as the GPU world"
    );
    assert_eq!(
        hud_target_position_for_renderer(RendererMode::CpuOriginal, false, cached, live),
        cached,
        "CPU rendering preserves the oracle owner-target cache"
    );
    assert_eq!(
        hud_target_position_for_renderer(RendererMode::Gpu, true, cached, live),
        cached,
        "TM-HOLD keeps last-known memory positions in GPU mode as well"
    );
}

#[test]
fn gpu_rotor_instrument_black_background_is_opaque_overlay() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let width = 640usize;
    let height = 480usize;
    let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M1", width, height);
    session.renderer_mode = RendererMode::Gpu;
    session
        .camera_system
        .select_mode(crate::camera::MODE_FORWARD_COCKPIT);
    session.advance(&empty_input());
    assert_ne!(
        session.rotor_instrument_ticks, 0,
        "mission startup must select the rotor instrument page for this regression"
    );
    let mut indexed = vec![0u8; width * height];
    session.render(&mut indexed);
    let mut rect = mfd::cockpit_viewport_rects(width as i32, height as i32).left_panel;
    rect.y += mfd::forward_panel_slide(session.panel_pitch_smoothed, height as i32);
    let mut substituted_black = 0usize;
    let mut transparent_pixels = 0usize;
    for y in (rect.y + 4)..(rect.y + rect.h - 4) {
        for x in (rect.x + 4)..(rect.x + rect.w - 4) {
            if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
                continue;
            }
            let flat_index = y as usize * width + x as usize;
            if indexed[flat_index] == session.gpu_black_index {
                substituted_black += 1;
            }
            if session.gpu_overlay_transparent(x as usize, y as usize, indexed[flat_index]) {
                transparent_pixels += 1;
            }
        }
    }
    assert!(
        substituted_black > 100,
        "the rotor instrument's oracle black page fill must be remapped to opaque near-black, got {substituted_black}"
    );
    assert_eq!(
        transparent_pixels, 0,
        "no part of the rotor instrument page may expose the GPU world through its black background"
    );
}

#[test]
fn gpu_tads_scene_uses_target_camera_geometry() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M2", 640, 480);
    let input = empty_input();
    for _ in 0..10 {
        session.advance(&input);
    }
    let player_id = session.sim.player.expect("C1M2 player object");
    let Some(target_id) = session
        .object_models
        .iter()
        .filter(|binding| binding.id != player_id)
        .filter_map(|binding| {
            session
                .sim
                .objects
                .get(binding.id)
                .filter(|object| object.alive)
                .map(|_| binding.id)
        })
        .next()
    else {
        panic!("C1M2 must expose a live target object for TADS extraction");
    };
    session.gpu_tads_viewport = Some((48, 300, 96, 64));
    let Some(scene) = session.extract_gpu_tads_scene(target_id) else {
        panic!("live target must produce a GPU TADS scene");
    };
    let player = session.sim.objects.get(player_id).expect("player object");
    let target = session.sim.objects.get(target_id).expect("target object");
    let expected = mfd::tads_camera(
        target.x,
        target.z,
        target.alt,
        session.target_vertical_center(target_id),
        session.target_radius_world(target_id),
        player.x,
        player.z,
        player.alt,
    );
    assert_eq!(scene.camera_x, expected.x);
    assert_eq!(scene.camera_z, expected.z);
    assert_eq!(scene.camera_alt, expected.alt);
    assert_eq!(scene.yaw, expected.yaw);
    assert_eq!(scene.pitch, expected.pitch as u32);
    assert_eq!(scene.roll, 0);
    assert!(
        !scene.objects.is_empty(),
        "target-camera extraction must retain visible mission polygon objects"
    );
}

#[test]
fn gpu_scene_extracts_visible_mission_polygon_objects_and_enhanced_distance() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M2", 640, 480);
    let input = empty_input();
    for _ in 0..10 {
        session.advance(&input);
    }
    let stock_scene = session.extract_gpu_scene();
    let triangle_count: usize = stock_scene
        .objects
        .iter()
        .map(|part| part.model.triangles.len())
        .sum();
    let mut model_ids: Vec<usize> = stock_scene
        .objects
        .iter()
        .map(|part| std::rc::Rc::as_ptr(&part.model) as usize)
        .collect();
    model_ids.sort_unstable();
    model_ids.dedup();
    let mut names: Vec<String> = stock_scene
        .objects
        .iter()
        .map(|part| part.model.name.clone())
        .collect();
    names.sort();
    names.dedup();
    eprintln!(
        "gpu-scene C1M2: parts={} models={} triangles={} names={}",
        stock_scene.objects.len(),
        model_ids.len(),
        triangle_count,
        names.iter().take(16).cloned().collect::<Vec<_>>().join(",")
    );
    assert!(
        stock_scene.objects.len() >= 8,
        "mission scene extraction should expose multiple visible object parts"
    );
    assert!(
        model_ids.len() >= 2,
        "mission scene extraction should include more than one object model family"
    );
    assert!(
        triangle_count > 0,
        "extracted object parts must carry polygon triangles"
    );

    session.terrain_distance_level = 9;
    let enhanced_scene = session.extract_gpu_scene();
    assert!(
        (enhanced_scene.max_distance_cells / stock_scene.max_distance_cells - 15.0).abs() < 0.001,
        "the top Terrain Distance level must extend the GPU terrain far range by 15x"
    );
    assert!(
        enhanced_scene.terrain_detail_cutoff_cells > stock_scene.terrain_detail_cutoff_cells,
        "enhanced terrain distance must also extend GPU fine-detail reach"
    );
    assert_eq!(
        enhanced_scene.terrain_detail_cutoff_cells, enhanced_scene.terrain_detail_mip0_cells,
        "GPU fine detail follows the extended mip-zero crossing rather than the software renderer's stock-distance optimization cap"
    );
}

fn header_only_model(header_dwords: [i32; 7]) -> cg_asset::three_do::Model {
    cg_asset::three_do::Model {
        name: String::new(),
        header_dwords,
        faces: Vec::new(),
        vertices: Vec::new(),
        triangles: Vec::new(),
        normals: Vec::new(),
        attachments: Vec::new(),
    }
}

#[test]
fn c1m4_moon_billboard_loads_and_renders_in_preterrain_pass() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    if !archive.exists() {
        eprintln!("skipping: {} not present", archive.display());
        return;
    }
    let mut vfs = build_vfs(archive.to_str().unwrap());
    let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M4", 640, 400);
    let object = session
        .celestial_object
        .as_ref()
        .expect("C1M4 mission header binds a moon/sun object");
    assert!(
        object.name.to_ascii_uppercase().contains("MOON"),
        "C1M4 night mission uses the moon billboard model, got {}",
        object.name
    );
    assert!(
        object.vertices.len() >= 4 && !object.triangles.is_empty(),
        "oracle celestial plot overwrites the model's first four vertices"
    );

    // DAT_00424280 is 0xc0000000. The byte-decoded bearing cull is
    // centered one half-turn behind that vector, so yaw 0x40000000 puts
    // the moon at the horizontal center for this integration capture.
    let player_id = session.sim.player.expect("player spawned");
    session.sim.objects.get_mut(player_id).unwrap().yaw = 0x4000_0000;
    let input = InputState {
        pressed: Vec::new(),
        events: Vec::new(),
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    session.advance(&input);
    // Pitch the validation pose so the high C1M4 moon is fully inside
    // the forward cockpit aperture rather than clipped by the top edge.
    session.view.pitch = 0x1000_0000;
    let mut with_moon = vec![0u8; 640 * 400];
    session.render(&mut with_moon);
    session.celestial_object = None;
    let mut without_moon = vec![0u8; 640 * 400];
    session.render(&mut without_moon);
    assert_ne!(
        with_moon, without_moon,
        "the mission-bound celestial object changes the pre-terrain sky image"
    );

}

#[test]
fn inset_ordnance_pass_draws_bullet_and_impact_effect_objects() {
    // Oracle inset scene rendering is the normal object-table scene
    // compositor, not a vehicle-only target mesh. This regression pins
    // the two object families the player expects in the left MFD while
    // firing: the cannon projectile and the DirtHit impact flipbook.
    const WIDTH: usize = 64;
    const HEIGHT: usize = 48;
    const ZOOM: u32 = cg_mission::oracle_angle_degrees(40);
    let (kx, ky) =
        cg_render::poly::projection_coefficients_zoom(WIDTH as i64, HEIGHT as i64, ZOOM, 0);
    let depth_scale =
        cg_render::object_depth_scale_normalized(WIDTH as i64, HEIGHT as i64, ZOOM, 0, 0);
    let poly_camera = cg_render::poly::PolyCamera {
        x: 0,
        y: 0,
        z: 0,
        yaw: 0,
        object_lighting: None,
        kx,
        ky,
        center_x8: WIDTH as i64 * 128,
        center_y8: HEIGHT as i64 * 128,
        shear_pivot_y8: HEIGHT as i64 * 128,
        depth_scale,
        pitch_roll_cos: 1 << 30,
        roll_shear_a: 0,
        roll_shear_b: 0,
    };
    let ordnance_projection =
        cg_render::effects::OrdnanceProjection::from_poly_camera(&poly_camera);

    let effect_model = cg_asset::three_do::Model {
        name: "sparks-test".to_string(),
        header_dwords: [0; 7],
        faces: vec![cg_asset::three_do::Face {
            texture: "test".to_string(),
            tex_wlog2: 1,
            tex_hlog2: 1,
            transparency_key: 0,
            rgb: [91, 91, 91],
            specular_enable: 0,
            specular_cache_index: 0,
            flags: 0,
            flat_color: 91,
            texture_pixels: Some(vec![91; 4]),
            texture_width: 2,
            texture_height: 2,
            anim_frames: 1,
            anim_register: 1,
        }],
        vertices: vec![
            cg_asset::three_do::Vertex {
                x: -1_000_000,
                y: 0,
                z: -1_000_000,
                u: 0,
                v: 0,
            },
            cg_asset::three_do::Vertex {
                x: 1_000_000,
                y: 0,
                z: -1_000_000,
                u: 65_535,
                v: 0,
            },
            cg_asset::three_do::Vertex {
                x: 1_000_000,
                y: 0,
                z: 1_000_000,
                u: 65_535,
                v: 65_535,
            },
            cg_asset::three_do::Vertex {
                x: -1_000_000,
                y: 0,
                z: 1_000_000,
                u: 0,
                v: 65_535,
            },
        ],
        triangles: vec![
            cg_asset::three_do::Triangle {
                flags: 0,
                face: 0,
                verts: [0, 1, 2],
                normals: [0, 0, 0],
            },
            cg_asset::three_do::Triangle {
                flags: 0,
                face: 0,
                verts: [0, 2, 3],
                normals: [0, 0, 0],
            },
        ],
        normals: vec![[0, 0, 0]],
        attachments: Vec::new(),
    };
    let assets = OrdnanceVisualAssets {
        rocket_h: None,
        rocket_l: None,
        bullet: None,
        trail: None,
        flare: None,
        dirtboom: None,
        dust: Some(&effect_model),
        flames: Some(&effect_model),
        deb01: Some(&effect_model),
        emb01: None,
        airboom: None,
        wetu: None,
        nuke2: None,
        sparks: Some(&effect_model),
        smoke: Some(&effect_model),
    };
    let distance = 100 * 87_381i64;
    let objects = [
        OrdnanceVisualObject {
            object_index: 20,
            behavior: cg_core::object::Behavior::Bullet,
            flags: 0,
            x: 25 * 87_381,
            y: 0,
            z: -distance,
            vx: 0,
            vy: 0,
            vz: 0,
            age: 0,
            yaw: 0,
            pitch: 0,
            roll: 0,
            damage: 0,
            blast_radius: 0,
            effect_role: 0,
            effect_frame: 0,
        },
        OrdnanceVisualObject {
            object_index: 21,
            behavior: cg_core::object::Behavior::Effect,
            flags: cg_core::weapons::EffectKind::DirtHit.to_object_flags(),
            x: 0,
            y: 0,
            z: -distance,
            vx: 0,
            vy: 0,
            vz: 0,
            age: 0,
            yaw: 0,
            pitch: 0,
            roll: 0,
            damage: 0,
            blast_radius: 0,
            effect_role: 0,
            effect_frame: 0,
        },
    ];
    let mut frame = Frame::new(WIDTH, HEIGHT);
    draw_ordnance_visual_objects(
        &mut frame,
        &poly_camera,
        &ordnance_projection,
        &objects,
        &assets,
        cg_render::effects::OrdnanceColors {
            tracer: 77,
            smoke: 1,
            fire_core: 2,
            fire_mid: 3,
            fire_smoke: 4,
            flare: 5,
        },
        1,
        0x800,
        0xfc0c,
        ObjectRangeScale::STOCK,
        None,
    );
    assert!(
        frame.pixels.iter().any(|&pixel| pixel == 77),
        "cannon tracer dot is visible in the inset object pass"
    );
    assert!(
        frame.pixels.iter().any(|&pixel| pixel == 91),
        "DirtHit impact flipbook is visible in the inset object pass"
    );

    for (behavior, flags, effect_role, blast_radius, damage, label) in [
        (
            cg_core::object::Behavior::Debris,
            1,
            0,
            0,
            0,
            "debris polygon",
        ),
        (
            cg_core::object::Behavior::Effect,
            1,
            cg_core::sim::EFFECT_ROLE_FIRE,
            0x15555,
            0,
            "FIRE flipbook",
        ),
        (
            cg_core::object::Behavior::Effect,
            cg_core::weapons::EffectKind::Smoke.to_object_flags(),
            cg_core::sim::EFFECT_ROLE_SMOKE_CHILD,
            0x15555,
            0,
            "smoke-child flipbook",
        ),
        (
            cg_core::object::Behavior::Effect,
            cg_core::weapons::EffectKind::DustBoom.to_object_flags(),
            0,
            0,
            0,
            "DUSTBOOM flipbook",
        ),
    ] {
        let mut effect_frame = Frame::new(WIDTH, HEIGHT);
        let object = OrdnanceVisualObject {
            object_index: 22,
            behavior,
            flags,
            x: 0,
            y: 0,
            z: -distance,
            vx: 0,
            vy: 0,
            vz: 0,
            age: 0,
            yaw: 0,
            pitch: 0,
            roll: 0,
            damage,
            blast_radius,
            effect_role,
            effect_frame: 0,
        };
        draw_ordnance_visual_objects(
            &mut effect_frame,
            &poly_camera,
            &ordnance_projection,
            &[object],
            &assets,
            cg_render::effects::OrdnanceColors {
                tracer: 77,
                smoke: 1,
                fire_core: 2,
                fire_mid: 3,
                fire_smoke: 4,
                flare: 5,
            },
            1,
            0x800,
            0xfc0c,
            ObjectRangeScale::STOCK,
            None,
        );
        assert!(
            effect_frame.pixels.iter().any(|&pixel| pixel == 91),
            "{label} is visible in the inset object pass"
        );
    }

    // Residue-honest FIRE/smoke-child constructors leave the velocity lanes
    // to the prior slot occupant. The visual contract therefore carries only
    // the resolved role and DAT_00492d80 frame side lanes; treating vx as the
    // frame either drops the object or freezes the first explosion-like frame
    // for the whole plume lifetime.
    for effect_role in [
        cg_core::sim::EFFECT_ROLE_FIRE,
        cg_core::sim::EFFECT_ROLE_SMOKE_CHILD,
    ] {
        let mut residue_frame = Frame::new(WIDTH, HEIGHT);
        let object = OrdnanceVisualObject {
            object_index: 23,
            behavior: cg_core::object::Behavior::Effect,
            flags: cg_core::weapons::EffectKind::Smoke.to_object_flags(),
            x: 0,
            y: 0,
            z: -distance,
            vx: 0x4000_0000,
            vy: 0,
            vz: 0,
            age: 0,
            yaw: 0,
            pitch: 0,
            roll: 0,
            damage: 0,
            blast_radius: 0x15555,
            effect_role,
            effect_frame: 0,
        };
        draw_ordnance_visual_objects(
            &mut residue_frame,
            &poly_camera,
            &ordnance_projection,
            &[object],
            &assets,
            cg_render::effects::OrdnanceColors {
                tracer: 77,
                smoke: 1,
                fire_core: 2,
                fire_mid: 3,
                fire_smoke: 4,
                flare: 5,
            },
            1,
            0x800,
            0xfc0c,
            ObjectRangeScale::STOCK,
            None,
        );
        assert!(
            residue_frame.pixels.iter().any(|&pixel| pixel == 91),
            "effect role {effect_role} remains visible despite velocity residue"
        );
    }
}

#[test]
fn destruction_effect_objects_render_with_extracted_oracle_assets() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M2", 640, 480);
    session.advance(&empty_input());
    for (model, label) in [
        (session.ordnance_assets.flames.as_ref(), "flames.3do"),
        (session.ordnance_assets.smoke.as_ref(), "smoke.3do"),
        (session.ordnance_assets.deb01.as_ref(), "deb01.3do"),
        (session.ordnance_assets.emb01.as_ref(), "emb01.3do"),
        (session.ordnance_assets.dust.as_ref(), "dust.3do"),
    ] {
        let model = model.unwrap_or_else(|| panic!("{label} must load"));
        assert!(
            model.faces.iter().any(|face| face.texture_pixels.is_some()),
            "{label} must carry palette-resolved flipbook/fragment textures"
        );
    }

    let width = session.frame.width;
    let height = session.frame.height;
    let mut before = vec![0u8; width * height];
    session.render(&mut before);

    let yaw = session.cam.angle;
    let distance = 80 * 87_381i64;
    let lateral = 18 * 87_381i64;
    let sin = cg_render::voxel_sin(yaw);
    let cos = cg_render::voxel_cos(yaw);
    let forward_x = (-sin * distance) >> 30;
    let forward_z = (-cos * distance) >> 30;
    let right_x = (cos * lateral) >> 30;
    let right_z = (-sin * lateral) >> 30;
    let center_x = session.player_world.0 + forward_x;
    let center_z = session.player_world.2 + forward_z;
    // Put the synthetic burst above the cockpit aperture bottom. This is
    // a renderer validation scene, not a terrain-contact placement test.
    let center_alt = session.player_world.1 + 12 * 87_381;
    let visual_object = |behavior, x, z, alt| cg_core::object::Object {
        generation: 0,
        alive: true,
        behavior,
        unit: None,
        x,
        z,
        alt,
        flags: 1,
        damage: 0,
        hull: 1,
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
    };

    let mut debris = visual_object(
        cg_core::object::Behavior::Debris,
        center_x,
        center_z,
        center_alt,
    );
    debris.flags = 0x05;
    // Variant bit 1 plus a deliberately large constructor scale so the
    // fragment is unambiguous in the regression capture.
    debris.damage = 1 | ((0x30000i64) << 1);
    debris.hull = 3;
    debris.blast_radius = 0xaaaa8;
    session.sim.objects.spawn(debris);

    let mut fire = visual_object(
        cg_core::object::Behavior::Effect,
        center_x - right_x,
        center_z - right_z,
        center_alt,
    );
    fire.rotor = cg_core::sim::EFFECT_ROLE_FIRE;
    fire.blast_radius = 0x15555;
    session.sim.objects.spawn(fire);

    let mut smoke = visual_object(
        cg_core::object::Behavior::Effect,
        center_x + right_x,
        center_z + right_z,
        center_alt,
    );
    smoke.flags = cg_core::weapons::EffectKind::Smoke.to_object_flags();
    smoke.rotor = cg_core::sim::EFFECT_ROLE_SMOKE_CHILD;
    smoke.blast_radius = 0x155550;
    session.sim.objects.spawn(smoke);

    let mut after = vec![0u8; width * height];
    session.render(&mut after);
    let changed = before
        .iter()
        .zip(&after)
        .filter(|(before_pixel, after_pixel)| before_pixel != after_pixel)
        .count();
    assert!(
            changed > 100,
            "debris, FIRE, and smoke-child oracle assets must visibly alter the pilot object pass (changed={changed})"
        );
}

#[test]
fn type_collision_profile_matches_oil_pump_and_tower_header_vectors() {
    // Header dwords extracted from RESOURCE.PFF pumpb_h.3do/oiltr_h.3do.
    let pump = type_collision_profile(&header_only_model([
        0x198501, -0x9380, 0x174080, -0x147e42, 0x14511d, -0xd97c6, 0xcbb6e,
    ]));
    assert_eq!(pump.horizontal_radius, 0x1b52fb);
    assert_eq!(pump.coarse_radius, 0x1eaccf);
    assert_eq!(pump.lower_extent, -0xc4ab);
    assert_eq!(pump.upper_extent, 0x1f00a2);

    let tower = type_collision_profile(&header_only_model([
        0x149d589, -0x6dedc, 0x149d564, -0x1d7361, 0x1c44a2, -0x1d6b40, 0x1c8388,
    ]));
    assert_eq!(tower.horizontal_radius, 0x274477);
    assert_eq!(tower.coarse_radius, 0xef85b5);
    assert_eq!(tower.lower_extent, -0x92924);
    assert_eq!(tower.upper_extent, 0x1b7c6c2);
    // TADS camera anchor type+0x94 is `(upper+lower) sar 1`; for the
    // oil/guard tower family this is 0xd74ecf world units above the
    // object origin, not the ground-level origin itself.
    assert_eq!((tower.upper_extent + tower.lower_extent) >> 1, 0xd74ecf);
}

fn slot_at_scaled_depth(scaled_depth: u32, radius: i64, cutoffs: [Option<i32>; 2]) -> usize {
    // high32(depth * 0x800) increments once per 2^21 world units.
    let depth_plus_radius = scaled_depth as i64 * 0x20_0000;
    // The oracle cosine table tops at 0x7fffffff rather than 2^31, so
    // exact forward depth can be one integer unit below the ideal. Add
    // that table-resolution residue; it is far below one LOD quantum.
    let forward = depth_plus_radius - radius + 2;
    visibility_plot_slot(0, -forward, 0, 0, radius, cutoffs)
        .expect("center-view test object must be visible")
        .slot
}

#[test]
fn object_lod_depth_scale_matches_zoom_and_interleave_byte_chain() {
    // Full-width stock viewport: ratio (W/2+W)/W = 1, c9=4, c8=1.
    assert_eq!(object_lod_depth_scale(0x4000_0000, 640, 640), 0x800);
    // Zooming in lowers DAT_00429882. At the 0x2aaaaa80 clamp the same
    // cockpit interleave gives (0x2a << 5), so one cutoff unit spans
    // roughly 1.52 times more world depth and high/medium plots persist
    // farther instead of collapsing early.
    assert_eq!(object_lod_depth_scale(0x2aaa_aa80, 640, 640), 0x540);
    // A 64-pixel TADS inset in a 640-wide backing frame clamps the ratio
    // term at 3, making c9=6. Its 0x1c71c700 scalar yields (0x1c << 7).
    assert_eq!(object_lod_depth_scale(0x1c71_c700, 640, 64), 0xe00);
}

#[test]
fn object_view_plane_scale_matches_x87_reciprocal_chain() {
    // Byte-calculated x87/FISTP vectors at zero roll. Stock zoom is
    // slightly below unity in q16 terms; zooming in increases the scale,
    // narrowing the accepted lateral plane exactly like the oracle.
    assert_eq!(object_view_plane_scale(0x4000_0000, 0), 0xfc0c);
    assert_eq!(object_view_plane_scale(0x2aaa_aa80, 0), 0x1afb4);
    assert_eq!(object_view_plane_scale(0x1c71_c700, 0), 0x2a264);
}

#[test]
fn zoomed_object_plots_persist_farther_in_world_units() {
    // HAVOC/WEREWOLF cutoffs 15/35. At the stock 0x800 scale the first
    // boundary is 15·2^21 world units of depth+radius. The zoom clamp's
    // 0x540 scale makes that same world depth only scaled depth 9, so the
    // high-detail assembly persists rather than collapsing early.
    let radius = 0x2f_ca_6b;
    let cutoffs = [Some(15), Some(35)];
    let slot_at_plus_depth = |plus_depth: i64, scale: u64| {
        let forward = plus_depth - radius + 2;
        visibility_plot_slot_scaled(
            0,
            -forward,
            0,
            0,
            radius,
            cutoffs,
            scale,
            0xfc0c,
            ObjectRangeScale::STOCK,
        )
        .expect("center-view helicopter visible")
        .slot
    };
    let first_stock_boundary = 15i64 << 21;
    assert_eq!(slot_at_plus_depth(first_stock_boundary, 0x800), 1);
    assert_eq!(slot_at_plus_depth(first_stock_boundary, 0x540), 0);
    let second_stock_boundary = 35i64 << 21;
    assert_eq!(slot_at_plus_depth(second_stock_boundary, 0x800), 2);
    assert_eq!(slot_at_plus_depth(second_stock_boundary, 0x540), 1);
}

#[test]
fn tracer_visibility_boundaries_use_bull_radius_and_oracle_slots() {
    // Straight ahead at yaw zero. TRACER.AI cutoffs 4/12 compare
    // against high32((forward_depth + 0xaaaa8) * 0x800), moving the
    // centre-depth transitions to the byte-exact 88/280-foot positions.
    let radius = cg_render::effects::TRACER_VISIBILITY_RADIUS as i64;
    let cutoffs = [Some(4), Some(12)];
    let slot_at = |forward_feet: i64| {
        visibility_plot_slot(0, -(forward_feet * 87_381), 0, 0, radius, cutoffs)
            .map(|visibility| visibility.slot)
    };
    assert_eq!(slot_at(87), Some(0), "1PRT polygon bolt below 88 feet");
    assert_eq!(
        slot_at(89),
        Some(1),
        "NDOT cross above the 88-foot boundary"
    );
    assert_eq!(
        slot_at(279),
        Some(1),
        "NDOT persists below the 280-foot boundary"
    );
    assert_eq!(slot_at(281), Some(2), "FDOT single pixel beyond 280 feet");
}

#[test]
fn oak4_tree_lod_boundaries_use_unsigned_oracle_depth_scale() {
    // OAK4 type-record radius vector and .AI plot cutoffs
    // `tre5,0,55` / `1prt,6,999999` / `tre5,0`.
    let oak4_radius = 0x2f_d6ea;
    let cutoffs = [Some(55), Some(999999)];
    assert_eq!(slot_at_scaled_depth(54, oak4_radius, cutoffs), 0);
    assert_eq!(slot_at_scaled_depth(55, oak4_radius, cutoffs), 1);
    // The 999999 medium cutoff is intentionally unreachable in ordinary
    // signed-dword object space; OAK4 remains on the low 1PRT assembly.
    assert_eq!(slot_at_scaled_depth(100, oak4_radius, cutoffs), 1);
}

#[test]
fn humvee_vehicle_lod_boundaries_switch_through_all_three_slots() {
    // HUMVEE `tire,0,5` / `1prt,3,25` / `1prt,4`; radius derived from
    // RESOURCE.PFF hua_h1.3do's header extents through the byte-exact
    // type binder formula.
    let humvee_radius = 0xb_af_bb;
    let cutoffs = [Some(5), Some(25)];
    assert_eq!(slot_at_scaled_depth(4, humvee_radius, cutoffs), 0);
    assert_eq!(slot_at_scaled_depth(5, humvee_radius, cutoffs), 1);
    assert_eq!(slot_at_scaled_depth(24, humvee_radius, cutoffs), 1);
    assert_eq!(slot_at_scaled_depth(25, humvee_radius, cutoffs), 2);
}

#[test]
fn havoc_and_werewolf_lod_boundaries_match_oracle_depth_scale() {
    // HAVOC `helo,0,15` / `helo,5,35` / `1prt,10` and WEREWOLF
    // `wolf,0,15` / `wolf,5,35` / `1prt,10`; type-record coarse radii
    // from haa_bod.3do and wwah_bod.3do. With DAT_0042988a = 0x800 each
    // cutoff unit is 2^21 world units (four terrain cells), so the
    // medium helicopter assembly persists out to 140 cells before the
    // low 1PRT slot appears.
    let cutoffs = [Some(15), Some(35)];
    for radius in [0x2f_ca_6b, 0x28_5f_ef] {
        assert_eq!(slot_at_scaled_depth(14, radius, cutoffs), 0);
        assert_eq!(slot_at_scaled_depth(15, radius, cutoffs), 1);
        assert_eq!(slot_at_scaled_depth(34, radius, cutoffs), 1);
        assert_eq!(slot_at_scaled_depth(35, radius, cutoffs), 2);
    }
}

#[test]
fn structure_visibility_uses_vertical_excess_only_above_radius() {
    // PUMPB_H byte-vector radius. A structure whose vertical centre is
    // inside its radius never fails the vertical test, even at zero
    // forward depth; once outside the radius the oracle quarters only
    // the excess and compares it with depth plus radius.
    let pump_radius = 0x1e_ac_cf;
    // PUMP `pump,0,5` / `pump,5,15` / `pump,10`.
    let cutoffs = [Some(5), Some(15)];
    assert_eq!(slot_at_scaled_depth(4, pump_radius, cutoffs), 0);
    assert_eq!(slot_at_scaled_depth(5, pump_radius, cutoffs), 1);
    assert_eq!(slot_at_scaled_depth(14, pump_radius, cutoffs), 1);
    assert_eq!(slot_at_scaled_depth(15, pump_radius, cutoffs), 2);
    let forward = 4i64 << 19;
    assert!(
        visibility_plot_slot(0, -forward, pump_radius as i32, 0, pump_radius, cutoffs).is_some()
    );
    let level_visibility = visibility_plot_slot(0, -forward, 0, 0, pump_radius, cutoffs)
        .expect("level center-view structure visible");
    let quartered_limit = 4 * level_visibility.depth_plus_radius as i64;
    assert!(visibility_plot_slot(
        0,
        -forward,
        (pump_radius + quartered_limit) as i32,
        0,
        pump_radius,
        cutoffs
    )
    .is_some());
    assert!(visibility_plot_slot(
        0,
        -forward,
        (pump_radius + quartered_limit + 4) as i32,
        0,
        pump_radius,
        cutoffs
    )
    .is_none());
}

#[test]
fn object_distance_levels_extend_lod_and_cull_boundaries() {
    // HAVOC/WEREWOLF cutoffs 15/35 at the stock 0x800 DAT_0042988a scale:
    // high-detail holds to scaled depth 15 (60 cells of depth+radius)
    // and medium to 35 (140 cells). A range scale attenuates the
    // effective scale inside `visibility_plot_slot_scaled`, so the same
    // world depths select the same slots at a proportionally smaller
    // scaled value - the transitions move outward by the level factor.
    let radius = 0x2f_ca_6b;
    let cutoffs = [Some(15), Some(35)];
    let slot_at = |plus_depth_cells: i64, level: u8| {
        let forward = (plus_depth_cells << 19) - radius + 2;
        visibility_plot_slot_scaled(
            0,
            -forward,
            0,
            0,
            radius,
            cutoffs,
            0x800,
            0xfc0c,
            ObjectRangeScale::for_level(level),
        )
        .map(|visibility| visibility.slot)
    };
    // Stock boundaries: slot 1 at 60 cells, slot 2 at 140 cells.
    assert_eq!(slot_at(59, 0), Some(0));
    assert_eq!(slot_at(60, 0), Some(1));
    assert_eq!(slot_at(139, 0), Some(1));
    assert_eq!(slot_at(140, 0), Some(2));
    // Level 3 (2x): identical world depths select one slot lower; the
    // boundaries land at 120 and 280 cells.
    assert_eq!(slot_at(60, 3), Some(0));
    assert_eq!(slot_at(119, 3), Some(0));
    assert_eq!(slot_at(120, 3), Some(1));
    assert_eq!(slot_at(279, 3), Some(1));
    assert_eq!(slot_at(280, 3), Some(2));
    // Level 1 (1.25x) lands between: depth 100 is past the stock 60-cell
    // boundary but short of the 2x 120-cell one, so it keeps slot 1.
    assert_eq!(slot_at(100, 1), Some(1));
    assert_eq!(slot_at(100, 3), Some(0));
    assert_eq!(slot_at(400, 7), Some(0));
    assert_eq!(slot_at(500, 8), Some(0));
    assert_eq!(slot_at(500, 6), Some(1));

    // The cull window `radius * 0x50` (~476 cells for this radius) scales
    // with the level: a centered object at 500 cells is rejected at
    // stock, admitted at 1.25x (~594 cells), and well inside at 2x.
    let forward_500 = 500i64 << 19;
    let visible_at_500 = |level: u8| {
        visibility_plot_slot_scaled(
            0,
            -forward_500,
            0,
            0,
            radius,
            cutoffs,
            0x800,
            0xfc0c,
            ObjectRangeScale::for_level(level),
        )
        .is_some()
    };
    assert!(
        !visible_at_500(0),
        "stock cull window rejects a centered object at 500 cells"
    );
    assert!(
        visible_at_500(1),
        "1.25x cull window admits the same object at 500 cells"
    );
    assert!(
        visible_at_500(3),
        "2x cull window admits the same object at 500 cells"
    );
}

#[test]
fn render_distance_presets_are_presentation_only() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M1", 640, 480);
    // The shipped comanche.cfg keeps both render-distance channels off.
    assert_eq!(
        session.terrain_distance_level, 0,
        "stock config must leave the terrain preset off"
    );
    assert_eq!(
        session.object_distance_level, 0,
        "stock config must leave the object preset off"
    );
    let input = empty_input();
    for _ in 0..30 {
        session.advance(&input);
    }
    let mut indexed = vec![0u8; 640 * 480];
    session.render(&mut indexed);
    let stock = session_frame_digest(&session, &indexed);
    let sim_before = session.sim.digest();

    // Every non-stock channel combination must change the visible
    // framebuffer while leaving the simulation digest untouched, and
    // returning both channels to 0 must restore the stock frame
    // byte-exactly.
    for (terrain_level, object_level) in [(3u8, 0u8), (0, 3), (3, 3), (4, 2)] {
        session.terrain_distance_level = terrain_level;
        session.object_distance_level = object_level;
        session.render(&mut indexed);
        let enhanced = session_frame_digest(&session, &indexed);
        let timing = session.last_render_timing;
        eprintln!(
                "render-distance terrain={terrain_level} objects={object_level} 640x480: total {:.2}ms (terrain {:.2} objects {:.2})",
                timing.total.as_secs_f64() * 1e3,
                timing.terrain.as_secs_f64() * 1e3,
                timing.objects.as_secs_f64() * 1e3,
            );
        assert_ne!(
            stock.pixels_fnv1a32, enhanced.pixels_fnv1a32,
            "terrain={terrain_level} objects={object_level} must change the visible framebuffer"
        );
        assert_eq!(
            sim_before,
            session.sim.digest(),
            "the render presets must never touch simulation state"
        );
    }

    // Toggling both channels back restores the byte-exact stock frame.
    session.terrain_distance_level = 0;
    session.object_distance_level = 0;
    session.render(&mut indexed);
    let restored = session_frame_digest(&session, &indexed);
    assert_eq!(
        stock.pixels_fnv1a32, restored.pixels_fnv1a32,
        "disabling the presets must reproduce the stock framebuffer"
    );
}

#[test]
fn mission_overlay_centered_text_renders_hud8_apostrophe() {
    let archive = Path::new("../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut pff_archive = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
    let bytes = pff_archive
        .extract("HUD8.FNT")
        .unwrap()
        .expect("HUD8.FNT in RESOURCE.PFF");
    let font = cg_asset::parse_fnt(&bytes).unwrap();
    let mut frame = Frame::new(96, 32);
    let baseline = 16;
    draw_fnt_centered(&mut frame, &font, "let's", baseline, 42);

    let total_width = measure_text(&font, 0, 0, "let's").max_x;
    let text_x = (frame.width as i32 - total_width) / 2;
    let apostrophe_x = text_x + measure_text(&font, 0, 0, "let").x;
    let cell_top = baseline - i32::from(font.baseline_offset);
    let bitmap_top = cell_top + 1; // HUD8 apostrophe y_offset, byte-verified.
    let stride = frame.width;
    assert_eq!(
        frame.pixels[bitmap_top as usize * stride + apostrophe_x as usize + 1],
        42
    );
    assert_eq!(
        frame.pixels[(bitmap_top + 1) as usize * stride + apostrophe_x as usize],
        42
    );
}

#[test]
fn object_pitch_displacement_uses_byte_decoded_integer_chain() {
    let pitch = 0x071c_71c7; // approximately 10 degrees
    assert_eq!(
        cg_render::camera::object_pitch_displacement8(640, 480, 0x4000_0000, 0, 0, pitch),
        14443,
    );
}

#[test]
fn cmah_bl2_hicolor_texture_ingests_as_shade_rows() {
    let archive = Path::new("../../game/install/Cgold.pff");
    if !archive.exists() {
        return;
    }
    let mut vfs = build_vfs(archive.to_str().unwrap());
    let palette_raw = vfs
        .extract("MP01_PAL.PCX")
        .unwrap()
        .expect("mission palette");
    let palette = cg_asset::pcx::decode(&palette_raw)
        .unwrap()
        .palette
        .expect("palette");
    let mut cache = std::collections::HashMap::new();
    let mut textured = 0usize;
    let mut loaded = 0usize;
    let mut failures = Vec::new();
    let model = load_object_model(
        &mut vfs,
        &mut cache,
        "cmah_bl2.3do",
        &palette,
        (0x80, 0x80, [0x80; 3]),
        &mut textured,
        &mut loaded,
        &mut failures,
    )
    .expect("cmah_bl2 loads");
    let face = model
        .faces
        .iter()
        .find(|face| face.flags & 0x80 != 0 && face.texture_pixels.is_some())
        .expect("blur disc hi-color textured face");
    let pixels = face.texture_pixels.as_ref().unwrap();
    assert!(
        pixels.iter().all(|&pixel| pixel < 0x40),
        "hi-color rows are six-bit shade-table rows"
    );
    let identity_rows = pixels
        .iter()
        .filter(|&&pixel| pixel == 0x20)
        .count();
    assert!(
        identity_rows > 4000,
        "COM13's dominant raw 0x80 texels become identity row 0x20, got {identity_rows}"
    );
    assert_eq!(
        failures.len(),
        0,
        "texture resolution failures: {failures:?}"
    );
}

#[test]
fn player_flat_store_gray_inherits_c1m4_night_adaptation() {
    let Some(mut vfs) = regression_asset_vfs() else { return };
    let (session, palette) = build_mission_session_sized(&mut vfs, "C1M4", 32, 20);
    let model = session
        .player_model
        .as_ref()
        .expect("player model")
        .coma_part(18)
        .expect("stock session keeps the 24-part COMA table");
    assert!(model.name.eq_ignore_ascii_case("CMBH_FAM"));
    let face = model
        .faces
        .iter()
        .find(|face| face.texture.is_empty() && face.rgb == [69, 69, 69])
        .expect("CMBH_FAM flat gray store face");
    let adapted = cg_render::adapt_color(face.rgb, 120, 64, [40, 160, 40]);
    assert_eq!(adapted, [20, 80, 20]);
    assert_eq!(
        face.flat_color,
        cg_render::PaletteMatcher::new(&palette).nearest(adapted)
    );
    let resolved = palette[face.flat_color as usize];
    assert!(
        resolved[1] as u16 >= resolved[0] as u16 * 2
            && resolved[1] as u16 >= resolved[2] as u16 * 2,
        "flat store color must resolve into the green night cast, got {resolved:?}"
    );
}

#[test]
fn hurricane_exhaust_tower_flipbook_frame_is_simulated() {
    let Some(mut vfs) = regression_asset_vfs() else { return };
    let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C9M6", 32, 20);
    let binding = session
        .object_models
        .iter()
        .find(|binding| binding.display_name.eq_ignore_ascii_case("EXHAUST TWR"))
        .expect("C9M6 contains the GASPLNT8 exhaust tower");
    assert_eq!(binding.move_verb.to_ascii_uppercase(), "FUEL");
    assert_eq!(binding.move_control, Some(5));
    let flame_face = binding
        .parts
        .iter()
        .flat_map(|part| part.model.faces.iter())
        .find(|face| face.anim_register == 5)
        .expect("GSE exhaust-tower model carries a register-5 flame flipbook");
    assert!(flame_face.texture.eq_ignore_ascii_case("BURN_01.PCX"));
    assert_eq!(flame_face.anim_frames, 8);

    let id = binding.id;
    assert_eq!(session.sim.structure_animation_frame(id), 0);
    for step in 1..=32 {
        session.sim.step(&cg_core::sim::SimInputs::default());
        assert_eq!(
            session.sim.structure_animation_frame(id),
            ((step / 4) % 8) as u8,
            "exhaust-tower frame after mission tick {step}"
        );
    }
}
