//! Save-file persistence: the `C3.SAV` preference block and the `C3.NAM`
//! pilot/career image, plus the campaign-grid and scoring oracle semantics
//! that operate on them.
//!
//! Oracle provenance (menu-flow-spec.md §3.2, byte-validated against the
//! shipped retail files):
//! - `savegame_file_write` 004c1a7e - both files are whole-image memory
//!   dumps written whenever the in-game escape-menu shell unwinds (mission
//!   exit, abort, restart, playback transitions). No explicit save command.
//! - `pilot_record_reset` 004c1930 - new-pilot grid/stat reset.
//! - `campaign_mission_grid_update` 004bf556 - availability unlock scan.
//! - `mission_score_accumulate` 004b76e0 - mission-end career scoring.
//!
//! This module is byte-format and state-machine only - file IO belongs to
//! the host. Serialization is manual little-endian at exact oracle offsets;
//! no repr(C) layout is relied on anywhere.

/// `C3.SAV` is exactly a 64-byte image of the FONTMGR menu variable array
/// at oracle 0041262b.
pub const PREFERENCE_BLOCK_LEN: usize = 64;

/// `C3.NAM` loads only when the file is exactly this size.
pub const CAREER_IMAGE_LEN: usize = 1_748;

/// Number of pilot roster slots (oracle `>NAME` lines PL00-PL09).
pub const PILOT_SLOTS: usize = 10;

/// Fixed pilot-name width in the image; 0x1e is the blank/inactive fill.
pub const PILOT_NAME_LEN: usize = 12;

/// Blank/inactive string-fill byte throughout the image.
pub const STRING_FILL: u8 = 30;

/// Campaign grid dimensions: 10 rows x 10 mission columns per pilot.
pub const GRID_ROWS: usize = 10;
pub const GRID_COLS: usize = 10;
pub const GRID_LEN: usize = GRID_ROWS * GRID_COLS;

const SELECTED_PILOT_OFFSET: usize = 0;
const SCRATCH_OFFSET: usize = 4;
const PILOT_NAMES_OFFSET: usize = 16;
const CURSOR_TABLE_OFFSET: usize = 136;
const GRIDS_OFFSET: usize = 236;
const PHONEBOOK_OFFSET: usize = 1_236;
const MENU_STATE_OFFSET: usize = 1_336;
const CHAT_MACROS_OFFSET: usize = 1_376;
const CAREER_SCORE_OFFSET: usize = 1_628;
const CAREER_FLIGHT_TICKS_OFFSET: usize = 1_668;
const CAREER_KILLS_OFFSET: usize = 1_708;

/// Grid byte states (oracle ASCII sentinels).
pub const GRID_AVAILABLE: u8 = b'g';
pub const GRID_LOCKED: u8 = b'o';
pub const GRID_BEATEN: u8 = b'b';

/// FONTMGR variable byte index 24 is X - the edit-menu-enable variable.
/// Its bit 0 is a runtime/sanitize bit cleared on every startup load.
pub const PREF_EDIT_MENU_ENABLE_INDEX: usize = 24;

/// FONTMGR variable byte index 7 is G - the single oracle sound-effects
/// volume setting. The BAR0 volume row cycles it through 0..=7.
pub const PREF_SOUND_VOLUME_INDEX: usize = 7;
/// FONTMGR variable byte index 13 is M - the in-game MIDI music volume
/// setting. The BAR0 volume row cycles it through 0..=7.
pub const PREF_IN_GAME_MUSIC_INDEX: usize = 13;
/// FONTMGR variable byte index 39 is GA - the menu digitized-music volume
/// setting. The BAR0 volume row cycles it through 0..=7.
pub const PREF_MENU_MUSIC_INDEX: usize = 39;
/// Inclusive maximum of the oracle's cyclic volume rows (`|X+7`).
pub const PREF_VOLUME_MAX: u8 = 7;

/// The 64-byte FONTMGR preference image (`C3.SAV`).
///
/// Startup reads accept a file of size <= 64 and overlay it onto the
/// default block, then sanitize runtime bits (X bit 0 cleared; the oracle
/// also recomputes hardware-detection bits, which are the host's business
/// and not part of this format layer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreferenceBlock {
    pub bytes: [u8; PREFERENCE_BLOCK_LEN],
}

impl PreferenceBlock {
    /// Oracle startup defaults written by `menu_shell` init before hardware
    /// detection patches: idx3=1, idx4=2, idx7=5, idx12=2, idx13=2,
    /// idx15=2, idx26=3, idx39=3, everything else zero.
    pub fn oracle_defaults() -> Self {
        let mut bytes = [0u8; PREFERENCE_BLOCK_LEN];
        bytes[3] = 1;
        bytes[4] = 2;
        bytes[7] = 5;
        bytes[12] = 2;
        bytes[13] = 2;
        bytes[15] = 2;
        bytes[26] = 3;
        bytes[39] = 3;
        Self { bytes }
    }

    /// Startup load semantics: any file size up to 64 bytes is accepted and
    /// overlaid byte-for-byte onto the oracle default block (a short file
    /// leaves the tail at defaults); larger files are rejected. Bit 0 of
    /// the X variable (byte index 24) is then cleared.
    pub fn load(data: &[u8]) -> Option<Self> {
        if data.len() > PREFERENCE_BLOCK_LEN {
            return None;
        }
        let mut block = Self::oracle_defaults();
        block.bytes[..data.len()].copy_from_slice(data);
        block.bytes[PREF_EDIT_MENU_ENABLE_INDEX] &= !1;
        Some(block)
    }

    pub fn serialize(&self) -> [u8; PREFERENCE_BLOCK_LEN] {
        self.bytes
    }

