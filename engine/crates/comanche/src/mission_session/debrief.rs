//! Oracle mission-end debrief presentation: the translucent raised-bevel
//! boxed panel near the top of the screen plus the bottom-of-screen result
//! banner, byte-decoded from `debrief_screen_render` (FUN_004b0e79).
//!
//! Geometry/oracle provenance:
//! - the FONTMGR clip rectangle is the full screen: left 0, right width-1,
//!   `DAT_00412550` (justification center) is `width >> 1`;
//! - the boxed frame sits at `x = width >> 4`, `y = (cell_height + 1) >> 1`,
//!   width `width - 2*x`, height `(cell_height + 1) * rows` - 8 rows for the
//!   single-player `>STAT` page, `player_count + 3` rows for the multiplayer
//!   ranking pages. Oracle capture at 1024x768 (HUD24: cell 22, advance 23)
//!   shows the top edge at y 13 spanning x 66..958 and a 184-row right bevel,
//!   exactly `(22+1)>>1 = 11` / `23*8 = 184` within the bevel pixels;
//! - the first text row's cell top is `cell_height + 2` (capture rows at
//!   24/47/70/93/116/139/162 under the 23-pixel line advance);
//! - the result banner is a single centered line whose cell top is
//!   `(height - 1) - cell_height - 1`, drawn before the boxed page in the
//!   oracle and visibly below the panel at the bottom edge of the capture.
//!
//! Stat slots (byte-verified against the slot-fill block in FUN_004b0e79;
//! the slots are consecutive dwords starting at `DAT_0041259c` = 'a'):
//! - SP `>STAT`: a = high-priority target kills (`DAT_0043a6d8`),
//!   b = ordinary enemy kills (`DAT_0043a6b0`), c = neutral victims
//!   (`DAT_0043a728`), d = fratricide (`DAT_0043a700`),
//!   g = mission objectives destroyed (`DAT_00460b2c`), t = initial objective
//!   total (`DAT_00460b30`), s = mission score (`DAT_00449b10`),
//!   time = flight clock (`DAT_00449b0c`);
//! - co-op rows: a = per-player mission-objective kills (`DAT_0043a7a0`),
//!   b = target + ordinary kills, c = deaths (`DAT_0043a778`);
//! - melee rows: a = player-on-player kills (`DAT_0043a750`) - not the
//!   enemy-kill total - and b = deaths;
//! - ranking order is the `DAT_004b7bbc` table sort,
//!   `player_kills * 2 - deaths` descending.
//!
//! Open oracle item: the banner records carry `|w|^=0b` - white, switching
//! to blue when variable slot 30 tests zero. The crash-debrief capture shows
//! the blue result; what writes variable 30 (possibly the win/lose state)
//! is unresolved, so the banner is rendered blue unconditionally.

use super::*;
use crate::fontmgr::StatSlots;
use crate::frontend_visuals::Rect;
use crate::mission_end::{
    expand_debrief_line, DebriefJustify, DebriefLine, DebriefText, DebriefX,
};

/// Pixel width of one expanded run: plain per-byte advance widths. Runs are
/// post-expansion text, so no escape handling applies.
fn measure_run(font: &cg_asset::FntFont, text: &str) -> i32 {
    text.bytes().map(|byte| font.advance_width(byte)).sum()
}

/// Paint one text run at a cell-top coordinate through the oracle FONTMGR
/// pen table: sub-4bpp fonts map intensity 1 to `ramp[1]`, 2 to `ramp[9]`,
/// and 3 to palette zero, exactly like the BAR0 painter. Glyphs position at
/// `cell_top + y_offset` with no baseline conversion.
fn draw_fnt_run(
    pixels: &mut [u8],
    width: i32,
    height: i32,
    font: &cg_asset::FntFont,
    x: i32,
    cell_top: i32,
    text: &str,
    ramp: &[u8; 24],
) {
    let mut cursor_x = x;
    for byte in text.bytes() {
        if let Some(glyph) = font.glyph(byte) {
            let top = cell_top + i32::from(glyph.y_offset);
            for row in 0..glyph.rows as usize {
                for col in 0..glyph.width as usize {
                    let intensity = glyph.pixel(col, row);
                    if intensity == 0 {
                        continue;
                    }
                    let pen = if font.bits_per_pixel() >= 4 {
                        ramp[(intensity as usize).min(15)]
                    } else {
                        match intensity {
                            1 => ramp[1],
                            2 => ramp[9],
                            3 => 0,
                            _ => 0,
                        }
                    };
                    let xx = cursor_x + col as i32;
                    let yy = top + row as i32;
                    if xx >= 0 && yy >= 0 && xx < width && yy < height {
                        pixels[yy as usize * width as usize + xx as usize] = pen;
                    }
                }
            }
        }
        cursor_x += font.advance_width(byte);
    }
}

