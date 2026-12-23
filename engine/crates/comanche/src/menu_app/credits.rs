use super::*;

const CREDITS_WIDTH: usize = 640;
const CREDITS_HEIGHT: usize = 480;
/// Oracle credits clipping box: the text column is the right half of
/// CREDITS.PCX. FUN_004b7e30 seeds the FONTMGR horizontal bounds as
/// x=width/2..width and centers lines inside that box.
const CREDITS_TEXT_LEFT: i32 = 320;
const CREDITS_TEXT_RIGHT: i32 = 640;
/// FUN_004b7e30 keeps the scroll position in quarter pixels and subtracts
/// one 120 Hz timer unit per tick. The host menu frame runs at 60 Hz, so
/// each frame advances two quarter-pixel units: the same 30 px/s roll.
const SCROLL_QUARTER_PIXELS_PER_FRAME: i32 = 2;

pub(super) struct CreditsLine {
    pub(super) expanded: fontmgr::ExpandedLine,
    pub(super) justification: u8,
    pub(super) measure: OracleLineMeasure,
}

pub(super) struct CreditsPlayback {
    lines: Vec<CreditsLine>,
    document_height: i32,
    scroll_quarter_pixels: i32,
    return_record: String,
    music: Option<CreditsMusic>,
}

struct CreditsMusic {
    sequencer: cg_mission::MusicSequencer,
    driver: crate::music_audio::MidiMusicDriver,
    _sink: rodio::Sink,
}

impl CreditsPlayback {
    pub(super) fn new(text: &str, fonts: &MenuFonts, return_record: String) -> Self {
        let lines = parse_credits_lines(text, fonts);
        let document_height = lines.iter().map(|line| line.measure.cell_height + 1).sum();
        CreditsPlayback {
            lines,
            document_height,
            scroll_quarter_pixels: CREDITS_HEIGHT as i32 * 4,
            return_record,
            music: None,
        }
    }

    pub(super) fn scroll_offset(&self) -> i32 {
        self.scroll_quarter_pixels / 4
    }

    /// Advance one 60 Hz host frame. Returns false once the final line has
    /// scrolled above the frame top; keyboard/gamepad termination is owned
    /// by the menu update path exactly like the oracle input queue.
    pub(super) fn advance(&mut self) -> bool {
        if let Some(music) = self.music.as_mut() {
            music.driver.sync(&mut music.sequencer);
        }
        self.scroll_quarter_pixels -= SCROLL_QUARTER_PIXELS_PER_FRAME;
        self.scroll_offset() + self.document_height > 0
    }
}

/// Expand CREDITS.TXT through the same persistent FONTMGR font/color and
/// justification states used by script records. The retail file opens with
/// `|.|1|w`, so the roll is centered in the right-half text column, uses the
/// hi-res-shifted bank-1 font, and alternates orange headings with white names.
pub(super) fn parse_credits_lines(text: &str, fonts: &MenuFonts) -> Vec<CreditsLine> {
    let vars = fontmgr::MenuVars::default();
    let context = fontmgr::EscapeContext::new(&vars);
    let mut lines = Vec::new();
    let mut font_digit = 0u8;
    let mut text_color = fontmgr::TextColor::White;
    let mut justification = fontmgr::justification::LEFT;
    for raw in text.lines() {
        let initial_font_digit = font_digit;
        let (line_justification, next_justification) =
            fontmgr::scan_justification(raw, justification);
        let (expanded, next_font_digit, next_color) =
            fontmgr::expand_line_with_state(raw, &context, font_digit, text_color);
        font_digit = next_font_digit;
        text_color = next_color;
        justification = next_justification;
        let measure = measure_menu_spans_oracle(
            fonts,
            &expanded.spans,
            initial_font_digit,
            expanded.separator,
            1,
        )
        .unwrap_or(OracleLineMeasure {
            width: expanded.plain_text().chars().count() as i32 * 8,
            cell_height: 16,
            baseline_offset: 12,
        });
        lines.push(CreditsLine {
            expanded,
            justification: line_justification,
            measure,
        });
    }
    lines
}

/// CREDITS.PCX is a screen family of one image: no PANEL_OB sprite and no
/// script frame. It still participates in the oracle PALMGR usage/remap
/// pipeline so the indexed artwork and FONTMGR color ramps share one palette.
fn load_credits_visuals(assets: &mut Vfs, stale: [u8; 3]) -> Option<MenuVisuals> {
    let bytes = assets.extract("CREDITS.PCX").ok()??;
    let artwork = decode_indexed_artwork(&bytes).ok()?;
    let mut usages = vec![image_palette_usage("CREDITS.PCX", &artwork)];
    let (palette, matcher) = negotiate_menu_palette(&mut usages, stale);
    let backdrop = remap_script_sprite(&artwork.image, &usages[0].remap);
    let script_art = ScriptArtwork {
        backdrop: Some(backdrop),
        panel: None,
        blend: Vec::new(),
    };
    Some(MenuVisuals::assemble(
        usages,
        stale,
        None,
        Some(script_art),
        palette,
        &matcher,
    ))
}