    /// Raw sound-effects volume setting G. Values outside the menu's 0..=7
    /// domain are preserved rather than sanitized: `C3.SAV` is a byte image,
    /// and the format layer does not invent repair behavior the oracle does
    /// not document.
    pub fn sound_volume_index(&self) -> u8 {
        self.bytes[PREF_SOUND_VOLUME_INDEX]
    }

    /// Raw in-game MIDI music volume setting M.
    pub fn in_game_music_index(&self) -> u8 {
        self.bytes[PREF_IN_GAME_MUSIC_INDEX]
    }

    /// Raw menu digitized-music volume setting GA.
    pub fn menu_music_index(&self) -> u8 {
        self.bytes[PREF_MENU_MUSIC_INDEX]
    }

    /// Oracle `|X+7`/`|X-7` cyclic row write for one volume byte. Forward
    /// increments 0,1,..,7,0; backward decrements 7,6,..,0,7.
    pub fn cycle_volume_index(&mut self, index: usize, forward: bool) {
        let value = self.bytes[index];
        self.bytes[index] = if forward {
            if value >= PREF_VOLUME_MAX { 0 } else { value + 1 }
        } else if value == 0 {
            PREF_VOLUME_MAX
        } else {
            value - 1
        };
    }

    pub fn cycle_sound_volume(&mut self, forward: bool) {
        self.cycle_volume_index(PREF_SOUND_VOLUME_INDEX, forward);
    }

    pub fn cycle_in_game_music(&mut self, forward: bool) {
        self.cycle_volume_index(PREF_IN_GAME_MUSIC_INDEX, forward);
    }

    pub fn cycle_menu_music(&mut self, forward: bool) {
        self.cycle_volume_index(PREF_MENU_MUSIC_INDEX, forward);
    }
}

/// The reset campaign grid of `pilot_record_reset` 004c1930: filled 'g'
/// with 'o' at column 8 of rows 0 and 2-9. Row 1 (training) has no column-8
/// lock because no c1m8 exists; column 9 is never locked by reset.
pub fn reset_grid() -> [u8; GRID_LEN] {
    let mut grid = [GRID_AVAILABLE; GRID_LEN];
    for row in 0..GRID_ROWS {
        if row != 1 {
            grid[row * GRID_COLS + 8] = GRID_LOCKED;
        }
    }
    grid
}

/// `campaign_mission_grid_update` 004bf556. Per row, scanning left-to-right
/// from column 1, the FIRST non-'b' byte stops the scan for that row; when
/// that byte is 'o' it is converted to 'g'. Column 0 (special operations)
/// is never scanned - always available.
///
/// Consequence of the scan plus the reset pattern: columns 1-7 start
/// available simultaneously but progression is effectively sequential as
/// 'b' bytes accumulate, and column 8 unlocks only when columns 1-7 are
/// all beaten.
pub fn campaign_grid_update(grid: &mut [u8; GRID_LEN]) {
    for row in 0..GRID_ROWS {
        let base = row * GRID_COLS;
        for col in 1..GRID_COLS {
            let byte = grid[base + col];
            if byte == GRID_BEATEN {
                continue;
            }
            if byte == GRID_LOCKED {
                grid[base + col] = GRID_AVAILABLE;
            }
            break;
        }
    }
}

/// Map a lowercase-or-uppercase mission token of the form `cXmY` (e.g.
/// `c1m1`, `C2M8`) onto its campaign grid position `(row, column)` - the
/// c-digit is the campaign row and the m-digit the mission column, matching
/// the oracle write at `(campaign-row)*10 + mission-digit` and the `|cXY`
/// color-escape indexing `(X&0xf)*10 + (Y&0xf)`.
pub fn mission_grid_position(token: &str) -> Option<(usize, usize)> {
    let bytes = token.as_bytes();
    if bytes.len() != 4 {
        return None;
    }
    let c = bytes[0].to_ascii_lowercase();
    let m = bytes[2].to_ascii_lowercase();
    if c != b'c' || m != b'm' {
        return None;
    }
    let row = (bytes[1] as char).to_digit(10)? as usize;
    let col = (bytes[3] as char).to_digit(10)? as usize;
    if row < GRID_ROWS && col < GRID_COLS {
        Some((row, col))
    } else {
        None
    }
}

/// `mission_score_accumulate` 004b76e0 scoring formula:
/// objective-lane depletion x 100 + high-priority target kills x 20
/// + ordinary bad-team kills x 10 - fratricide x 100, clamped to zero from
/// below, plus 2000 on a win. The
/// mission-target input is the global objective-lane depletion
/// (`DAT_00460b30 - DAT_00460b28`), not elapsed time and not only the local
/// player's per-player objective counter. The score is zeroed entirely when
/// the command/cheat counter is nonzero.
///
/// Multiplayer and playback runs never reach this function in the oracle
/// (early return, no career writes at all) - that gate belongs to the
/// caller, not the formula.
pub fn mission_score(
    mission_target_kills: u32,
    target_kills: u32,
    other_kills: u32,
    fratricide: u32,
    win: bool,
    cheat_counter: u32,
) -> u32 {
    if cheat_counter != 0 {
        return 0;
    }
    let raw = mission_target_kills as i64 * 100 + target_kills as i64 * 20
        + other_kills as i64 * 10 - fratricide as i64 * 100;
    let clamped = raw.max(0) as u32;
    clamped + if win { 2000 } else { 0 }
}

/// Exact dynamic rank strings of the retail `>SERV` menu record. Index 0 is
/// the no-promotion rank; the oracle W variable indexes this table directly.
pub const SERVICE_RANK_NAMES: [&str; 5] = [
    "Warrant Officer",
    "Chief Warrant Officer-2",
    "Chief Warrant Officer-3",
    "Chief Warrant Officer-4",
    "Master Warrant Officer-5",
];

