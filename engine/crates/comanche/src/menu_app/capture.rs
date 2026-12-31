use super::*;

/// Headless frontend capture used by visual regression tooling. The capture
/// renders one logical 320×200 indexed frame through the exact interactive
/// GameApp paint path; it does not synthesize a separate test layout.
pub fn capture_menu_frame(
    assets: Vfs,
    game_dir: std::path::PathBuf,
    record_name: &str,
    out: &str,
) {
    let mut app = GameApp::new(assets, game_dir);
    if record_name == "HOSTKEYBINDS" || record_name.starts_with("HOSTKEYBINDS-") {
        // Host-extension screen: enter Options through the real path so the
        // file-authoritative state loads, then render the keybind editor.
        // An optional -N suffix preselects row N so scrolled windows can be
        // captured for frame-geometry regression checks.
        app.enter_options(None);
        app.screen = MenuScreen::HostKeybinds;
        app.keybind_selected = record_name
            .strip_prefix("HOSTKEYBINDS-")
            .and_then(|suffix| suffix.parse::<usize>().ok())
            .unwrap_or(0)
            .min(cg_core::config::KEYBIND_SPECS.len() - 1);
    } else if record_name.starts_with("PREFLIGHT") {
        // Optional mission stem: PREFLIGHT-C4M0-BRIEFING selects the C4M0
        // preflight instead of the default MIS1 token.
        let mut rest = record_name
            .strip_prefix("PREFLIGHT-")
            .unwrap_or(record_name);
        if let Some((stem, tail)) = rest.split_once('-') {
            if stem.chars().all(|c| c.is_ascii_alphanumeric()) && stem.len() <= 8 {
                app.mission_token = stem.to_string();
                rest = tail;
            }
        }
        app.enter_preflight(Some("MIS1".to_string()));
        if let Some(flow) = app.preflight_flow.as_mut() {
            flow.page = match rest {
                "MAP" => crate::preflight_screens::PreflightPage::Map,
                "LOADOUT" => crate::preflight_screens::PreflightPage::Loadout,
                "LOADING" => crate::preflight_screens::PreflightPage::Loading,
                _ => crate::preflight_screens::PreflightPage::Briefing,
            };
            // Optional page suffix: BRIEFING2 selects briefing page index 1,
            // BRIEFING3 page index 2, and so on.
            if let Some(page) = rest
                .strip_prefix("BRIEFING")
                .and_then(|digits| digits.parse::<usize>().ok())
            {
                flow.briefing_page = page.saturating_sub(1);
            }
        }
        if rest == "LOADING" {
            // One modal iteration enters the loading page's launch-session
            // construction path and settles its independent splash palette.
            let empty = InputState {
                pressed: Vec::new(),
                events: Vec::new(),
                quit: false,
                gamepad: Default::default(),
                mouse_buttons: 0,
                mouse_button_events: 0,
            };
            app.advance(&empty);
        }
    } else if let Some(spec) = record_name.strip_prefix("MP-") {
        app.capture_multiplayer(spec);
    } else if let Some(suffix) = record_name.strip_prefix("CREDITS") {
        // CREDITS starts with the first line just below the frame; the
        // optional numeric suffix selects a deterministic mid-roll frame for
        // visual debugging (CREDITS-600 is early in the first headings).
        let frames = suffix
            .strip_prefix('-')
            .and_then(|digits| digits.parse::<usize>().ok())
            .unwrap_or(600);
        app.enter_credits("MAIN");
        let empty = InputState::default();
        for _ in 0..frames {
            if app.screen != MenuScreen::Credits {
                break;
            }
            app.update_credits(&empty);
        }
    } else if let Some(suffix) = record_name.strip_prefix("OVERVIEW") {
        // OVERVIEW starts the shared KDV cinematic path. The optional numeric
        // suffix selects a deterministic playback frame for visual debugging;
        // the default lands on the first clearly visible hover-pad frame
        // after HOVRVIEW.KDV's black leader. OVERVIEW-RGB-n writes the
        // unquantized truecolor validator image instead of the host indexed frame.
        let (truecolor_rgb, digits) = if let Some(rgb_suffix) = suffix.strip_prefix("-RGB-") {
            (true, Some(rgb_suffix))
        } else {
            (false, suffix.strip_prefix('-'))
        };
        let frames = digits
            .and_then(|digits| digits.parse::<usize>().ok())
            .unwrap_or(180);
        app.start_overview_cinematic();
        let empty = InputState::default();
        for _ in 0..frames {
            if !matches!(app.mode, AppMode::Cinematic(_)) {
                break;
            }
            app.advance(&empty);
        }
        if truecolor_rgb {
            if let AppMode::Cinematic(playback) = &app.mode {
                if let Some(rgb) = playback.truecolor_rgb() {
                    let (width, height) = app.frame_size();
                    cg_harness::write_rgb_png(std::path::Path::new(out), &rgb, width, height)
                        .expect("write truecolor overview capture");
                    println!("wrote {out}");
                    return;
                }
            }
        }
    } else if app
        .mnu
        .as_ref()
        .and_then(|tables| tables.record(record_name))
        .is_some()
    {
        app.screen = MenuScreen::Script(record_name.to_string());
        app.script_stack = if record_name == "NAME" {
            vec!["NAME".to_string()]
        } else {
            vec!["NAME".to_string(), record_name.to_string()]
        };
        app.selected = 0;
    }
    let (width, height) = app.frame_size();
    let mut indexed = vec![0u8; width * height];
    app.render(&mut indexed);
    let path = std::path::Path::new(out);
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
    {
        cg_harness::write_png(
            path,
            &indexed,
            width,
            height,
            app.palette().expect("menu palette"),
        )
        .expect("write menu capture");
    } else {
        cg_harness::write_ppm(
            path,
            &indexed,
            width,
            height,
            app.palette().expect("menu palette"),
        )
        .expect("write menu capture");
    }
    println!("wrote {out}");
}