/// Resolve one line's runs to absolute x positions against the oracle clip
/// rectangle (full screen for the debrief pages) and paint them at the
/// row's cell top.
fn draw_debrief_line(
    pixels: &mut [u8],
    width: i32,
    height: i32,
    font: &cg_asset::FntFont,
    line: &DebriefLine,
    cell_top: i32,
    ramp: &[u8; 24],
) {
    let left = 0i32;
    let right = width - 1;
    let total: i32 = line.runs.iter().map(|run| measure_run(font, &run.text)).sum();
    // Oracle initial pen by justification mode: the center mode anchors on
    // `DAT_00412550`, the screen midpoint the render path keeps at width/2.
    let mut pen = match line.justify {
        DebriefJustify::Left => left,
        DebriefJustify::Center => (width >> 1) - (total >> 1),
        DebriefJustify::Right => right - total,
    };
    for run in &line.runs {
        let x = match run.x {
            DebriefX::Flow => pen,
            // `|,`: advance to the first strict 1/8 stop past the pen - the
            // oracle increments the stop before comparing.
            DebriefX::Eighth => {
                let stop = (right - left) >> 3;
                let mut candidate = left;
                loop {
                    candidate += stop;
                    if candidate > pen || stop <= 0 {
                        break;
                    }
                }
                candidate
            }
            // `|&`: jump to the clip midpoint regardless of the pen.
            DebriefX::Center => width >> 1,
            // `|;X`: X/16 of the clip width measured from the left edge.
            DebriefX::Sixteenth(nibble) => left + i32::from(nibble) * ((right - left) >> 4),
        };
        if !run.text.is_empty() {
            draw_fnt_run(pixels, width, height, font, x, cell_top, &run.text, ramp);
            pen = x + measure_run(font, &run.text);
        }
    }
}

impl MissionSession {
    /// Host key/pad substitution applied over the verbatim MNU prompt text.
    /// The oracle records hardcode the digit keys; the host rebinds them, so
    /// the expanded run text swaps each digit mention for the configured key
    /// label plus the parenthesized gamepad hint. Playback has no pad binding
    /// row in the options state, matching the pre-box legacy prompt.
    fn substitute_prompt_keys(&self, text: &str) -> String {
        let restart = format!(
            "{}{}",
            prompt_key_label(&self.keybinds, DEBRIEF_RESTART, "1"),
            prompt_pad_hint(&self.gamepad_settings, self.gamepad_settings.debrief_restart_buttons)
        );
        let exit = format!(
            "{}{}",
            prompt_key_label(&self.keybinds, DEBRIEF_EXIT, "2"),
            prompt_pad_hint(&self.gamepad_settings, self.gamepad_settings.debrief_exit_buttons)
        );
        let playback = prompt_key_label(&self.keybinds, DEBRIEF_PLAYBACK, "3");
        text.replace("1 to Restart", &format!("{restart} to Restart"))
            .replace("2 to Exit Mission", &format!("{exit} to Exit Mission"))
            .replace("3 to Playback", &format!("{playback} to Playback"))
    }