/// Aviator-badge strings of the retail `>SERV` menu record. Badge index 0 is
/// no badge: the MNU emits one of these strings only for nonzero U.
pub const SERVICE_AVIATOR_BADGE_NAMES: [Option<&str>; 4] = [
    None,
    Some("Army Aviator"),
    Some("Senior Aviator"),
    Some("Master Aviator"),
];

/// Oracle service-rank index W:
/// `(count > 15) + (count > 25) + (count > 49) + (count > 63)`.
/// The strict comparisons are intentional: mission counts 15/25/49/63 do not
/// promote, while 16/26/50/64 do.
pub fn service_rank_index(beaten_missions: u32) -> u8 {
    u8::from(beaten_missions > 15)
        + u8::from(beaten_missions > 25)
        + u8::from(beaten_missions > 49)
        + u8::from(beaten_missions > 63)
}

/// Oracle aviator-badge index U:
/// `(count > 6) + (count > 37) + (count > 79)`.
/// The strict comparisons are intentional: mission counts 6/37/79 do not
/// award the next badge, while 7/38/80 do.
pub fn service_aviator_badge_index(beaten_missions: u32) -> u8 {
    u8::from(beaten_missions > 6)
        + u8::from(beaten_missions > 37)
        + u8::from(beaten_missions > 79)
}

/// Grid mission classification for the service record. `combat_or_other` is
/// the MNU's "Successful Combat Missions" number even though the oracle
/// classification literally puts every beaten byte outside row 1 columns 1-8
/// into that bucket (including special-operations column 0 and unused column
/// 9 positions).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceMissionCounts {
    pub total_beaten: u32,
    pub training: u32,
    pub combat_or_other: u32,
}

/// Count 'b' bytes across the complete 10x10 pilot grid exactly as the
/// oracle `>SERV` dispatcher does. Row 1 columns 1-8 inclusive are training;
/// every other beaten grid byte is combat/other. Bytes other than 'b' do not
/// count in either bucket.
pub fn service_mission_counts(grid: &[u8; GRID_LEN]) -> ServiceMissionCounts {
    let mut training = 0;
    let mut combat_or_other = 0;
    for row in 0..GRID_ROWS {
        for col in 0..GRID_COLS {
            if grid[row * GRID_COLS + col] == GRID_BEATEN {
                if row == 1 && col != 0 && col < 9 {
                    training += 1;
                } else {
                    combat_or_other += 1;
                }
            }
        }
    }
    ServiceMissionCounts {
        total_beaten: training + combat_or_other,
        training,
        combat_or_other,
    }
}

/// Flight time broken down the same way as the oracle `|##` formatter. The
/// input is the career flight-tick dword in 60hz master ticks; fractional
/// seconds are discarded only after the tick count is converted to whole
/// seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlightTime {
    pub ticks: u32,
    pub total_seconds: u32,
    pub hours: u32,
    pub minutes: u8,
    pub seconds: u8,
}

impl FlightTime {
    pub fn from_ticks(ticks: u32) -> Self {
        let total_seconds = ticks / crate::TICK_HZ;
        Self {
            ticks,
            total_seconds,
            hours: total_seconds / 3600,
            minutes: ((total_seconds / 60) % 60) as u8,
            seconds: (total_seconds % 60) as u8,
        }
    }
}

/// Display-ready computation result for the service-record screen. Dynamic
/// MNU bindings map as follows: training missions -> `|#a0`, combat missions
/// -> `|#b0`, confirmed targets -> `|#t0`, total score -> `|#s0`, and the raw
/// 60hz `flight_ticks` value -> `|##` (the formatter performs the h:m:s
/// conversion). Rank and badge indices are the oracle W/U variables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceRecord {
    pub beaten_missions: u32,
    pub training_missions: u32,
    pub combat_missions: u32,
    pub rank_index: u8,
    pub aviator_badge_index: u8,
    pub flight_ticks: u32,
    pub flight_time: FlightTime,
    pub confirmed_targets: u32,
    pub total_score: u32,
}

impl ServiceRecord {
    /// Exact rank string indexed by the computed W value.
    pub fn rank_name(&self) -> &'static str {
        SERVICE_RANK_NAMES[self.rank_index as usize]
    }

    /// Exact badge string indexed by the computed U value, or `None` for
    /// U=0 - the retail MNU displays no badge line in that case.
    pub fn aviator_badge_name(&self) -> Option<&'static str> {
        SERVICE_AVIATOR_BADGE_NAMES[self.aviator_badge_index as usize]
    }
}

/// Compute one pilot's service record from the selected 100-byte campaign
/// grid plus that pilot's three career counter values. Argument order matches
/// their order in `C3.NAM`: score, flight ticks, kills.
pub fn service_record_from_stats(
    grid: &[u8; GRID_LEN],
    career_score: u32,
    career_flight_ticks: u32,
    career_kills: u32,
) -> ServiceRecord {
    let counts = service_mission_counts(grid);
    ServiceRecord {
        beaten_missions: counts.total_beaten,
        training_missions: counts.training,
        combat_missions: counts.combat_or_other,
        rank_index: service_rank_index(counts.total_beaten),
        aviator_badge_index: service_aviator_badge_index(counts.total_beaten),
        flight_ticks: career_flight_ticks,
        flight_time: FlightTime::from_ticks(career_flight_ticks),
        confirmed_targets: career_kills,
        total_score: career_score,
    }
}

/// Compute a service record from a selected pilot grid plus the three
/// per-pilot career arrays without requiring a whole `CareerImage`. This is
/// the low-level integration seam for hosts that mirror the oracle's arrays
/// as separate state. All array indexing uses `pilot` and therefore expects
/// a valid oracle roster slot 0..10.
pub fn service_record_from_career_arrays(
    pilot: usize,
    grid: &[u8; GRID_LEN],
    career_score: &[u32; PILOT_SLOTS],
    career_flight_ticks: &[u32; PILOT_SLOTS],
    career_kills: &[u32; PILOT_SLOTS],
) -> ServiceRecord {
    service_record_from_stats(
        grid,
        career_score[pilot],
        career_flight_ticks[pilot],
        career_kills[pilot],
    )
}