/// Floor-sample the logical 320×200 frontend surface onto the oracle
/// 640×480 capture geometry. The mapping mirrors the offline comparator's
/// nearest-neighbor upsample (`src = dst * src_dim / dst_dim`), so the
/// emitted indexed buffer is pixel-for-pixel what the dim-mismatch
/// comparison path already sampled; only the reported dimensions change.
fn scale_frontend_capture(
    indexed: &[u8],
    src_width: usize,
    src_height: usize,
    dst_width: usize,
    dst_height: usize,
) -> Vec<u8> {
    let mut out = vec![0u8; dst_width * dst_height];
    for row in 0..dst_height {
        let src_row = (row * src_height) / dst_height;
        for col in 0..dst_width {
            let src_col = (col * src_width) / dst_width;
            out[row * dst_width + col] = indexed[src_row * src_width + src_col];
        }
    }
    out
}

/// Dump the canonical frontend screen set (pilot roster, duty roster,
/// duty roster row 2, training, briefing, map, loadout) as raw indexed
/// framebuffers + 768-byte RGB palettes + JSON manifest so the offline
/// `--lane menu` ratchet can diff Rust pixels directly against
/// `analysis/frontend-captures/oracle/`.
///
/// The oracle negotiates its frontend in the 640×480 menus video mode, so
/// the dump reports and emits that geometry: the logical render stays
/// 320×200 and is floor-sampled up for the corpus only.
pub fn dump_frontend_corpus(assets: Vfs, game_dir: std::path::PathBuf, outdir: &str) {
    let dir = std::path::Path::new(outdir);
    std::fs::create_dir_all(dir).expect("create frontend dump dir");
    let mut app = GameApp::new(assets, game_dir);

    let screens: [(&str, &str, usize); 7] = [
        ("pilot_roster", "NAME", 0),
        ("duty_roster", "MAIN", 0),
        ("duty_roster_row2", "MAIN", 1),
        ("training", "MIS1", 0),
        ("briefing", "PREFLIGHT-BRIEFING", 0),
        ("map", "PREFLIGHT-MAP", 0),
        ("loadout", "PREFLIGHT-LOADOUT", 0),
    ];

    let mut manifest_rows = Vec::new();
    for (label, record_name, selected_row) in screens {
        if record_name.starts_with("PREFLIGHT") {
            app.enter_preflight(Some("MIS1".to_string()));
            if let Some(flow) = app.preflight_flow.as_mut() {
                flow.page = match record_name {
                    "PREFLIGHT-MAP" => crate::preflight_screens::PreflightPage::Map,
                    "PREFLIGHT-LOADOUT" => crate::preflight_screens::PreflightPage::Loadout,
                    _ => crate::preflight_screens::PreflightPage::Briefing,
                };
            }
        } else {
            app.preflight_flow = None;
            app.screen = MenuScreen::Script(record_name.to_string());
            app.script_stack = if record_name == "NAME" {
                vec!["NAME".to_string()]
            } else {
                vec!["NAME".to_string(), record_name.to_string()]
            };
            app.selected = selected_row;
        }
        let (src_width, src_height) = app.frame_size();
        let mut indexed = vec![0u8; src_width * src_height];
        app.render(&mut indexed);
        // Emit at the oracle frontend capture geometry (640×480 menus
        // video mode); the palette is unchanged, so RGB parity is
        // preserved under the comparator's same-size path.
        let (width, height) = (640usize, 480usize);
        let indexed = scale_frontend_capture(&indexed, src_width, src_height, width, height);
        let palette = app.palette().expect("menu palette");
        let fb_name = format!("{label}.fb.bin");
        let pal_name = format!("{label}.palette.bin");
        std::fs::write(dir.join(&fb_name), &indexed).expect("write fb.bin");
        let mut pal_bytes = Vec::with_capacity(768);
        for rgb in palette.iter() {
            pal_bytes.extend_from_slice(rgb);
        }
        std::fs::write(dir.join(&pal_name), &pal_bytes).expect("write palette.bin");
        manifest_rows.push(format!(
            "    {{\"screen\":\"{label}\",\"width\":{width},\"height\":{height},\"framebuffer\":\"{fb_name}\",\"palette\":\"{pal_name}\"}}"
        ));
    }
    let manifest = format!(
        "{{\n  \"format\": \"comanche-gold-rust-frontend-dump-v1\",\n  \"captures\": [\n{}\n  ]\n}}\n",
        manifest_rows.join(",\n")
    );
    std::fs::write(dir.join("manifest.json"), manifest).expect("write manifest.json");
    println!("wrote {} screens -> {outdir}", screens.len());
}