    /// Draw the oracle mission-end overlay into the presented output copy.
    /// Like BAR0 this is composited after the output copy because the boxed
    /// frame darkens the live scene in place; the canonical frame stays
    /// pure mission imagery. Returns false when the scripted page assets
    /// are unavailable so the caller can fall back to plain text.
    pub(crate) fn draw_debrief_overlay(&self, output: &mut [u8], mission_view: &MissionView) -> bool {
        let width = self.frame.width as i32;
        let height = self.frame.height as i32;
        let in_debrief = self.end_flow.in_debrief();
        let banner = self.end_flow.banner_text(mission_view.tick);
        if !in_debrief && banner.is_none() {
            return true;
        }
        let font = self.hud_fonts.for_width(width as usize);
        let pages = self.debrief_pages.as_ref();
        if font.is_none() || (in_debrief && pages.is_none()) {
            return false;
        }
        let font = font.expect("checked above");
        let cell = i32::from(font.cell_height);
        let advance = font.line_advance();
        let matcher = cg_render::PaletteMatcher::new(&self.palette);
        let scheme = crate::frontend_visuals::MENU_SCHEME_DEFAULT_RGB;
        let white_ramp = crate::frontend_visuals::build_color_ramp(
            scheme[crate::frontend_visuals::scheme_entry::WHITE_BRIGHT],
            crate::frontend_visuals::RAMP_TINT_RGB,
            &matcher,
        );
        let blue_ramp = crate::frontend_visuals::build_color_ramp(
            scheme[crate::frontend_visuals::scheme_entry::BLUE_BRIGHT],
            crate::frontend_visuals::RAMP_TINT_RGB,
            &matcher,
        );

        if in_debrief {
            let pages = pages.expect("checked above");
            let multiplayer = !mission_view.player_slots.is_empty();
            // Oracle initial justification state for the page is center
            // (`DAT_00412625 = 1`); mode escapes persist across lines.
            let mut justify = DebriefJustify::Center;
            let mut rows: Vec<DebriefLine> = Vec::new();
            if multiplayer {
                let melee = self.mission_type_byte == 1;
                let (title, row_template) = if melee {
                    (&pages.melee_title, &pages.melee_row)
                } else {
                    (&pages.coop_title, &pages.coop_row)
                };
                for raw in title.iter() {
                    let (line, next) =
                        expand_debrief_line(raw, &DebriefText { stats: StatSlots::default(), pilot_name: "", string_a: "" }, justify);
                    rows.push(line);
                    justify = next;
                }
                // Ranking lanes: `player_kills * 2 - deaths` descending,
                // first-max stable by ascending lane for ties, exactly the
                // oracle's selection pass over DAT_004b7bbc.
                let mut order: Vec<(i64, usize)> = (0..mission_view.player_slots.len())
                    .map(|lane| {
                        let stats = mission_view
                            .player_slot_object(lane)
                            .map(|id| mission_view.kill_stats(id.index))
                            .unwrap_or_default();
                        (
                            i64::from(stats.player_kills) * 2 - i64::from(stats.deaths),
                            lane,
                        )
                    })
                    .collect();
                order.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                let names = self.mp_roster_names.clone();
                for &(_, lane) in &order {
                    let stats = mission_view
                        .player_slot_object(lane)
                        .map(|id| mission_view.kill_stats(id.index))
                        .unwrap_or_default();
                    let name = names
                        .get(lane)
                        .cloned()
                        .unwrap_or_else(|| format!("PILOT {}", lane + 1));
                    let slots = if melee {
                        // Melee `>MPS2`: kills are player-on-player only.
                        StatSlots {
                            a: stats.player_kills,
                            b: stats.deaths,
                            ..StatSlots::default()
                        }
                    } else {
                        // Co-op `>COP2`: targets are the per-player
                        // mission-objective kills; other is target+ordinary.
                        StatSlots {
                            a: stats.mission_objectives,
                            b: stats.targets.saturating_add(stats.others),
                            c: stats.deaths,
                            ..StatSlots::default()
                        }
                    };
                    for raw in row_template.iter() {
                        let (line, next) = expand_debrief_line(
                            raw,
                            &DebriefText {
                                stats: slots,
                                pilot_name: "",
                                string_a: &name,
                            },
                            justify,
                        );
                        rows.push(line);
                        justify = next;
                    }
                }
                // Box: `(player_count + 3)` line-advance rows.
                self.draw_debrief_box(
                    output,
                    width,
                    height,
                    advance,
                    mission_view.player_slots.len() as i32 + 3,
                    &matcher,
                );
            } else {
                let stats = mission_view
                    .player
                    .map(|id| mission_view.kill_stats(id.index))
                    .unwrap_or_default();
                let destroyed = mission_view.objectives_destroyed.max(0) as u32;
                // Oracle `t` slot is the initial objective total latched at
                // mission load (`DAT_00460b30`). The view carries no separate
                // initial-total channel, so destroyed+remaining reconstructs
                // it; the two differ only if a trigger were to add objective
                // units mid-mission.
                let total = (mission_view.objectives_destroyed + mission_view.objectives_remaining)
                    .max(0) as u32;
                let win = self.end_flow.terminal_kind() == Some(MissionEndKind::Win);
                let score = cg_core::savegame::mission_score(
                    destroyed,
                    stats.targets,
                    stats.others,
                    stats.fratricide,
                    win,
                    self.cheat_counter,
                );
                let slots = StatSlots {
                    a: stats.targets,
                    b: stats.others,
                    c: stats.neutral,
                    d: stats.fratricide,
                    g: destroyed,
                    t: total,
                    s: score,
                    time_seconds: (mission_view.tick.max(0) as u64 / 60) as u32,
                };
                for raw in pages.stat.iter() {
                    let (line, next) = expand_debrief_line(
                        raw,
                        &DebriefText {
                            stats: slots,
                            pilot_name: &self.pilot_name,
                            string_a: "",
                        },
                        justify,
                    );
                    rows.push(line);
                    justify = next;
                }
                self.draw_debrief_box(output, width, height, advance, 8, &matcher);
            }
            for line in rows.iter_mut() {
                for run in line.runs.iter_mut() {
                    run.text = self.substitute_prompt_keys(&run.text);
                }
            }
            let first_cell_top = cell + 2;
            for (row_index, line) in rows.iter().enumerate() {
                draw_debrief_line(
                    output,
                    width,
                    height,
                    font,
                    line,
                    first_cell_top + row_index as i32 * advance,
                    &white_ramp,
                );
            }
        }

        // Oracle banner: one centered line at the bottom edge in the banner
        // blue (see module note for the unresolved `|^=0b` condition). The
        // end-mission key mention is host-substituted like the prompt digits.
        if let Some(text) = banner {
            let end_key = prompt_key_label(&self.keybinds, MISSION_END, "E");
            let end_pad = prompt_pad_hint(
                &self.gamepad_settings,
                self.gamepad_settings.mission_end_buttons,
            );
            let text = text.replacen(
                "Press \"E\"",
                &format!("Press \"{end_key}\"{end_pad}"),
                1,
            );
            let total = measure_run(font, &text);
            let cell_top = (height - 1) - cell - 1;
            draw_fnt_run(
                output,
                width,
                height,
                font,
                (width >> 1) - (total >> 1),
                cell_top,
                &text,
                &blue_ramp,
            );
        }
        true
    }

    /// The translucent raised-bevel panel behind the debrief page, the
    /// oracle `menu_frame_draw_boxed` call in the debrief render path.
    fn draw_debrief_box(
        &self,
        output: &mut [u8],
        width: i32,
        height: i32,
        advance: i32,
        row_count: i32,
        matcher: &cg_render::PaletteMatcher,
    ) {
        let darken = crate::frontend_visuals::build_dim_table(&self.palette, matcher, 128);
        let colors = crate::frontend_visuals::MenuColors::resolve_nearest(
            &crate::frontend_visuals::MENU_SCHEME_DEFAULT_RGB,
            &|rgb| matcher.nearest(rgb),
        );
        let x = width >> 4;
        let frame = Rect {
            x,
            y: advance >> 1,
            w: width - 2 * x,
            h: advance * row_count,
        };
        crate::frontend_visuals::draw_boxed_frame(
            output,
            width as usize,
            height as usize,
            frame,
            colors.frame_edges(),
            &darken,
        );
    }
}