/// Compute the service record for one pilot slot of a career image. Like the
/// other pilot-indexed accessors, this expects a valid oracle roster slot
/// 0..10 and panics through indexing if given an out-of-range slot.
pub fn service_record_for_pilot(image: &CareerImage, pilot: usize) -> ServiceRecord {
    service_record_from_career_arrays(
        pilot,
        &image.grids[pilot],
        &image.career_score,
        &image.career_flight_ticks,
        &image.career_kills,
    )
}

/// Compute the service record for the image's selected pilot.
pub fn service_record_for_selected_pilot(image: &CareerImage) -> ServiceRecord {
    service_record_for_pilot(image, image.selected_pilot as usize)
}

/// The 1748-byte pilot/career/menu-state image (`C3.NAM`). Exact oracle
/// file layout, little-endian, no header or checksum:
///
/// ```text
/// 0x000  u32        selected pilot index (clamped to 0 if > 9 on load)
/// 0x004  u32 x 3    runtime menu scratch dwords (uninitialized garbage in
///                   the shipped file - preserved here as plain data)
/// 0x010  10 x 12    pilot names, left-aligned, 0x1e fill after the text
/// 0x088  10 x 10    mission-menu cursor table (screen rows x pilots)
/// 0x0ec  10 x 100   campaign grids, one per pilot, row-major
/// 0x4d4  5 x 20     modem phonebook
/// 0x538  u32 x 10   menu-state/cursor dwords
/// 0x560  9 x 28     chat macros F1-F9
/// 0x65c  u32 x 10   career score per pilot
/// 0x684  u32 x 10   career flight ticks per pilot
/// 0x6ac  u32 x 10   career kills per pilot (ends exactly at 0x6d4)
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CareerImage {
    pub selected_pilot: u32,
    pub scratch: [u32; 3],
    pub pilot_names: [[u8; PILOT_NAME_LEN]; PILOT_SLOTS],
    pub cursor_table: [[u8; 10]; 10],
    pub grids: [[u8; GRID_LEN]; PILOT_SLOTS],
    pub phonebook: [[u8; 20]; 5],
    pub menu_state: [u32; 10],
    pub chat_macros: [[u8; 28]; 9],
    pub career_score: [u32; PILOT_SLOTS],
    pub career_flight_ticks: [u32; PILOT_SLOTS],
    pub career_kills: [u32; PILOT_SLOTS],
}

impl CareerImage {
    /// Clean-slate image used when no `C3.NAM` exists: empty 0x1e-filled
    /// names, every pilot grid in the `pilot_record_reset` pattern, all
    /// counters zero.
    pub fn new() -> Self {
        Self {
            selected_pilot: 0,
            scratch: [0; 3],
            pilot_names: [[STRING_FILL; PILOT_NAME_LEN]; PILOT_SLOTS],
            cursor_table: [[0; 10]; 10],
            grids: [reset_grid(); PILOT_SLOTS],
            phonebook: [[STRING_FILL; 20]; 5],
            menu_state: [0; 10],
            chat_macros: [[STRING_FILL; 28]; 9],
            career_score: [0; PILOT_SLOTS],
            career_flight_ticks: [0; PILOT_SLOTS],
            career_kills: [0; PILOT_SLOTS],
        }
    }

    /// Startup load: accepted only when the file is exactly 1748 bytes.
    /// The selected pilot index is clamped to 0 when out of range.
    pub fn load(data: &[u8]) -> Option<Self> {
        if data.len() != CAREER_IMAGE_LEN {
            return None;
        }
        let u32_at = |offset: usize| -> u32 {
            u32::from_le_bytes([
                data[offset],
                data[offset + 1],
                data[offset + 2],
                data[offset + 3],
            ])
        };
        let mut image = Self::new();
        image.selected_pilot = u32_at(SELECTED_PILOT_OFFSET);
        if image.selected_pilot > 9 {
            image.selected_pilot = 0;
        }
        image.scratch = [
            u32_at(SCRATCH_OFFSET),
            u32_at(SCRATCH_OFFSET + 4),
            u32_at(SCRATCH_OFFSET + 8),
        ];
        for slot in 0..PILOT_SLOTS {
            let start = PILOT_NAMES_OFFSET + slot * PILOT_NAME_LEN;
            image.pilot_names[slot].copy_from_slice(&data[start..start + PILOT_NAME_LEN]);
        }
        for row in 0..10 {
            let start = CURSOR_TABLE_OFFSET + row * 10;
            image.cursor_table[row].copy_from_slice(&data[start..start + 10]);
        }
        for slot in 0..PILOT_SLOTS {
            let start = GRIDS_OFFSET + slot * GRID_LEN;
            image.grids[slot].copy_from_slice(&data[start..start + GRID_LEN]);
        }
        for entry in 0..5 {
            let start = PHONEBOOK_OFFSET + entry * 20;
            image.phonebook[entry].copy_from_slice(&data[start..start + 20]);
        }
        for index in 0..10 {
            image.menu_state[index] = u32_at(MENU_STATE_OFFSET + index * 4);
        }
        for entry in 0..9 {
            let start = CHAT_MACROS_OFFSET + entry * 28;
            image.chat_macros[entry].copy_from_slice(&data[start..start + 28]);
        }
        for slot in 0..PILOT_SLOTS {
            image.career_score[slot] = u32_at(CAREER_SCORE_OFFSET + slot * 4);
            image.career_flight_ticks[slot] = u32_at(CAREER_FLIGHT_TICKS_OFFSET + slot * 4);
            image.career_kills[slot] = u32_at(CAREER_KILLS_OFFSET + slot * 4);
        }
        Some(image)
    }