impl GameApp {
    /// Credits use CREDITS.MPL row 0 - a single finite play of CREDITS.MID.
    /// Synthesis shares the mission SoundFont binding, but failure to locate a
    /// SoundFont or MIDI member only silences music; the visual roll remains.
    fn load_credits_music(&mut self) -> Option<CreditsMusic> {
        let mpl_bytes = self.assets.extract("CREDITS.MPL").ok()??;
        let playlist = cg_mission::parse_mpl(&String::from_utf8_lossy(&mpl_bytes)).ok()?;
        let mut sequencer = cg_mission::MusicSequencer::new(playlist);
        let loaded = config_store::load_host_config();
        let mut audio_config = crate::music_audio::MusicAudioConfig::from_config(
            loaded.config.as_ref(),
            &loaded.location.base_dir,
        );
        audio_config.volume =
            audio::in_game_music_output_gain(self.save_files.prefs.in_game_music_index());
        let (mut driver, warnings) =
            match crate::music_audio::MidiMusicDriver::load_music_only_from_assets(
                &mut self.assets,
                &sequencer.playlist,
                &audio_config,
            ) {
                Ok(loaded) => loaded,
                Err(error) => {
                    println!("credits music disabled: {error}");
                    return None;
                }
            };
        for warning in warnings {
            println!("credits music warning: {warning}");
        }
        let (_, handle) = self.menu_audio.as_ref()?;
        sequencer.queue_row(0, 0);
        driver.sync(&mut sequencer);
        let sink = rodio::Sink::try_new(handle).ok()?;
        sink.set_volume(driver.volume());
        sink.append(driver.source());
        if driver.volume() == 0.0 {
            sink.pause();
        } else {
            sink.play();
        }
        Some(CreditsMusic {
            sequencer,
            driver,
            _sink: sink,
        })
    }

    pub(crate) fn enter_credits(&mut self, current_record: &str) {
        let Some(text_bytes) = self.assets.extract("CREDITS.TXT").ok().flatten() else {
            self.notice = Some("CREDITS ASSETS NOT AVAILABLE".to_string());
            return;
        };
        let stale = self.visuals_main.palette_carry();
        let Some(visuals) = load_credits_visuals(&mut self.assets, stale) else {
            self.notice = Some("CREDITS ASSETS NOT AVAILABLE".to_string());
            return;
        };
        let text = String::from_utf8_lossy(&text_bytes).into_owned();
        let mut playback =
            CreditsPlayback::new(&text, &self.menu_fonts, current_record.to_string());
        self.stop_menu_music();
        playback.music = self.load_credits_music();
        self.visuals_credits = Some(visuals);
        self.credits = Some(playback);
        self.screen = MenuScreen::Credits;
        self.notice = None;
    }

    pub(crate) fn update_credits(&mut self, input: &InputState) {
        let Some(playback) = self.credits.as_mut() else {
            self.screen = MenuScreen::Script("MAIN".to_string());
            return;
        };
        let natural_end = !playback.advance();
        // The credits loop polls the same input-event queue as cinematic
        // playback: keyboard and joystick-button edges end the roll; mouse
        // motion/buttons are a separate channel and do not.
        let input_end = input
            .events
            .iter()
            .any(|key| *key != Key::ScrollLock)
            || input.gamepad.button_events != 0;
        if natural_end || input_end {
            self.exit_credits();
        }
    }

    pub(crate) fn exit_credits(&mut self) {
        let return_record = self
            .credits
            .as_ref()
            .map(|playback| playback.return_record.clone())
            .unwrap_or_else(|| "MAIN".to_string());
        // Dropping the playback drops its music sink before the frontend WAV
        // loop restarts, matching the oracle's MIDI shutdown on credits exit.
        self.credits = None;
        self.screen = MenuScreen::Script(return_record);
        self.start_menu_music();
    }

    pub(crate) fn draw_credits(&self, out: &mut [u8]) {
        let Some(playback) = self.credits.as_ref() else {
            out.fill(0);
            return;
        };
        let visuals = self.menu_visuals();
        match visuals
            .script_art
            .as_ref()
            .and_then(|art| art.backdrop.as_ref())
        {
            Some(backdrop)
                if backdrop.width == CREDITS_WIDTH
                    && backdrop.height == CREDITS_HEIGHT
                    && backdrop.pixels.len() == CREDITS_WIDTH * CREDITS_HEIGHT =>
            {
                out.copy_from_slice(&backdrop.pixels);
            }
            Some(backdrop) => {
                out.fill(0);
                for row in 0..backdrop.height.min(CREDITS_HEIGHT) {
                    let width = backdrop.width.min(CREDITS_WIDTH);
                    let dst = row * CREDITS_WIDTH;
                    let src = row * backdrop.width;
                    out[dst..dst + width].copy_from_slice(&backdrop.pixels[src..src + width]);
                }
            }
            None => out.fill(0),
        }

        let text_center = (CREDITS_TEXT_LEFT + CREDITS_TEXT_RIGHT) / 2;
        let mut cumulative_y = playback.scroll_offset();
        for line in &playback.lines {
            let pitch = line.measure.cell_height + 1;
            let line_top = cumulative_y;
            cumulative_y += pitch;
            if !line.expanded.visible || line_top + pitch < 0 || line_top >= CREDITS_HEIGHT as i32 {
                continue;
            }
            if line.expanded.plain_text().trim().is_empty() {
                continue;
            }
            let x = match line.justification {
                fontmgr::justification::CENTER => text_center - line.measure.width / 2,
                fontmgr::justification::RIGHT => CREDITS_TEXT_RIGHT - line.measure.width,
                _ => CREDITS_TEXT_LEFT,
            };
            let baseline_y = line_top + line.measure.baseline_offset;
            if !draw_menu_spans_at_baseline(
                out,
                CREDITS_WIDTH,
                CREDITS_HEIGHT,
                &self.menu_fonts,
                &visuals.text_ramps,
                &line.expanded.spans,
                x,
                baseline_y,
                1,
            ) {
                let plain = line.expanded.plain_text();
                let fallback_width = plain.chars().count() as i32 * 8;
                draw_text(
                    out,
                    CREDITS_WIDTH as i32,
                    CREDITS_HEIGHT as i32,
                    &plain,
                    text_center - fallback_width / 2,
                    line_top,
                    2,
                    u8::MAX,
                );
            }
        }
    }
}