pub fn menu(assets: Vfs, game_dir: std::path::PathBuf) {
    let mut app = GameApp::new(assets, game_dir);
    // Host extension on the interactive path only: the MAIN record gains
    // its `OPTS` Options row here, never inside `GameApp::new`, so the
    // headless oracle-parity captures (`capture_menu_frame`,
    // `dump_frontend_corpus`) keep rendering the unmodified retail record
    // and the menu framebuffer corpus stays byte-comparable to the oracle.
    if let Some(tables) = app.mnu.as_mut() {
        fontmgr::inject_options_row(tables);
    }
    app.menu_audio = rodio::OutputStream::try_default()
        .map_err(|error| eprintln!("menu audio output stream unavailable: {error}"))
        .ok();
    app.start_menu_music();
    // The menu framebuffer intentionally remains the oracle logical 320×200
    // surface, but that logical size is not a window-size preference. Open at
    // the same configured mission resolution used by direct launch; the shell
    // aspect-fits the menu into it and later swaps texture sizes in place when
    // a mission starts. This avoids the historical tiny 960×600 menu window
    // on high-resolution configurations.
    let initial_window_size = mission_resolution(None);
    cg_shell::run_windowed_with_initial_size(
        "Comanche Gold",
        320,
        200,
        3,
        Box::new([[0u8; 3]; 256]),
        app,
        Some(initial_window_size),
    );
}