    /// Whole-image serialization at the exact oracle offsets. Fixed-width
    /// fields are always written at full width.
    pub fn serialize(&self) -> [u8; CAREER_IMAGE_LEN] {
        let mut out = [0u8; CAREER_IMAGE_LEN];
        let put_u32 = |out: &mut [u8; CAREER_IMAGE_LEN], offset: usize, value: u32| {
            out[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        };
        put_u32(&mut out, SELECTED_PILOT_OFFSET, self.selected_pilot);
        for (index, value) in self.scratch.iter().enumerate() {
            put_u32(&mut out, SCRATCH_OFFSET + index * 4, *value);
        }
        for slot in 0..PILOT_SLOTS {
            let start = PILOT_NAMES_OFFSET + slot * PILOT_NAME_LEN;
            out[start..start + PILOT_NAME_LEN].copy_from_slice(&self.pilot_names[slot]);
        }
        for row in 0..10 {
            let start = CURSOR_TABLE_OFFSET + row * 10;
            out[start..start + 10].copy_from_slice(&self.cursor_table[row]);
        }
        for slot in 0..PILOT_SLOTS {
            let start = GRIDS_OFFSET + slot * GRID_LEN;
            out[start..start + GRID_LEN].copy_from_slice(&self.grids[slot]);
        }
        for entry in 0..5 {
            let start = PHONEBOOK_OFFSET + entry * 20;
            out[start..start + 20].copy_from_slice(&self.phonebook[entry]);
        }
        for index in 0..10 {
            put_u32(&mut out, MENU_STATE_OFFSET + index * 4, self.menu_state[index]);
        }
        for entry in 0..9 {
            let start = CHAT_MACROS_OFFSET + entry * 28;
            out[start..start + 28].copy_from_slice(&self.chat_macros[entry]);
        }
        for slot in 0..PILOT_SLOTS {
            put_u32(&mut out, CAREER_SCORE_OFFSET + slot * 4, self.career_score[slot]);
            put_u32(&mut out, CAREER_FLIGHT_TICKS_OFFSET + slot * 4, self.career_flight_ticks[slot]);
            put_u32(&mut out, CAREER_KILLS_OFFSET + slot * 4, self.career_kills[slot]);
        }
        out
    }

    /// Decode a pilot name for display: bytes up to the first 0x1e fill or
    /// NUL, lossy. An all-fill slot is the empty/inactive name.
    pub fn pilot_name(&self, slot: usize) -> String {
        let raw = &self.pilot_names[slot];
        let end = raw
            .iter()
            .position(|&byte| byte == STRING_FILL || byte == 0)
            .unwrap_or(PILOT_NAME_LEN);
        String::from_utf8_lossy(&raw[..end]).into_owned()
    }

    /// Write a pilot name left-aligned with 0x1e fill after the text,
    /// truncated to the fixed 12-byte slot.
    pub fn set_pilot_name(&mut self, slot: usize, name: &[u8]) {
        let mut slot_bytes = [STRING_FILL; PILOT_NAME_LEN];
        let count = name.len().min(PILOT_NAME_LEN);
        slot_bytes[..count].copy_from_slice(&name[..count]);
        self.pilot_names[slot] = slot_bytes;
    }

    /// `pilot_record_reset` 004c1930: career stats cleared and the grid
    /// restored to the 'g'-filled / column-8-locked pattern.
    pub fn reset_pilot(&mut self, slot: usize) {
        self.career_score[slot] = 0;
        self.career_flight_ticks[slot] = 0;
        self.career_kills[slot] = 0;
        self.grids[slot] = reset_grid();
    }

    /// `pilot_name_edit_commit` 004c122c semantics: accepting the line
    /// editor writes the name and then resets the pilot record - a renamed
    /// pilot starts a fresh career.
    pub fn commit_pilot_name(&mut self, slot: usize, name: &[u8]) {
        self.set_pilot_name(slot, name);
        self.reset_pilot(slot);
    }

    /// The grid byte consulted by the mission launcher and the `|cXY`
    /// color escapes; the launcher refuses missions whose byte is 'o'.
    pub fn grid_byte(&self, pilot: usize, row: usize, col: usize) -> u8 {
        self.grids[pilot][row * GRID_COLS + col]
    }

    /// Single-player win write of `mission_score_accumulate` 004b76e0: the
    /// flown mission's grid byte is set to 'b' - not gated by the cheat
    /// counter, unlike the score - and the availability scan re-runs so a
    /// freshly unlocked column 8 converts 'o' to 'g'.
    pub fn mark_mission_beaten(&mut self, pilot: usize, row: usize, col: usize) {
        self.grids[pilot][row * GRID_COLS + col] = GRID_BEATEN;
        campaign_grid_update(&mut self.grids[pilot]);
    }

    /// Career totals accumulate unconditionally on mission end: score,
    /// flight ticks, and kills add onto the selected pilot's dwords.
    pub fn accumulate_career(
        &mut self,
        pilot: usize,
        score: u32,
        flight_ticks: u32,
        kills: u32,
    ) {
        self.career_score[pilot] = self.career_score[pilot].saturating_add(score);
        self.career_flight_ticks[pilot] =
            self.career_flight_ticks[pilot].saturating_add(flight_ticks);
        self.career_kills[pilot] = self.career_kills[pilot].saturating_add(kills);
    }
}

impl Default for CareerImage {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preference_defaults_match_oracle_init() {
        let block = PreferenceBlock::oracle_defaults();
        let expected: [(usize, u8); 8] =
            [(3, 1), (4, 2), (7, 5), (12, 2), (13, 2), (15, 2), (26, 3), (39, 3)];
        for (index, value) in expected {
            assert_eq!(block.bytes[index], value, "index {index}");
        }
        let nonzero: usize = block.bytes.iter().filter(|&&b| b != 0).count();
        assert_eq!(nonzero, expected.len());
    }

    #[test]
    fn preference_load_overlays_short_file_onto_defaults() {
        // Synthetic 8-byte file: overrides only the leading bytes.
        let file = [0xaa, 0xbb, 0xcc, 0x09, 0x08, 0x07, 0x06, 0x05];
        let block = PreferenceBlock::load(&file).unwrap();
        assert_eq!(&block.bytes[..8], &file);
        // Tail bytes keep oracle defaults: index 12 stays 2, 39 stays 3.
        assert_eq!(block.bytes[12], 2);
        assert_eq!(block.bytes[39], 3);
        assert_eq!(block.bytes[40], 0);
    }

    #[test]
    fn preference_load_clears_edit_menu_enable_bit0() {
        let mut file = [0u8; 64];
        file[PREF_EDIT_MENU_ENABLE_INDEX] = 0xff;
        let block = PreferenceBlock::load(&file).unwrap();
        assert_eq!(block.bytes[PREF_EDIT_MENU_ENABLE_INDEX], 0xfe);
    }

    #[test]
    fn preference_load_accepts_empty_and_full_sizes() {
        assert!(PreferenceBlock::load(&[]).is_some());
        assert_eq!(
            PreferenceBlock::load(&[0u8; 64]).unwrap().bytes[PREF_EDIT_MENU_ENABLE_INDEX],
            0
        );
    }

    #[test]
    fn preference_load_rejects_oversize() {
        assert!(PreferenceBlock::load(&[0u8; 65]).is_none());
    }

    #[test]
    fn preference_volume_rows_expose_oracle_indices_and_cycle_zero_to_seven() {
        let mut block = PreferenceBlock::oracle_defaults();
        assert_eq!(block.sound_volume_index(), 5);
        assert_eq!(block.in_game_music_index(), 2);
        assert_eq!(block.menu_music_index(), 3);

        block.cycle_sound_volume(true);
        assert_eq!(block.sound_volume_index(), 6);
        block.cycle_sound_volume(true);
        assert_eq!(block.sound_volume_index(), 7);
        block.cycle_sound_volume(true);
        assert_eq!(block.sound_volume_index(), 0);
        block.cycle_sound_volume(false);
        assert_eq!(block.sound_volume_index(), 7);

        block.bytes[PREF_IN_GAME_MUSIC_INDEX] = 0;
        block.cycle_in_game_music(false);
        assert_eq!(block.in_game_music_index(), 7);
        block.bytes[PREF_MENU_MUSIC_INDEX] = 7;
        block.cycle_menu_music(true);
        assert_eq!(block.menu_music_index(), 0);
    }

    #[test]
    fn career_image_rejects_wrong_size() {
        assert!(CareerImage::load(&[0u8; 1747]).is_none());
        assert!(CareerImage::load(&[0u8; 1749]).is_none());
        assert!(CareerImage::load(&[]).is_none());
    }

    #[test]
    fn career_image_round_trip() {
        let mut image = CareerImage::new();
        image.selected_pilot = 4;
        image.scratch = [0xdeadbeef, 1, 2];
        image.set_pilot_name(0, b"Testpilot");
        image.set_pilot_name(4, b"ExactTwelveB");
        image.phonebook[0][..8].copy_from_slice(b"555-1212");
        image.menu_state[3] = 77;
        image.chat_macros[1][..8].copy_from_slice(b"Cover me");
        image.career_score[4] = 12345;
        image.career_flight_ticks[4] = 6789;
        image.career_kills[4] = 42;
        image.mark_mission_beaten(4, 1, 1);

        let bytes = image.serialize();
        assert_eq!(bytes.len(), CAREER_IMAGE_LEN);
        let loaded = CareerImage::load(&bytes).unwrap();
        assert_eq!(loaded, image);
    }

    #[test]
    fn career_image_clamps_out_of_range_selection() {
        let mut bytes = CareerImage::new().serialize();
        bytes[0..4].copy_from_slice(&10u32.to_le_bytes());
        assert_eq!(CareerImage::load(&bytes).unwrap().selected_pilot, 0);
        bytes[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(CareerImage::load(&bytes).unwrap().selected_pilot, 0);
        bytes[0..4].copy_from_slice(&9u32.to_le_bytes());
        assert_eq!(CareerImage::load(&bytes).unwrap().selected_pilot, 9);
    }

    #[test]
    fn career_image_layout_offsets_exact() {
        let mut image = CareerImage::new();
        image.career_kills[9] = 0x11223344;
        let bytes = image.serialize();
        // Final dword of the image: pilot 9 kills ends exactly at 0x6d4.
        assert_eq!(&bytes[0x6d0..0x6d4], &0x11223344u32.to_le_bytes());
        // Score of pilot 0 sits at 0x65c.
        image.career_score[0] = 5;
        let bytes = image.serialize();
        assert_eq!(&bytes[0x65c..0x660], &5u32.to_le_bytes());
    }

    #[test]
    fn reset_grid_lock_pattern() {
        let grid = reset_grid();
        for row in 0..GRID_ROWS {
            for col in 0..GRID_COLS {
                let byte = grid[row * GRID_COLS + col];
                if col == 8 && row != 1 {
                    assert_eq!(byte, GRID_LOCKED, "row {row} col {col}");
                } else {
                    assert_eq!(byte, GRID_AVAILABLE, "row {row} col {col}");
                }
            }
        }
    }

    #[test]
    fn reset_pilot_clears_stats_and_restores_grid() {
        let mut image = CareerImage::new();
        image.career_score[2] = 9000;
        image.career_kills[2] = 30;
        image.grids[2][0] = GRID_BEATEN;
        image.reset_pilot(2);
        assert_eq!(image.career_score[2], 0);
        assert_eq!(image.career_kills[2], 0);
        assert_eq!(image.grids[2], reset_grid());
    }

    #[test]
    fn grid_update_unlocks_column8_only_when_row_beaten() {
        let mut grid = reset_grid();
        // Fresh grid: scan stalls at column 1 ('g'), column 8 stays locked.
        campaign_grid_update(&mut grid);
        assert_eq!(grid[8], GRID_LOCKED);
        // Beat columns 1-7 of row 0: the scan reaches the 'o' at column 8
        // and converts it.
        for col in 1..8 {
            grid[col] = GRID_BEATEN;
        }
        campaign_grid_update(&mut grid);
        assert_eq!(grid[8], GRID_AVAILABLE);
        // Row 2 untouched: still locked.
        assert_eq!(grid[2 * GRID_COLS + 8], GRID_LOCKED);
    }

    #[test]
    fn grid_update_stops_at_first_available_column() {
        let mut grid = reset_grid();
        // Only column 1 beaten: scan stops at the 'g' in column 2 - column
        // 8 remains locked even though progression has begun.
        grid[1] = GRID_BEATEN;
        campaign_grid_update(&mut grid);
        assert_eq!(grid[8], GRID_LOCKED);
        assert_eq!(grid[2], GRID_AVAILABLE);
    }

    #[test]
    fn grid_update_never_scans_column0() {
        let mut grid = reset_grid();
        grid[0] = GRID_LOCKED;
        campaign_grid_update(&mut grid);
        // Column 0 is outside the scan even when vandalized.
        assert_eq!(grid[0], GRID_LOCKED);
    }

    #[test]
    fn mark_mission_beaten_writes_and_rescans() {
        let mut image = CareerImage::new();
        for col in 1..8 {
            image.mark_mission_beaten(0, 0, col);
        }
        assert_eq!(image.grid_byte(0, 0, 8), GRID_AVAILABLE);
        image.mark_mission_beaten(0, 0, 8);
        assert_eq!(image.grid_byte(0, 0, 8), GRID_BEATEN);
    }

    #[test]
    fn mission_grid_position_parsing() {
        assert_eq!(mission_grid_position("c1m1"), Some((1, 1)));
        assert_eq!(mission_grid_position("C2M8"), Some((2, 8)));
        assert_eq!(mission_grid_position("c0m8"), Some((0, 8)));
        assert_eq!(mission_grid_position("c1m0"), Some((1, 0)));
        assert_eq!(mission_grid_position("MP01"), None);
        assert_eq!(mission_grid_position("c1m"), None);
        assert_eq!(mission_grid_position("c1m10"), None);
        assert_eq!(mission_grid_position("x1m1"), None);
    }

    #[test]
    fn pilot_name_fill_semantics() {
        let mut image = CareerImage::new();
        assert_eq!(image.pilot_name(0), "");
        image.set_pilot_name(0, b"Stinger");
        assert_eq!(image.pilot_name(0), "Stinger");
        assert_eq!(image.pilot_names[0][7], STRING_FILL);
        assert_eq!(image.pilot_names[0][11], STRING_FILL);
        // Over-long names truncate to the slot width with no fill tail.
        image.set_pilot_name(1, b"ThisNameIsWayTooLong");
        assert_eq!(image.pilot_name(1), "ThisNameIsWa");
        // Committing a name resets the record.
        image.career_score[2] = 500;
        image.commit_pilot_name(2, b"Newbie");
        assert_eq!(image.pilot_name(2), "Newbie");
        assert_eq!(image.career_score[2], 0);
        assert_eq!(image.grids[2], reset_grid());
    }

    #[test]
    fn mission_score_formula() {
        // objective depletion*100 + high-priority targets*20 + ordinary
        // bad-team kills*10 - fratricide*100, clamped, +2000 win.
        assert_eq!(mission_score(10, 3, 2, 0, false, 0), 1000 + 60 + 20);
        assert_eq!(mission_score(10, 3, 2, 0, true, 0), 1000 + 60 + 20 + 2000);
        // Fratricide drives the total negative: clamped to zero, win bonus
        // still applies on top.
        assert_eq!(mission_score(0, 0, 0, 5, false, 0), 0);
        assert_eq!(mission_score(0, 0, 0, 5, true, 0), 2000);
        // Any nonzero cheat counter zeroes the entire score.
        assert_eq!(mission_score(10, 3, 2, 0, true, 1), 0);
    }

    #[test]
    fn accumulate_career_adds_totals() {
        let mut image = CareerImage::new();
        image.accumulate_career(1, 100, 60, 2);
        image.accumulate_career(1, 50, 30, 1);
        assert_eq!(image.career_score[1], 150);
        assert_eq!(image.career_flight_ticks[1], 90);
        assert_eq!(image.career_kills[1], 3);
        assert_eq!(image.career_score[0], 0);
    }

    #[test]
    fn service_mission_counts_use_oracle_grid_classification() {
        let mut grid = reset_grid();
        // Row 1 columns 1-8 inclusive are the training bucket - including
        // columns 7/8 even though the retail training menu uses only 1-6.
        for col in 1..=8 {
            grid[GRID_COLS + col] = GRID_BEATEN;
        }
        // Everything else beaten is combat/other, including row-1 columns
        // 0/9 and special-operations column 0 of the other rows.
        for (row, col) in [(1, 0), (1, 9), (0, 0), (0, 9), (2, 5), (9, 9)] {
            grid[row * GRID_COLS + col] = GRID_BEATEN;
        }
        // Available, locked, and even non-oracle garbage bytes do not count.
        grid[3 * GRID_COLS + 3] = b'x';

        let counts = service_mission_counts(&grid);
        assert_eq!(counts.training, 8);
        assert_eq!(counts.combat_or_other, 6);
        assert_eq!(counts.total_beaten, 14);
    }

    #[test]
    fn service_rank_thresholds_are_strictly_greater_than_oracle_constants() {
        let cases = [
            (0, 0),
            (15, 0),
            (16, 1),
            (25, 1),
            (26, 2),
            (49, 2),
            (50, 3),
            (63, 3),
            (64, 4),
            (100, 4),
        ];
        for (count, expected) in cases {
            assert_eq!(service_rank_index(count), expected, "count {count}");
        }
    }

    #[test]
    fn service_badge_thresholds_are_strictly_greater_than_oracle_constants() {
        let cases = [
            (0, 0),
            (6, 0),
            (7, 1),
            (37, 1),
            (38, 2),
            (79, 2),
            (80, 3),
            (100, 3),
        ];
        for (count, expected) in cases {
            assert_eq!(
                service_aviator_badge_index(count),
                expected,
                "count {count}"
            );
        }
    }

    #[test]
    fn service_display_tables_match_retail_mnu_strings() {
        assert_eq!(
            SERVICE_RANK_NAMES,
            [
                "Warrant Officer",
                "Chief Warrant Officer-2",
                "Chief Warrant Officer-3",
                "Chief Warrant Officer-4",
                "Master Warrant Officer-5",
            ]
        );
        assert_eq!(
            SERVICE_AVIATOR_BADGE_NAMES,
            [
                None,
                Some("Army Aviator"),
                Some("Senior Aviator"),
                Some("Master Aviator"),
            ]
        );
    }

    #[test]
    fn flight_time_breakdown_converts_raw_60hz_ticks() {
        assert_eq!(FlightTime::from_ticks(59).total_seconds, 0);
        assert_eq!(FlightTime::from_ticks(60).total_seconds, 1);

        let total_seconds = 3 * 3600 + 2 * 60 + 1;
        let time = FlightTime::from_ticks(total_seconds * 60 + 59);
        assert_eq!(time.total_seconds, total_seconds);
        assert_eq!(time.hours, 3);
        assert_eq!(time.minutes, 2);
        assert_eq!(time.seconds, 1);
    }

    #[test]
    fn service_record_combines_grid_counts_and_career_totals() {
        let mut grid = reset_grid();
        // Eight training plus eight combat/other beaten bytes = 16 total:
        // rank index 1 and badge index 1 exactly at the first boundaries.
        for col in 1..=8 {
            grid[GRID_COLS + col] = GRID_BEATEN;
            grid[col - 1] = GRID_BEATEN;
        }
        let ticks = (3 * 3600 + 2 * 60 + 1) * 60 + 59;
        let record = service_record_from_stats(&grid, 12345, ticks, 42);

        assert_eq!(record.beaten_missions, 16);
        assert_eq!(record.training_missions, 8);
        assert_eq!(record.combat_missions, 8);
        assert_eq!(record.rank_index, 1);
        assert_eq!(record.rank_name(), "Chief Warrant Officer-2");
        assert_eq!(record.aviator_badge_index, 1);
        assert_eq!(record.aviator_badge_name(), Some("Army Aviator"));
        assert_eq!(record.flight_ticks, ticks);
        assert_eq!(record.flight_time.hours, 3);
        assert_eq!(record.flight_time.minutes, 2);
        assert_eq!(record.flight_time.seconds, 1);
        assert_eq!(record.confirmed_targets, 42);
        assert_eq!(record.total_score, 12345);
    }

    #[test]
    fn service_record_uses_selected_career_image_slot() {
        let mut image = CareerImage::new();
        image.selected_pilot = 2;
        image.grids[2][GRID_COLS + 1] = GRID_BEATEN;
        image.grids[2][0] = GRID_BEATEN;
        image.career_score[2] = 777;
        image.career_flight_ticks[2] = 60 * 61;
        image.career_kills[2] = 9;
        image.career_score[3] = 99999;

        let record = service_record_for_pilot(&image, 2);
        assert_eq!(record.beaten_missions, 2);
        assert_eq!(record.training_missions, 1);
        assert_eq!(record.combat_missions, 1);
        assert_eq!(record.rank_index, 0);
        assert_eq!(record.rank_name(), "Warrant Officer");
        assert_eq!(record.aviator_badge_index, 0);
        assert_eq!(record.aviator_badge_name(), None);
        assert_eq!(record.total_score, 777);
        assert_eq!(record.flight_time.total_seconds, 61);
        assert_eq!(record.confirmed_targets, 9);
        assert_eq!(service_record_for_selected_pilot(&image), record);
        assert_eq!(
            service_record_from_career_arrays(
                2,
                &image.grids[2],
                &image.career_score,
                &image.career_flight_ticks,
                &image.career_kills,
            ),
            record
        );
    }

    #[test]
    fn service_record_master_badge_at_exact_strict_boundary() {
        let mut grid = [GRID_AVAILABLE; GRID_LEN];
        for index in 0..80 {
            grid[index] = GRID_BEATEN;
        }
        let record = service_record_from_stats(&grid, 0, 0, 0);
        assert_eq!(record.beaten_missions, 80);
        assert_eq!(record.aviator_badge_index, 3);
        assert_eq!(record.aviator_badge_name(), Some("Master Aviator"));

        // One fewer beaten byte remains at the previous badge because the
        // oracle comparison is count > 79, not count >= 79.
        grid[79] = GRID_AVAILABLE;
        let record = service_record_from_stats(&grid, 0, 0, 0);
        assert_eq!(record.beaten_missions, 79);
        assert_eq!(record.aviator_badge_index, 2);
        assert_eq!(record.aviator_badge_name(), Some("Senior Aviator"));
    }
}
