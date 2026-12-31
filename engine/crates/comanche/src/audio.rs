//! Audio asset decoding helpers for the rodio output path.
//!
//! Byte-verified format facts from `docs/specs/audio-assets-spec.md`:
//! - `.KDA` files are serialized native mono sample payloads: 16-byte
//!   `SAMP` header, unsigned 8-bit mono PCM (silence centre 0x80), rate
//!   shift byte at +0x0e classifying the source rate as roughly
//!   `44100 >> shift` Hz. ROTOR.KDA/DOOR.KDA/GEAR.KDA are shift 1 = 22050 Hz.
//! - `.WAV` members are RIFF PCM; readers must walk chunks rather than
//!   assume a fixed 44-byte header (WATEREXP.WAV has a `fact` chunk).

/// Menu-music volume table DAT_0040e22a, indexed by the menu-music volume
/// setting (initial index 3). Applied independently to the left and right
/// frontend WAV music voices.
pub const MENU_MUSIC_VOLUME: [u8; 8] = [0, 14, 20, 31, 45, 64, 90, 128];

/// Exact positional distance-volume lookup DAT_0040dcb4. Rows are sixteen
/// consecutive entries copied from the oracle table in
/// `docs/specs/audio-assets-spec.md` §6. These bytes are mixer control
/// values, not themselves a complete linear output-amplitude model.
pub const DISTANCE_VOLUME: [u8; 256] = [
    255, 239, 223, 210, 199, 189, 180, 172, 165, 158, 152, 147, 142, 137, 132, 128,
    124, 120, 117, 113, 110, 107, 104, 102, 99, 97, 94, 92, 90, 88, 86, 84,
    82, 80, 78, 77, 75, 74, 72, 71, 69, 68, 66, 65, 64, 63, 61, 60,
    59, 58, 57, 56, 55, 54, 53, 52, 51, 50, 50, 49, 48, 47, 46, 45,
    45, 44, 43, 43, 42, 41, 41, 40, 39, 39, 38, 37, 37, 36, 36, 35,
    35, 34, 34, 33, 33, 32, 32, 31, 31, 30, 30, 29, 29, 28, 28, 28,
    27, 27, 26, 26, 26, 25, 25, 24, 24, 24, 23, 23, 23, 22, 22, 22,
    21, 21, 21, 21, 20, 20, 20, 19, 19, 19, 19, 18, 18, 18, 18, 17,
    17, 17, 17, 16, 16, 16, 16, 15, 15, 15, 15, 15, 14, 14, 14, 14,
    13, 13, 13, 13, 13, 13, 12, 12, 12, 12, 12, 11, 11, 11, 11, 11,
    11, 10, 10, 10, 10, 10, 10, 10, 9, 9, 9, 9, 9, 9, 9, 8,
    8, 8, 8, 8, 8, 8, 8, 7, 7, 7, 7, 7, 7, 7, 7, 7,
    6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 5, 5, 5, 5, 5, 5,
    5, 5, 5, 5, 5, 5, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4,
    4, 4, 4, 4, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 3,
    3, 3, 3, 3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2,
];

/// Exact pan table DAT_0040b810 as stored in the oracle. Each pair is
/// `(right,left)` in normal stereo orientation; signed negative bytes are
/// deliberate phase inversion, especially around rear centre.
const PAN_TABLE_BYTES: [i8; 512] = [
    76, 76, 75, 76, 74, 77, 73, 78, 72, 79, 71, 80, 70, 81, 69, 82,
    68, 83, 67, 84, 66, 85, 65, 85, 64, 86, 63, 87, 62, 88, 61, 89,
    60, 90, 59, 91, 58, 91, 57, 92, 56, 93, 55, 94, 54, 95, 53, 95,
    51, 96, 50, 97, 49, 98, 48, 99, 47, 99, 46, 100, 45, 101, 44, 102,
    43, 103, 41, 103, 40, 104, 39, 105, 38, 106, 37, 107, 35, 107, 34, 108,
    33, 109, 32, 110, 31, 110, 29, 111, 28, 112, 27, 113, 25, 113, 24, 114,
    23, 115, 22, 116, 20, 116, 19, 117, 17, 118, 16, 119, 15, 119, 13, 120,
    12, 121, 10, 122, 9, 122, 8, 123, 6, 124, 5, 125, 3, 125, 2, 126,
    0, 127, -2, 126, -3, 125, -5, 125, -6, 124, -8, 123, -9, 122, -10, 122,
    -12, 121, -13, 120, -15, 119, -16, 119, -17, 118, -19, 117, -20, 116, -22, 116,
    -23, 115, -24, 114, -25, 113, -27, 113, -28, 112, -29, 111, -31, 110, -32, 110,
    -33, 109, -34, 108, -35, 107, -37, 107, -38, 106, -39, 105, -40, 104, -41, 103,
    -43, 103, -44, 102, -45, 101, -46, 100, -47, 99, -48, 99, -49, 98, -50, 97,
    -51, 96, -53, 95, -54, 95, -55, 94, -56, 93, -57, 92, -58, 91, -59, 91,
    -60, 90, -61, 89, -62, 88, -63, 87, -64, 86, -65, 85, -66, 85, -67, 84,
    -68, 83, -69, 82, -70, 81, -71, 80, -72, 79, -73, 78, -74, 77, -75, 76,
    -76, 76, 76, -75, 77, -74, 78, -73, 79, -72, 80, -71, 81, -70, 82, -69,
    83, -68, 84, -67, 85, -66, 85, -65, 86, -64, 87, -63, 88, -62, 89, -61,
    90, -60, 91, -59, 91, -58, 92, -57, 93, -56, 94, -55, 95, -54, 95, -53,
    96, -51, 97, -50, 98, -49, 99, -48, 99, -47, 100, -46, 101, -45, 102, -44,
    103, -43, 103, -41, 104, -40, 105, -39, 106, -38, 107, -37, 107, -35, 108, -34,
    109, -33, 110, -32, 110, -31, 111, -29, 112, -28, 113, -27, 113, -25, 114, -24,
    115, -23, 116, -22, 116, -20, 117, -19, 118, -17, 119, -16, 119, -15, 120, -13,
    121, -12, 122, -10, 122, -9, 123, -8, 124, -6, 125, -5, 125, -3, 126, -2,
    127, 0, 126, 2, 125, 3, 125, 5, 124, 6, 123, 8, 122, 9, 122, 10,
    121, 12, 120, 13, 119, 15, 119, 16, 118, 17, 117, 19, 116, 20, 116, 22,
    115, 23, 114, 24, 113, 25, 113, 27, 112, 28, 111, 29, 110, 31, 110, 32,
    109, 33, 108, 34, 107, 35, 107, 37, 106, 38, 105, 39, 104, 40, 103, 41,
    103, 43, 102, 44, 101, 45, 100, 46, 99, 47, 99, 48, 98, 49, 97, 50,
    96, 51, 95, 53, 95, 54, 94, 55, 93, 56, 92, 57, 91, 58, 91, 59,
    90, 60, 89, 61, 88, 62, 87, 63, 86, 64, 85, 65, 85, 66, 84, 67,
    83, 68, 82, 69, 81, 70, 80, 71, 79, 72, 78, 73, 77, 74, 76, 75,
];

/// Left/right signed coefficients for one oracle pan byte, normalized to the
/// signed table domain. The returned order is `(left,right)` for rodio stereo.
#[cfg(test)]
pub fn pan_coefficients(pan: u8) -> (f32, f32) {
    let right = PAN_TABLE_BYTES[pan as usize * 2];
    let left = PAN_TABLE_BYTES[pan as usize * 2 + 1];
    (left as f32 / 127.0, right as f32 / 127.0)
}

/// Oracle scanner pan byte: object bearing minus camera yaw, top byte only.
///
/// Callers must pass the angle produced by oracle vector-angle service
/// `00453c63` with the exact register inputs each call site uses. The two
/// evidenced conventions differ:
///
/// - Persistent-loop scanner `004b2978` feeds `ecx = cam.x - obj.x`,
///   `eax = cam.z - obj.z` (both horizontal camera-minus-object deltas).
/// - One-shot positional service `0040db62`/`0040db7e` feeds
///   `ecx = cam.x - obj.x`, `eax = cam.alt - obj.alt`: the horizontal z
///   delta is consumed only by the distance fold and is clobbered before
///   the angle call, so the second angle input is the vertical separation.
///   This is byte-decoded call-site register state, not an inference.
pub fn positional_pan_byte(object_bearing: u32, camera_yaw: u32) -> u8 {
    (object_bearing.wrapping_sub(camera_yaw) >> 24) as u8
}

/// Apply the oracle stereo coefficients to mono PCM, returning interleaved
/// left/right samples. Negative coefficients remain phase inversion.
#[cfg(test)]
pub fn pan_mono_samples(samples: &[f32], pan: u8) -> Vec<f32> {
    let (left, right) = pan_coefficients(pan);
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &sample in samples {
        out.push(sample * left);
        out.push(sample * right);
    }
    out
}

/// Byte-exact mixer amplitude for one channel, decoded from `00401ded`.
/// The volume byte is first shifted right by the sample scaling byte plus
/// one; stock `.KDA` and loader-converted WAV samples have scaling byte zero,
/// so full control volume `0xff` enters the pan multiply as `0x7f`. The
/// signed pan multiply is rounded by `+0x7f`, doubled in 16-bit wrapping
/// arithmetic, and the high byte selects a synthesized integer multiply.
/// Negative pan coefficients negate that byte before selecting the magnitude
/// template, producing the oracle's deliberate one-unit negative-side
/// asymmetry. The mixer accumulator is halved before its signed output clamp,
/// making the normalized coefficient `template / 256`.
pub fn oracle_mixer_channel_gain(volume: u8, pan_coefficient: i8) -> f32 {
    let scaled_volume = (volume >> 1) as i32;
    let product = pan_coefficient as i32 * scaled_volume;
    let mut ax = product as i16;
    ax = ax.wrapping_add(127);
    ax = ax.wrapping_add(ax);
    let negative = ax < 0;
    let mut magnitude = ((ax as u16) >> 8) as u8;
    if negative {
        magnitude = magnitude.wrapping_neg();
    }
    let signed = if negative {
        -(magnitude as i32)
    } else {
        magnitude as i32
    };
    signed as f32 / 256.0
}

/// Oracle stereo gains for a packed mixer control word. Unlike
/// `pan_coefficients`, these include the volume byte and the oracle mixer's
/// pre-pan volume shift/output scaling.
pub fn oracle_mixer_control_gains(control: u16) -> (f32, f32) {
    let pan = control as u8;
    let volume = (control >> 8) as u8;
    let right = PAN_TABLE_BYTES[pan as usize * 2];
    let left = PAN_TABLE_BYTES[pan as usize * 2 + 1];
    (
        oracle_mixer_channel_gain(volume, left),
        oracle_mixer_channel_gain(volume, right),
    )
}

/// Centered-pan oracle output coefficient for one packed mixer control word.
/// Most cockpit/radio prototype voices enter rodio as mono and therefore do
/// not consume the pan table directly; this scalar is the per-channel gain
/// they must use to remain on the byte-decoded oracle amplitude chain.
pub fn oracle_mixer_center_gain(control: u16) -> f32 {
    let (left, right) = oracle_mixer_control_gains(control);
    debug_assert_eq!(left, right);
    left
}

/// Oracle 0..=7 row conversion for the operating-system mixer volume paths.
/// At 0040ca10 the oracle zero-extends both the in-game music byte M and the
/// digitized-sound byte G, shifts each left by 13, and passes the resulting
/// unsigned 16-bit value to the Windows mixer-line setters. The line setter
/// clamps to `0..=0xffff`; corrupted preference bytes therefore still have
/// defined behavior even though BAR0 cycles only 0..=7.
pub fn oracle_os_mixer_volume_word(setting: u8) -> u16 {
    (setting as u32).saturating_mul(1 << 13).min(u32::from(u16::MAX)) as u16
}

/// Oracle in-game MIDI music gain. Unlike digitized sound, mission music was
/// rendered by the operating-system MIDI path: the oracle writes setting ×
/// 0x2000, clamped to the unsigned 16-bit Windows mixer range, into the synth
/// line.
pub fn in_game_music_output_gain(setting: u8) -> f32 {
    oracle_os_mixer_volume_word(setting) as f32 / f32::from(u16::MAX)
}

/// Menu digitized-music control byte selected by preference variable GA.
/// The oracle table is nonlinear and its maximum control byte is 0x80.
pub fn menu_music_volume_byte(index: u8) -> u8 {
    MENU_MUSIC_VOLUME[(index as usize).min(MENU_MUSIC_VOLUME.len() - 1)]
}

/// Inverse row index for one byte from the oracle eight-step digitized
/// volume table. Non-table host trim bytes report the nearest lower row so
/// direct scale-byte API users still get a defined UI value.
pub fn volume_scale_byte_index(scale: u8) -> u8 {
    MENU_MUSIC_VOLUME
        .iter()
        .position(|byte| *byte == scale)
        .or_else(|| {
            MENU_MUSIC_VOLUME
                .iter()
                .position(|byte| *byte > scale)
                .map(|index| index.saturating_sub(1))
        })
        .unwrap_or((MENU_MUSIC_VOLUME.len() - 1) as usize) as u8
}

/// Menu digitized-music output gain after the complete oracle sample-mixer
/// amplitude chain. The frontend voices are hard-panned, so the pan multiply
/// uses coefficient +127; the result already includes the pre-pan volume
/// shift, synthesized-coefficient rounding, and accumulator halving. Treating
/// the table byte as `byte/0x80` overestimates the default index-3 gain by
/// roughly four times.
pub fn menu_music_output_gain(index: u8) -> f32 {
    oracle_mixer_channel_gain(menu_music_volume_byte(index), 127)
}

/// Full-scale value of a host/oracle volume-control scale byte. The oracle's
/// digitized eight-step table reaches 0x80 at index 7, so 0x80 is the natural
/// identity scale when scaling another packed mixer volume byte.
pub const ORACLE_VOLUME_SCALE_FULL: u8 = 1 << 7;

/// Scale one packed-mixer volume byte by another control-scale byte before
/// the pan multiply. This deliberately happens in the oracle control domain:
/// the scaled byte is subsequently passed through `oracle_mixer_channel_gain`,
/// preserving the oracle's pre-pan shift and integer rounding instead of
/// applying a naive floating-point output multiplier. Full scale 0x80 is an
/// exact identity; zero is an exact mute. Truncating integer arithmetic is
/// used because the oracle mixer chain is integer control arithmetic rather
/// than an envelope of rounded floats.
pub fn scale_oracle_volume_byte(volume: u8, scale: u8) -> u8 {
    ((volume as u16 * scale as u16) / u16::from(ORACLE_VOLUME_SCALE_FULL)).min(u16::from(u8::MAX)) as u8
}

/// Scale the volume byte of a packed oracle mixer control word while leaving
/// its pan/control index byte unchanged.
pub fn scale_oracle_mixer_control(control: u16, scale: u8) -> u16 {
    let pan = u16::from(control as u8);
    let volume = (control >> 8) as u8;
    ((scale_oracle_volume_byte(volume, scale) as u16) << 8) | pan
}

/// Host routing category for digitized sound sources. The oracle exposes only
/// one sound-effects volume variable (G); it has no rotor/weapons/explosions/
/// speech sliders in `C3.SAV`. These categories are therefore routing seams
/// for host mixing controls, not invented oracle preferences. Every category
/// trim defaults to identity, making the aggregate behavior exactly the
/// single-master oracle model until a host UI explicitly exposes trims.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SfxCategory {
    Rotor,
    Weapons,
    Explosions,
    Speech,
    Effects,
}

impl SfxCategory {
    pub const COUNT: usize = 5;

    pub const fn index(self) -> usize {
        match self {
            Self::Rotor => 0,
            Self::Weapons => 1,
            Self::Explosions => 2,
            Self::Speech => 3,
            Self::Effects => 4,
        }
    }

    /// Category implied by the oracle numbered-sample table. The table itself
    /// is byte-verified; the grouping is host routing metadata layered over
    /// those asset identities.
    pub fn for_sound_number(number: u8) -> Self {
        match number {
            // Cockpit/external aircraft and vehicle propulsion loops.
            2 | 3 | 22 | 37 | 40 => Self::Rotor,
            // Direct weapon reports and powered ordnance loops.
            7 | 12 | 18 | 19 => Self::Weapons,
            // Impacts, blast/debris reports, and persistent fire.
            4 | 6 | 10 | 11 | 15 | 16 | 17 | 36 => Self::Explosions,
            // Copilot/base/kill/opposing-force/wingman voice lines.
            20 | 21 | 24..=35 | 38 => Self::Speech,
            _ => Self::Effects,
        }
    }

    /// Category implied by an asset filename for paths that do not carry a
    /// numbered-sound identity (notably serialized trigger/instructor audio).
    pub fn for_asset_name(name: &str) -> Self {
        let upper = name.to_ascii_uppercase();
        if upper.starts_with("INST")
            || upper.starts_with("CPLT")
            || upper.starts_with("BASE")
            || upper.starts_with("KILL")
            || upper.starts_with("OCV")
            || upper.starts_with("WING")
        {
            return Self::Speech;
        }
        if upper.contains("ROTOR")
            || upper.starts_with("INSIDE")
            || upper.starts_with("COMANCHE")
            || upper.starts_with("TRANLOOP")
            || upper.starts_with("TANK.")
        {
            return Self::Rotor;
        }
        if upper.starts_with("GUN")
            || upper.starts_with("CANNON")
            || upper.starts_with("MISSILE")
            || upper.starts_with("ARTIL")
        {
            return Self::Weapons;
        }
        if upper.contains("EXP")
            || upper.starts_with("TANKBOOM")
            || upper.starts_with("DEBRIS")
            || upper.starts_with("HITBYMIS")
            || upper.starts_with("FIRE")
        {
            return Self::Explosions;
        }
        Self::Effects
    }
}

/// Digitized-sound mixer control state. `master_volume` is the oracle's
/// single G-row operating-system mixer value (`index << 13`, clamped), which
/// is a linear post-mix output control rather than a packed per-voice byte.
/// `category_scales` are host-only trims keyed by `SfxCategory`; 0x80 is
/// identity. Category trims remain in packed-control-byte domain before the
/// byte-exact oracle pan/amplitude chain; the oracle master volume is then
/// applied to the resulting output coefficients, matching the oracle split
/// between its software voice mixer and the operating-system line volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SfxMixer {
    pub master_volume: u16,
    pub category_scales: [u8; SfxCategory::COUNT],
}

impl SfxMixer {
    /// Construct the single-master state for one BAR0 sound-volume index.
    /// Oracle evidence at 0040ca10 converts G exactly like M: index × 0x2000,
    /// clamped to the unsigned 16-bit Windows mixer range. Category trims are
    /// host extensions and start at identity.
    pub fn from_sound_volume_index(index: u8) -> Self {
        Self {
            master_volume: oracle_os_mixer_volume_word(index),
            category_scales: [ORACLE_VOLUME_SCALE_FULL; SfxCategory::COUNT],
        }
    }

    pub fn with_master_volume_index(mut self, index: u8) -> Self {
        self.master_volume = oracle_os_mixer_volume_word(index);
        self
    }

    pub fn with_category_scale(mut self, category: SfxCategory, scale: u8) -> Self {
        self.category_scales[category.index()] = scale.min(ORACLE_VOLUME_SCALE_FULL);
        self
    }

    /// Host UI-facing category trim in the same eight-step index domain as
    /// the oracle volume rows. This does not imply an oracle per-category
    /// preference exists; it is the control shape a host mixing UI can expose.
    pub fn with_category_index(self, category: SfxCategory, index: u8) -> Self {
        self.with_category_scale(category, menu_music_volume_byte(index))
    }

    pub fn category_scale(&self, category: SfxCategory) -> u8 {
        self.category_scales[category.index()]
    }

    pub fn master_gain(&self) -> f32 {
        self.master_volume as f32 / f32::from(u16::MAX)
    }

    /// Scale one positional/direct volume byte through only the host category
    /// trim. The G master deliberately does not participate here because the
    /// oracle applies G after software mixing as an OS line volume.
    pub fn scale_category_volume_byte(&self, volume: u8, category: SfxCategory) -> u8 {
        scale_oracle_volume_byte(volume, self.category_scale(category))
    }

    /// Scale the volume byte of a packed control word through only the host
    /// category trim, preserving pan and preserving the oracle chain input.
    pub fn category_control(&self, control: u16, category: SfxCategory) -> u16 {
        scale_oracle_mixer_control(control, self.category_scale(category))
    }

    /// Byte-exact stereo coefficients for one logical control word after the
    /// host category trim, the oracle amplitude chain, and the oracle G
    /// output-line scalar.
    pub fn output_control_gains(&self, control: u16, category: SfxCategory) -> (f32, f32) {
        let (left, right) = oracle_mixer_control_gains(self.category_control(control, category));
        let master = self.master_gain();
        (left * master, right * master)
    }

    /// Centered mono-output coefficient equivalent to `output_control_gains`.
    pub fn output_center_gain(&self, control: u16, category: SfxCategory) -> f32 {
        oracle_mixer_center_gain(self.category_control(control, category)) * self.master_gain()
    }
}

impl Default for SfxMixer {
    fn default() -> Self {
        // Oracle startup default G=5.
        Self::from_sound_volume_index(5)
    }
}

/// Shared, atomically adjustable mixer state behind live audio-device voices.
/// Logical oracle voice allocation keeps the unscaled per-voice activity byte;
/// this state affects only the physical render/commit gain, matching the
/// separation between mixer allocation priority and output amplitude.
pub struct SharedSfxMixer {
    // Master u16 in the low bits, then five category-scale bytes. Keeping
    // the complete snapshot in one atomic makes every reader one relaxed
    // load instead of six separate atomic loads on every output sample.
    packed: std::sync::atomic::AtomicU64,
}

impl SharedSfxMixer {
    fn pack(mixer: SfxMixer) -> u64 {
        let mut packed = u64::from(mixer.master_volume);
        for (index, scale) in mixer.category_scales.iter().enumerate() {
            packed |= u64::from(*scale) << (16 + index * 8);
        }
        packed
    }

    fn unpack(packed: u64) -> SfxMixer {
        SfxMixer {
            master_volume: packed as u16,
            category_scales: std::array::from_fn(|index| (packed >> (16 + index * 8)) as u8),
        }
    }

    pub fn new(mixer: SfxMixer) -> Self {
        Self {
            packed: std::sync::atomic::AtomicU64::new(Self::pack(mixer)),
        }
    }

    pub fn store(&self, mixer: SfxMixer) {
        self.packed
            .store(Self::pack(mixer), std::sync::atomic::Ordering::Relaxed);
    }

    pub fn load(&self) -> SfxMixer {
        Self::unpack(self.packed.load(std::sync::atomic::Ordering::Relaxed))
    }

    pub fn category_control(&self, control: u16, category: SfxCategory) -> u16 {
        self.load().category_control(control, category)
    }

    pub fn output_center_gain(&self, control: u16, category: SfxCategory) -> f32 {
        self.load().output_center_gain(control, category)
    }
}

impl Default for SharedSfxMixer {
    fn default() -> Self {
        Self::new(SfxMixer::default())
    }
}

/// Persistent mono loop rendered through the complete oracle mixer control
/// chain. The packed control byte pair is mutable scanner state: positional
/// loop updates rewrite pan and volume in place without restarting the voice,
/// while rodio speed carries the scanner's Doppler rate ratio.
pub struct OracleMixerLoopSource {
    samples: std::sync::Arc<Vec<f32>>,
    frame: usize,
    right_channel: bool,
    rate: u32,
    control: std::sync::Arc<std::sync::atomic::AtomicU16>,
    mixer: Option<std::sync::Arc<SharedSfxMixer>>,
    category: SfxCategory,
    cached_key: Option<(u16, Option<SfxMixer>)>,
    cached_gains: (f32, f32),
}

impl OracleMixerLoopSource {
    #[cfg(test)]
    pub fn new(
        samples: Vec<f32>,
        rate: u32,
        control: std::sync::Arc<std::sync::atomic::AtomicU16>,
    ) -> Self {
        Self {
            samples: std::sync::Arc::new(samples),
            frame: 0,
            right_channel: false,
            rate,
            control,
            mixer: None,
            category: SfxCategory::Effects,
            cached_key: None,
            cached_gains: (0.0, 0.0),
        }
    }

    /// Loop variant used by positional object voices. The scanner-owned
    /// control word remains the oracle's unscaled positional pan/volume state;
    /// only the physical render copy receives the category-scaled control and
    /// the post-chain oracle G scalar. This keeps voice-stealing activity
    /// independent of user volume while making live preference/category edits
    /// audible without restarting the loop.
    pub fn new_categorized(
        samples: Vec<f32>,
        rate: u32,
        control: std::sync::Arc<std::sync::atomic::AtomicU16>,
        mixer: std::sync::Arc<SharedSfxMixer>,
        category: SfxCategory,
    ) -> Self {
        Self {
            samples: std::sync::Arc::new(samples),
            frame: 0,
            right_channel: false,
            rate,
            control,
            mixer: Some(mixer),
            category,
            cached_key: None,
            cached_gains: (0.0, 0.0),
        }
    }
}

impl Iterator for OracleMixerLoopSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        if self.samples.is_empty() {
            return None;
        }
        let control = self.control.load(std::sync::atomic::Ordering::Relaxed);
        let mixer_snapshot = self.mixer.as_ref().map(|mixer| mixer.load());
        let key = (control, mixer_snapshot);
        if self.cached_key != Some(key) {
            self.cached_gains = mixer_snapshot
                .map(|mixer| mixer.output_control_gains(control, self.category))
                .unwrap_or_else(|| oracle_mixer_control_gains(control));
            self.cached_key = Some(key);
        }
        let (left, right) = self.cached_gains;
        let sample = self.samples[self.frame];
        let out = sample * if self.right_channel { right } else { left };
        if self.right_channel {
            self.frame = (self.frame + 1) % self.samples.len();
        }
        self.right_channel = !self.right_channel;
        Some(out)
    }
}

impl rodio::Source for OracleMixerLoopSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> u16 {
        2
    }
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn total_duration(&self) -> Option<std::time::Duration> {
        None
    }
}

/// Byte-decoded WARNLOCK cockpit-voice gate: active local aircraft slots
/// below 10 with a nonzero paint byte pulse on update ticks congruent to zero
/// modulo 32.
pub fn warnlock_voice_due(tick: i64, player_index: u32, alive: bool, paint_timer: u8) -> bool {
    tick & 31 == 0 && player_index < 10 && alive && paint_timer != 0
}

/// Torque-warning voice eligibility. The oracle `sound_play` call site for
/// sound 13 (`warntorq.wav`) is not yet byte-decoded - damage-model-spec
/// §7.3 retains it as a preload presence only - so the threshold anchors on
/// the channel that is decoded: the `004afcae` torque gauge flashes its
/// warning colour while stress exceeds 0x1db, and the voice agrees with the
/// indication the pilot sees. Hull gating mirrors the lock warning: a
/// destroyed airframe has no cockpit.
pub fn torque_warning_eligible(alive: bool, hull: i64, stress: i32) -> bool {
    alive && hull > 0 && stress > 0x1db
}

/// Stateless modulo-tick torque-voice gate for the exact local-simulation
/// path, the same shape as [`warnlock_voice_due`]. The repetition phase is
/// a host choice pending byte evidence - only the stress threshold is
/// oracle-anchored (see [`torque_warning_eligible`]).
pub fn warntorq_voice_due(tick: i64, alive: bool, hull: i64, stress: i32) -> bool {
    tick & 31 == 0 && torque_warning_eligible(alive, hull, stress)
}

/// Number of software mixer voices in the oracle sound pool.
pub const ORACLE_MIXER_VOICE_COUNT: usize = 16;
/// Hardware-style modulo-32 ring size behind each oracle mixer voice.
pub const ORACLE_VOICE_QUEUE_RING: usize = 32;
/// One slot must remain empty to distinguish full from empty, so the oracle
/// ring accepts at most 31 waiting samples.
#[cfg(test)]
pub const ORACLE_VOICE_QUEUE_CAPACITY: usize = ORACLE_VOICE_QUEUE_RING - 1;

/// Host identity for a sample that can occupy the oracle voice queue. The
/// oracle passes either a small sound-table number or a direct memory pointer;
/// the only direct embedded sample currently represented is the 86-frame
/// silent radio gap used by the artillery launch report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VoiceSampleRef {
    #[default]
    Invalid,
    Numbered(u8),
    EmbeddedArtilleryGap,
}

/// Oracle numbered-sample resolution domain: values `0..=0x40` index the
/// sound-pointer table at `DAT_00401f00`; higher values are direct pointers in
/// the oracle and cannot be represented as numbered host samples.
pub fn oracle_resolve_sample_number(number: u8) -> bool {
    number <= 64
}

/// Pack a mixer volume byte and pan/control-index byte in the oracle's
/// control-word layout.
pub const fn oracle_mixer_control(volume: u8, pan: u8) -> u16 {
    ((volume as u16) << 8) | pan as u16
}

/// One queued oracle voice sample. `control` is the oracle CX/AX-style packed
/// mixer control: low byte pan/control index, high byte volume scalar.
/// `rate_q16 == 0` is normalized to the oracle default 0x10000 when submitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VoiceQueueEntry {
    pub sample: VoiceSampleRef,
    pub control: u16,
    pub rate_q16: u32,
}

impl VoiceQueueEntry {
    pub const fn new(sample: VoiceSampleRef, control: u16, rate_q16: u32) -> Self {
        Self {
            sample,
            control,
            rate_q16,
        }
    }

    fn oracle_normalized(mut self) -> Self {
        if self.rate_q16 == 0 {
            self.rate_q16 = 1 << 16;
        }
        self
    }

    #[cfg(test)]
    pub fn pan(self) -> u8 {
        self.control as u8
    }

    pub fn volume(self) -> u8 {
        (self.control >> 8) as u8
    }
}

/// Result of the low-level per-voice queue submission at oracle 00401bbc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceQueueSubmit {
    /// The voice was idle; the sample became current immediately and the ring
    /// head/tail were reset, matching the tail-share into oracle 00401c3b.
    Started,
    /// The voice was busy and the sample was appended to its modulo-32 ring.
    Queued,
    /// The ring already contained 31 waiting samples; the oracle returns
    /// carry/failure and drops the new submission without disturbing the ring.
    Full,
    /// The sample reference did not resolve to a valid SAMP payload.
    InvalidSample,
}

/// Result of advancing a voice when its current sample completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceQueueAdvance {
    Next(VoiceQueueEntry),
    RestartedLoop(VoiceQueueEntry),
    Idle,
}

/// Exact logical shape of one oracle per-voice sequential sample queue.
/// Entries are stored in a modulo-32 ring; `(tail-head)&31 == 31` is full,
/// and completion consumes the head in FIFO order. When no queued sample
/// remains, a loop/request binding can restart; ordinary direct voices have
/// no loop binding and become idle.
pub struct OracleVoiceQueue {
    active: Option<VoiceQueueEntry>,
    loop_sample: Option<VoiceQueueEntry>,
    entries: [VoiceQueueEntry; ORACLE_VOICE_QUEUE_RING],
    head: usize,
    tail: usize,
}

impl Default for OracleVoiceQueue {
    fn default() -> Self {
        Self {
            active: None,
            loop_sample: None,
            entries: [VoiceQueueEntry::default(); ORACLE_VOICE_QUEUE_RING],
            head: 0,
            tail: 0,
        }
    }
}

impl OracleVoiceQueue {
    pub fn active(&self) -> Option<VoiceQueueEntry> {
        self.active
    }

    pub fn loop_sample(&self) -> Option<VoiceQueueEntry> {
        self.loop_sample
    }

    #[cfg(test)]
    pub fn queued_len(&self) -> usize {
        self.tail.wrapping_sub(self.head) & (ORACLE_VOICE_QUEUE_RING - 1)
    }

    #[cfg(test)]
    pub fn queued_entries(&self) -> Vec<VoiceQueueEntry> {
        let mut out = Vec::with_capacity(self.queued_len());
        let mut index = self.head;
        while index != self.tail {
            out.push(self.entries[index]);
            index = (index + 1) & (ORACLE_VOICE_QUEUE_RING - 1);
        }
        out
    }

    fn reset_ring(&mut self) {
        self.head = 0;
        self.tail = 0;
    }

    /// Oracle sound_play construction: start the sample immediately, discard
    /// any interrupted queued chain, and clear the persistent loop/request
    /// binding (`00401c3b` followed by `00401d7d`).
    pub fn start_interrupting(&mut self, entry: VoiceQueueEntry) {
        self.active = Some(entry.oracle_normalized());
        self.loop_sample = None;
        self.reset_ring();
    }

    /// Oracle loop-voice binding (`00401cbe`): the same sample is both the
    /// current sample and the request sample restarted when the queue empties.
    /// Unlike immediate-start `00401c3b`, this oracle entry point deliberately
    /// does not clear the voice ring; entries already queued on a stolen voice
    /// still drain before the loop binding is reached.
    pub fn start_looping(&mut self, entry: VoiceQueueEntry) {
        let entry = entry.oracle_normalized();
        self.active = Some(entry);
        self.loop_sample = Some(entry);
    }

    /// Byte-exact queue submission state machine of 00401bbc. An idle voice
    /// starts immediately and resets the ring; a busy voice appends unless
    /// the ring has 31 waiting entries. Invalid or unnumbered sample identities
    /// are rejected by the host analogue of the oracle SAMP signature test.
    pub fn submit(&mut self, entry: VoiceQueueEntry) -> VoiceQueueSubmit {
        let invalid = entry.sample == VoiceSampleRef::Invalid
            || matches!(entry.sample, VoiceSampleRef::Numbered(number) if !oracle_resolve_sample_number(number));
        if invalid {
            return VoiceQueueSubmit::InvalidSample;
        }
        let entry = entry.oracle_normalized();
        if self.active.is_none() {
            self.active = Some(entry);
            self.reset_ring();
            return VoiceQueueSubmit::Started;
        }
        if (self.tail.wrapping_sub(self.head) & (ORACLE_VOICE_QUEUE_RING - 1)) == ORACLE_VOICE_QUEUE_RING - 1 {
            return VoiceQueueSubmit::Full;
        }
        self.entries[self.tail] = entry;
        self.tail = (self.tail + 1) & (ORACLE_VOICE_QUEUE_RING - 1);
        VoiceQueueSubmit::Queued
    }

    /// Host playback bookkeeping for a rodio-backed voice whose entire
    /// physical source chain has ended. This is not an oracle submission or
    /// interrupt path; it only retires the logical mirror after all queued
    /// samples have already been consumed by the output device.
    pub fn retire_physical_chain(&mut self) {
        self.active = None;
        self.loop_sample = None;
        self.reset_ring();
    }

    /// Advance at sample completion. Queued entries win in FIFO order; when
    /// the ring is empty a loop/request binding restarts, otherwise the voice
    /// becomes idle.
    pub fn finish_current(&mut self) -> VoiceQueueAdvance {
        if self.head != self.tail {
            let entry = self.entries[self.head];
            self.head = (self.head + 1) & (ORACLE_VOICE_QUEUE_RING - 1);
            self.active = Some(entry);
            return VoiceQueueAdvance::Next(entry);
        }
        if let Some(entry) = self.loop_sample {
            self.active = Some(entry);
            return VoiceQueueAdvance::RestartedLoop(entry);
        }
        self.active = None;
        VoiceQueueAdvance::Idle
    }
}

/// Sixteen-voice logical mixer allocation model. The oracle scan uses the
/// per-voice volume/activity byte and steals the numerically quietest voice;
/// ties retain the first/highest-index equal voice unless a lower-scanned
/// voice is already playing the same sample. Allocation interrupts the victim
/// and clears both its queue and loop binding.
pub struct OracleMixerVoices {
    voices: [OracleVoiceQueue; ORACLE_MIXER_VOICE_COUNT],
    activity: [u8; ORACLE_MIXER_VOICE_COUNT],
}

impl Default for OracleMixerVoices {
    fn default() -> Self {
        Self {
            voices: std::array::from_fn(|_| OracleVoiceQueue::default()),
            activity: [0; ORACLE_MIXER_VOICE_COUNT],
        }
    }
}

impl OracleMixerVoices {
    pub fn voice(&self, index: usize) -> &OracleVoiceQueue {
        &self.voices[index]
    }

    pub fn voice_mut(&mut self, index: usize) -> &mut OracleVoiceQueue {
        &mut self.voices[index]
    }

    pub fn activity(&self, index: usize) -> u8 {
        self.activity[index]
    }

    /// Host maintenance hook mirroring DAT_0040b76d. Inactive voices use 0;
    /// active voices normally use their packed control volume, subject to the
    /// oracle mixer header scaling when that is represented by the caller.
    pub fn set_activity(&mut self, index: usize, activity: u8) {
        self.activity[index] = activity;
    }

    /// Byte-exact allocation scan of sound_play 00401642. Slots scan downward
    /// from 15; lower activity wins, while equal activity selects a same-sample
    /// voice when one is encountered. If every byte is 0xff and no same-sample
    /// tie exists, allocation fails.
    pub fn allocate_voice(&self, sample: VoiceSampleRef) -> Option<usize> {
        let mut best = u8::MAX;
        let mut selected = None;
        for index in (0..ORACLE_MIXER_VOICE_COUNT).rev() {
            let activity = self.activity[index];
            let same_sample = self.voices[index]
                .active
                .is_some_and(|active| active.sample == sample);
            if activity < best || (activity == best && same_sample) {
                selected = Some(index);
                best = activity;
            }
        }
        selected
    }

    /// Allocate and interrupt a voice exactly like oracle sound_play. The
    /// caller supplies the activity byte the mixer will expose for the new
    /// sample; normally this is the packed volume byte.
    pub fn sound_play(&mut self, entry: VoiceQueueEntry, activity: u8) -> Option<usize> {
        if entry.sample == VoiceSampleRef::Invalid
            || matches!(entry.sample, VoiceSampleRef::Numbered(number) if !oracle_resolve_sample_number(number))
        {
            return None;
        }
        let index = self.allocate_voice(entry.sample)?;
        self.voices[index].start_interrupting(entry);
        self.activity[index] = activity;
        Some(index)
    }

    /// Persistent-loop allocation through oracle `004016b0`. The scan is the
    /// same as `sound_play`, but the victim is bound through `00401cbe`; in
    /// particular its already queued ring entries are not cleared.
    pub fn sound_voice_steal(&mut self, entry: VoiceQueueEntry, activity: u8) -> Option<usize> {
        if entry.sample == VoiceSampleRef::Invalid
            || matches!(entry.sample, VoiceSampleRef::Numbered(number) if !oracle_resolve_sample_number(number))
        {
            return None;
        }
        let index = self.allocate_voice(entry.sample)?;
        self.voices[index].start_looping(entry);
        self.activity[index] = activity;
        Some(index)
    }
}

/// Exact constructor sequence emitted by oracle artillery constructor
/// 004ac9f8: sound 0x14 immediately with control 0xc020/rate default, the
/// embedded 86-frame silence at control 0xc0e0/rate 0x180, then sound 0x15
/// with the same control and default rate.
pub fn artillery_launch_report_entries() -> [VoiceQueueEntry; 3] {
    [
        VoiceQueueEntry::new(VoiceSampleRef::Numbered(20), oracle_mixer_control(192, 32), 0),
        VoiceQueueEntry::new(VoiceSampleRef::EmbeddedArtilleryGap, oracle_mixer_control(192, 224), 384),
        VoiceQueueEntry::new(VoiceSampleRef::Numbered(21), oracle_mixer_control(192, 224), 0),
    ]
}

/// Oracle one-shot positional submission tail, decoded at `0040dc59..0040dc76`:
/// `sound_play` (`00401642`) commits the embedded silence template `0x40b79b`
/// - the same 86-frame all-centre SAMP the artillery radio gap uses - at the
/// distance-table rate, which makes the delay grow with range; on success
/// `00401bbc` then queues the real numbered sample on the same voice's ring
/// at the pitch rate. `0040db7e` reports store pitch 0 (normalized to
/// `0x10000` at enqueue); `0040db62` reports store `(rng sar 0x11) + 0x10000`,
/// a 0.75x–1.25x detune the host supplies through `pitch_rate_q16` (0 selects
/// the oracle default until the sim event carries the draw).
///
/// The returned pair is in physical chain order: silence delay first, report
/// second, both carrying the same packed mixer control.
pub fn positional_one_shot_entries(
    sound_number: u8,
    control: u16,
    distance_rate_q16: u32,
    pitch_rate_q16: u32,
) -> [VoiceQueueEntry; 2] {
    [
        VoiceQueueEntry::new(
            VoiceSampleRef::EmbeddedArtilleryGap,
            control,
            distance_rate_q16,
        ),
        VoiceQueueEntry::new(
            VoiceSampleRef::Numbered(sound_number),
            control,
            pitch_rate_q16,
        ),
    ]
}

/// Embedded artillery-report gap facts. The executable sample is an 86-byte
/// unsigned-PCM payload consisting entirely of the silence centre byte 0x80,
/// so the clean-room host can synthesize it exactly as zero-amplitude PCM.
/// Its SAMP rate-shift byte is 1, hence 22050 Hz.
pub const ARTILLERY_GAP_FRAMES: usize = 86;
pub const ARTILLERY_GAP_RATE: u32 = 22050;

/// Oracle mixer output-rate quality shift (`DAT_00401514`). The mixer output
/// rate is `44100 >> quality_shift`; the shipped WSETUP.CFG selects shift 1,
/// giving the stock 22050 Hz stereo output.
pub const ORACLE_MIXER_QUALITY_SHIFT: u32 = 1;
/// Oracle mixer base output rate before the quality shift.
pub const ORACLE_MIXER_OUTPUT_RATE: u32 = 44100;

/// Byte-exact per-output-frame position step of one oracle mixer voice,
/// decoded from `00401ded`:
/// `step = rate_q16 >> ((7 - quality_shift + sample_rate_shift) mod 32)`,
/// where the shift-count byte arithmetic wraps mod 256 before the x86
/// shift uses it mod 32. The step unit is 1/512 of an input frame per
/// output frame. A rate of zero never reaches the mixer because
/// submission normalizes it to `0x10000`; the shift can still produce a
/// zero step for extreme low rates, which the oracle machine treats as a
/// non-terminating sample.
pub fn oracle_voice_step(rate_q16: u32, sample_rate_shift: u32, quality_shift: u32) -> u32 {
    let count = (7u8.wrapping_sub(quality_shift as u8)).wrapping_add(sample_rate_shift as u8);
    rate_q16 >> (count % 32)
}

/// Byte-exact initial position counter of a committed oracle voice sample,
/// decoded from `00401ec8`: `pos = -((len-1) << 9) - step` in wrapping
/// 32-bit arithmetic. The counter counts upward by `step` per output frame
/// and the sample ends exactly when the addition carries out of the u32.
///
/// Because this initialization depends only on the new sample's length and
/// step - the transition path at `0040c59d` preserves caller registers
/// across the commit and no previous-sample residue participates - chained
/// samples start with a fresh position counter. There is no fractional
/// position carry-over at chain boundaries, no envelope re-trigger state,
/// and no interpolation in the stepper: reads are nearest-neighbour input
/// bytes indexed backward from the patched payload end pointer.
pub fn oracle_voice_position_init(len_frames: u32, step: u32) -> u32 {
    (len_frames.wrapping_sub(1).wrapping_shl(9))
        .wrapping_neg()
        .wrapping_sub(step)
}

/// Exact number of output frames one oracle voice sample
/// contributes before its carry-out termination, given the byte-exact
/// position machine: the voice is mixed for each output frame whose
/// `pos += step` addition does not carry, and the first carrying addition
/// ends the sample (that output frame belongs to the transition, not to
/// the sample). A zero step cannot terminate in the oracle machine - the
/// voice would spin until interrupted; such rates are unreachable through
/// normalized stock submissions, and the host chain source treats the
/// degenerate segment as immediately completing rather than sticking the
/// voice forever.
pub fn oracle_sample_output_frames(len_frames: u32, step: u32) -> u64 {
    if step == 0 || len_frames == 0 {
        return 0;
    }
    // Total upward distance from pos_init to the u32 wrap point.
    let distance = (len_frames as u64 - 1) * 512 + u64::from(step);
    // The first carrying frame is ceil(distance / step); the sample
    // contributes every frame before it.
    distance.div_ceil(u64::from(step)) - 1
}

/// Exact sequence of input-frame indices the oracle stepper reads for one
/// sample, in output-frame order. The mixer indexes backward from the
/// patched payload end pointer: `read = end + sar(pos,9)`, i.e. input index
/// `len + arithmetic_shift(pos,9)`. Indices are clamped into the payload for
/// host safety; oracle-valid step/length pairs never leave the payload.
#[cfg(test)]
pub fn oracle_sample_read_indices(len_frames: u32, step: u32) -> Vec<u32> {
    let frames = oracle_sample_output_frames(len_frames, step);
    let mut out = Vec::with_capacity(frames as usize);
    let mut read_position = oracle_voice_position_init(len_frames, step);
    for _ in 0..frames {
        read_position = read_position.wrapping_add(step);
        let index = len_frames as i64 + ((read_position as i32) >> 9) as i64;
        out.push(index.clamp(0, len_frames as i64 - 1) as u32);
    }
    out
}

/// Inverse of the SAMP rate-shift class for a decoded host sample rate:
/// the shift with `44100 >> shift == rate`. Non-divisor rates fall back to
/// the nearest shift class, mirroring how the oracle loader classifies
/// stock assets (11025 Hz → 2, 22050 Hz → 1, 44100 Hz → 0).
pub fn oracle_rate_shift_for_rate(rate: u32) -> u32 {
    let mut best = 0u32;
    let mut best_error = u32::MAX;
    for shift in 0..8u32 {
        let classified = 44100u32 >> shift;
        let error = classified.abs_diff(rate);
        if error < best_error {
            best = shift;
            best_error = error;
        }
    }
    best
}

/// One physical segment in an oracle voice chain: mono input PCM plus the
/// oracle mixer controls needed to render it through the byte-exact
/// chaining position machine.
pub struct OracleChainSegment {
    /// Mono input frames, amplitude-normalized (`pcm8_to_f32` domain).
    pub input: std::sync::Arc<Vec<f32>>,
    /// SAMP rate-shift byte classifying the source rate.
    pub rate_shift: u32,
    /// Oracle packed mixer control: low byte pan index, high byte volume.
    pub control: u16,
    /// Oracle 16.16 playback rate after zero-to-`0x10000` normalization.
    pub rate_q16: u32,
}

/// Shared mutable state behind one physical oracle voice chain. The audio
/// device thread drains segments in FIFO order; submitters append while the
/// chain is live, exactly like the oracle ring accepting entries while the
/// voice is busy. `completed` counts physical segment completions so the
/// logical voice mirror can pop entries at their individual boundaries.
#[derive(Default)]
pub struct OracleChainShared {
    pub segments: std::collections::VecDeque<OracleChainSegment>,
    pub completed: u64,
}

/// Live position-machine state for the chain segment currently being emitted.
/// Samples are produced one output frame at a time rather than pre-rendering
/// the segment: positional rates can stretch even a small input into a very
/// large output stream, and materializing that stream in the audio callback
/// starves the device. Keeping the oracle counter here also preserves the
/// exact fresh-position boundary semantics without per-sample allocation.
struct ActiveOracleChainSegment {
    input: std::sync::Arc<Vec<f32>>,
    len: u32,
    step: u32,
    position: u32,
    remaining_frames: u64,
    gains: (f32, f32),
    frame_sample: f32,
    right_channel: bool,
}

/// Physical chained-sample source implementing the oracle's per-entry
/// boundary semantics as a rodio input stream:
///
/// - output is stereo at the oracle mixer rate `44100 >> quality_shift`;
/// - each segment is stepped with the byte-exact oracle position machine
///   (`oracle_voice_position_init`/`oracle_voice_step`), nearest-neighbour
///   input reads, pan/volume baked per segment;
/// - chained segments continue gaplessly: the first output frame after a
///   boundary belongs to the next segment starting at its fresh position
///   counter, with no fractional carry-over and no inserted silence;
/// - each completed segment increments `shared.completed` exactly when its
///   final output frame is emitted, giving the logical oracle ring a
///   per-entry physical completion signal.

pub struct OracleChainSource {
    shared: std::sync::Arc<std::sync::Mutex<OracleChainShared>>,
    sfx_mixer: Option<std::sync::Arc<SharedSfxMixer>>,
    quality_shift: u32,
    active: Option<ActiveOracleChainSegment>,
    exhausted: bool,
}

impl OracleChainSource {
    #[cfg(test)]
    pub fn new(shared: std::sync::Arc<std::sync::Mutex<OracleChainShared>>) -> Self {
        Self {
            shared,
            sfx_mixer: None,
            quality_shift: ORACLE_MIXER_QUALITY_SHIFT,
            active: None,
            exhausted: false,
        }
    }

    /// Chain source used by live mission audio. Segment controls already carry
    /// their host category trim in oracle control-byte domain; the shared
    /// mixer supplies only the dynamic post-chain G master scalar.
    pub fn with_sound_mixer(
        shared: std::sync::Arc<std::sync::Mutex<OracleChainShared>>,
        sfx_mixer: std::sync::Arc<SharedSfxMixer>,
    ) -> Self {
        Self {
            shared,
            sfx_mixer: Some(sfx_mixer),
            quality_shift: ORACLE_MIXER_QUALITY_SHIFT,
            active: None,
            exhausted: false,
        }
    }

    /// One independent one-shot chain. Each call receives its own shared
    /// segment queue, so rapid reports rendered through separate sinks can
    /// overlap instead of interrupting an oracle allocator victim.
    pub fn independent_one_shot_with_sound_mixer(
        segment: OracleChainSegment,
        sfx_mixer: std::sync::Arc<SharedSfxMixer>,
    ) -> Self {
        let shared = std::sync::Arc::new(std::sync::Mutex::new(OracleChainShared::default()));
        shared.lock().unwrap().segments.push_back(segment);
        Self::with_sound_mixer(shared, sfx_mixer)
    }

    /// Start the next queued segment. Segments whose oracle position machine
    /// contributes zero output frames complete in queue order without
    /// emitting silence or blocking the following segment.
    fn pump(&mut self) -> bool {
        if self.active.is_some() {
            return true;
        }
        loop {
            let segment = self.shared.lock().unwrap().segments.pop_front();
            let Some(segment) = segment else { return false };
            let len = segment.input.len() as u32;
            let step = oracle_voice_step(segment.rate_q16, segment.rate_shift, self.quality_shift);
            let frames = oracle_sample_output_frames(len, step);
            if frames == 0 {
                self.shared.lock().unwrap().completed += 1;
                continue;
            }
            self.active = Some(ActiveOracleChainSegment {
                input: segment.input,
                len,
                step,
                position: oracle_voice_position_init(len, step),
                remaining_frames: frames,
                gains: oracle_mixer_control_gains(segment.control),
                frame_sample: 0.0,
                right_channel: false,
            });
            return true;
        }
    }
}

impl Iterator for OracleChainSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        if self.exhausted {
            return None;
        }
        if !self.pump() {
            self.exhausted = true;
            return None;
        }

        // G is the oracle's post-software-mixer OS line volume. Applying it
        // here keeps that linear scalar out of the packed per-voice control
        // byte while still allowing live master-volume changes.
        let master = self
            .sfx_mixer
            .as_ref()
            .map(|mixer| mixer.load().master_gain())
            .unwrap_or(1.0);

        let mut completed = false;
        let value = {
            let active = self.active.as_mut().expect("pump leaves an active segment");
            let value = if active.right_channel {
                active.frame_sample * active.gains.1
            } else {
                // The oracle position counter advances once per stereo output
                // frame, before the nearest-neighbour backward-from-end read.
                active.position = active.position.wrapping_add(active.step);
                let index = active.len as i64 + ((active.position as i32) >> 9) as i64;
                let index = index.clamp(0, active.len as i64 - 1) as usize;
                active.frame_sample = active.input[index];
                active.frame_sample * active.gains.0
            };
            if active.right_channel {
                active.remaining_frames -= 1;
                completed = active.remaining_frames == 0;
            }
            active.right_channel = !active.right_channel;
            value
        };

        if completed {
            // Final channel of the final frame of the segment just emitted:
            // record the physical completion boundary for the logical mirror.
            self.active = None;
            self.shared.lock().unwrap().completed += 1;
        }
        // The very next output frame is pumped from the following segment, so
        // chained playback is gapless with no carry-over.
        Some(value * master)
    }
}

impl rodio::Source for OracleChainSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> u16 {
        2
    }
    fn sample_rate(&self) -> u32 {
        ORACLE_MIXER_OUTPUT_RATE >> self.quality_shift
    }
    fn total_duration(&self) -> Option<std::time::Duration> {
        None
    }
}

/// Byte-exact fixed-point Doppler/radial-rate chain in scanner 004b2978.
/// Inputs are signed oracle dword lanes. Horizontal object/camera-relative
/// velocities are multiplied by the truncating sine/cosine table entries for
/// the scanner bearing, only the high 32 bits of each signed product are
/// summed, that sum is tripled with wrapping 32-bit arithmetic, arithmetic-
/// shifted right by five, and added to the object base pitch. Rates <= 0x7ff
/// are rejected by the caller, exactly as in the oracle scanner.
pub fn object_loop_doppler_rate_q16(
    base_pitch: u32,
    scanner_bearing: u32,
    object_vx: i32,
    object_vz: i32,
    camera_vx: i32,
    camera_vz: i32,
) -> i32 {
    let rel_x = object_vx.wrapping_sub(camera_vx);
    let rel_z = object_vz.wrapping_sub(camera_vz);
    let sin = cg_core::trig_table::oracle_sin(scanner_bearing);
    let cos = cg_core::trig_table::oracle_cos(scanner_bearing);
    let hi_x = ((rel_x as i64 * sin as i64) >> 32) as i32;
    let hi_z = ((rel_z as i64 * cos as i64) >> 32) as i32;
    let adjustment = hi_x.wrapping_add(hi_z).wrapping_mul(3) >> 5;
    (base_pitch as i32).wrapping_add(adjustment)
}

/// Signed acceptance test used by scanner 004b2978. The oracle compares the
/// completed rate as a signed dword (`0x7ff < rate`), so negative wraparound
/// results reject just like low positive rates.
pub fn object_loop_doppler_rate_accepted(rate_q16: i32) -> bool {
    rate_q16 > 2047
}

/// Normal persistent positional loop range class. ROTOR.KDA is sound number
/// 3; the stock normal `.AI`/vehicle-loop class is 4. The oracle positional
/// index includes a deliberate `class * 5` bias even at zero distance.
pub const ROTOR_LOOP_RANGE_CLASS: usize = 4;

/// Constant player ground-engine bed playback rate: half normal speed. Player
/// ground vehicles are a host extension without a stock interior engine
/// sample; half rate keeps the reused propulsion loops continuous and low
/// without turning them into intermittent sub-bass thumps.
pub const GROUND_ENGINE_BED_RATE_Q16: u32 = 0x8000;
/// Host volume trim for the constant player ground-engine bed, applied in
/// oracle mixer-control byte units before the byte-exact amplitude chain.
pub const GROUND_ENGINE_BED_VOLUME_SCALE: u8 = 0x40;

/// Centered output gain for the constant player ground-engine bed after its
/// host quiet trim. Category scaling is applied by the caller before this
/// helper; the post-chain master gain remains a separate multiplier just as
/// in the ownship rotor path.
pub fn ground_engine_bed_gain(volume_byte: u8) -> f32 {
    let scaled = scale_oracle_volume_byte(volume_byte, GROUND_ENGINE_BED_VOLUME_SCALE);
    oracle_mixer_center_gain((scaled as u16) << 8)
}

/// Oracle sound-table number 2 (`INSIDE.WAV`), selected for the ownship loop
/// when the camera tracked-object override marks an interior tracked view.
pub const OWNSHIP_INTERIOR_SOUND_NUMBER: u8 = 2;

/// Oracle sound-table number 0x25 (`COMANCHE.WAV`), selected for the ownship
/// loop when the aircraft is not the interior camera tracked object. This is
/// the player-aircraft exterior loop; ROTOR.KDA (sound 3) is the generic
/// rotor loop table entry, not the caseD ownship exterior selection.
pub const OWNSHIP_EXTERIOR_SOUND_NUMBER: u8 = 37;

/// Byte-decoded ownship loop-number selection from the caseD object tail at
/// 004ab6ec..004ab6f8 (and the equivalent WING tail at 0045c883..0045c88f):
/// objects whose index equals camera tracked-object override DAT_00449af8
/// receive sound number 2, all others receive 0x25. Valid missile-camera
/// handlers reset that override to -1, so a camera riding a missile leaves
/// the ownship on the exterior Comanche loop.
pub fn ownship_loop_sound_number(camera_aux5: u8, valid_missile_camera: bool) -> u8 {
    if camera_aux5 != 0 && !valid_missile_camera {
        OWNSHIP_INTERIOR_SOUND_NUMBER
    } else {
        OWNSHIP_EXTERIOR_SOUND_NUMBER
    }
}

/// Ownship cannon fire-report channel.
///
/// Oracle provenance (audio-assets spec §4.2, player caseD class-0 dispatch
/// at 004abb6c..004abb9c): the byte-decoded player cannon acceptance writes
/// noise byte `DAT_004a6d80[obj] = 4` and latch `DAT_004aa802[obj] = 1`,
/// which `FUN_004aa970` folds into the force-feedback snapshot consumed by
/// the `004b8230..004b829c` module callback - the constructor `FUN_004a8bee`
/// submits nothing to the digitized mixer, so no positional event exists
/// for this report. The flat centered ownship voice below is therefore a
/// documented host gap fill, deliberately NOT the WING `AX=0x0c02`
/// positional CANNON.WAV submission (the spec explicitly forbids copying
/// that constructor report onto the player path).
///
/// cg-core exposes no per-tick fire event for the shot, but the public
/// `Sim::weapons.cannon` lane is byte-exact: acceptance subtracts exactly
/// two rounds, and resupply/cheat writes only ever raise the lane. The
/// interactive sim sampler (`music_input`) republishes the lane once per
/// host tick; `MissionAudio`'s per-tick voice service reads it one tick
/// later. Both endpoints are presentation-only and read sim state without
/// writing it.
static OWNSHIP_CANNON_ROUNDS: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(i64::MIN);

/// Sound-table number 12 (`CANNON.WAV`) - the same asset identity as the
/// WING direct-fire report; routed to `SfxCategory::Weapons` by the
/// numbered-sample category map.
pub const OWNSHIP_CANNON_SOUND_NUMBER: u8 = 12;

/// Full-scale centered oracle control word for the ownship report: volume
/// byte `0xff`, pan byte `0`. The ownship report is not a world-positioned
/// sound, so no octagonal distance fold or bearing pan applies.
pub const OWNSHIP_CANNON_CONTROL: u16 = (u8::MAX as u16) << 8;

/// Flat (1.0) 16.16 playback rate: the positional distance-rate fold does
/// not apply to the non-positional ownship report.
pub const OWNSHIP_CANNON_RATE_Q16: u32 = 1 << 16;

/// Latest published `Sim::weapons.cannon` level, or `None` before the first
/// interactive sample.
pub fn ownship_cannon_rounds() -> Option<i64> {
    let level = OWNSHIP_CANNON_ROUNDS.load(std::sync::atomic::Ordering::Relaxed);
    (level != i64::MIN).then_some(level)
}

/// Publish the current cannon-rounds lane for the ownship fire-report
/// consumer. Called once per interactive tick from the sim sampler; cheap
/// atomic store in the presentation path only.
pub fn publish_ownship_cannon_rounds(rounds: i64) {
    OWNSHIP_CANNON_ROUNDS.store(rounds, std::sync::atomic::Ordering::Relaxed);
}

/// Whether an observed rounds-lane transition is an accepted player shot.
/// The oracle decrement is exactly two per shot and nothing else lowers the
/// lane, so any decrease reports one shot (cadence allows at most one per
/// tick). The helper takes explicit levels so it stays pure and testable.
pub fn ownship_cannon_shot(previous: i64, current: i64) -> bool {
    current < previous
}

/// Decoded ownship cannon asset staged by the interactive asset pass.
/// `MissionAudio` has no `AssetSource` reach of its own, so the music
/// driver's `load_from_assets` stages the stock report and the mission
/// session setup re-stages the player vehicle profile's `cannon_sound`
/// over it. The cell is replaceable because different aircraft across
/// successive sessions in one process carry different report assets.
static OWNSHIP_CANNON_SAMPLE: std::sync::RwLock<Option<std::sync::Arc<DecodedSample>>> =
    std::sync::RwLock::new(None);

/// Stage the decoded cannon report asset for the ownship fire voice.
/// Replaces any previously staged sample: the vehicle profile selection
/// of the mission now being set up owns the channel.
pub fn install_ownship_cannon_sample(decoded: DecodedSample) {
    if let Ok(mut slot) = OWNSHIP_CANNON_SAMPLE.write() {
        *slot = Some(std::sync::Arc::new(decoded));
    }
}

/// Shared decoded ownship cannon asset, or `None` when no interactive
/// asset pass has staged one.
pub fn ownship_cannon_sample() -> Option<std::sync::Arc<DecodedSample>> {
    OWNSHIP_CANNON_SAMPLE.read().ok().and_then(|slot| slot.clone())
}

/// Oracle positional-volume lookup for one sound source. The two horizontal
/// arguments and the vertical argument use the same fixed-point position
/// units as the object/camera coordinates. This is the byte-decoded
/// octagonal fold from audio-assets spec §5.3: long axis plus five
/// sixteenths of the short axis, first horizontally and then against the
/// vertical separation. `None` is the oracle rejection result.
pub fn positional_distance_octagonal(
    horizontal_a: i64,
    horizontal_b: i64,
    vertical: i64,
    range_class: u32,
) -> Option<i64> {
    let class = range_class & 31;
    let radius = cg_mission::position_units_for_feet(11_000) >> class;
    let aa = horizontal_a.abs();
    let ab = horizontal_b.abs();
    if aa > radius || ab > radius {
        return None;
    }
    let horizontal = aa.max(ab) + 5 * (aa.min(ab) >> 4);
    if horizontal > radius {
        return None;
    }
    let av = vertical.abs();
    let distance = horizontal.max(av) + 5 * (horizontal.min(av) >> 4);
    (distance <= radius).then_some(distance)
}

pub fn positional_volume_byte(
    horizontal_a: i64,
    horizontal_b: i64,
    vertical: i64,
    range_class: u32,
) -> Option<u8> {
    let class = range_class & 31;
    let distance =
        positional_distance_octagonal(horizontal_a, horizontal_b, vertical, range_class)?;
    let shift = (22u32.wrapping_sub(class)) & 31;
    let index = ((distance >> shift) as usize) + class as usize * 5;
    DISTANCE_VOLUME.get(index).copied()
}

/// Playback rate substituted when the oracle's unbounded rate-table index
/// runs past the 256-entry table. See `positional_rate_q16`.
const POSITIONAL_RATE_BEYOND_TABLE: u32 = 128 << 16;

/// Positional one-shot playback rate in the oracle's 16.16 rate units.
/// The byte table is `rate[0]=0x10000` and
/// `rate[i]=round(327680/(10*i+1))` for indices 1..=255, indexed by
/// `distance >> 0x16` (`0040dc20 shr ecx,0x16` /
/// `0040dc25 mov eax,[ecx*4+0x40ddb4]`). The oracle performs **no bounds
/// check**: the table ends at `0x0040e1b3`, and index 256 already
/// corresponds to only ~192 ft of octagonal distance, so every ordinary
/// class-1/2 engagement reads past it into the self-modifying mixer code
/// that follows (generated voice fragments and patched pointers live in
/// the same `_TEXT` region).
///
/// Those runtime dwords are overwhelmingly large - patched pointers and
/// instruction bytes - which collapses the position machine to a few
/// output frames: a short percussive tick. Zero slots yield the oracle's
/// non-terminating voice, which the host chain already models as instant
/// completion. The patched bytes cannot be reproduced statically, so
/// indices past the table return `POSITIONAL_RATE_BEYOND_TABLE` (128x
/// normal rate - roughly a 10 ms tick for the stock 22050 Hz reports and
/// 13 ms for the 11025 Hz tank report), matching the oracle's dominant
/// distant-fire character.
///
/// Clamping to index 255 instead is observably wrong: rate `0x80` gives
/// `oracle_voice_step` 1 for 22050 Hz samples - a ~11-minute sub-bass
/// drone per shot that saturates the sixteen-voice pool - and step 0 for
/// 11025/5512 Hz samples, which the host treats as instant completion and
/// renders completely silent (the M109 `TANKBOOM.WAV` case).
pub fn positional_rate_q16(distance: i64) -> u32 {
    let index = distance.max(0) >> 22;
    if index > u8::MAX as i64 {
        return POSITIONAL_RATE_BEYOND_TABLE;
    }
    if index == 0 {
        1 << 16
    } else {
        ((327680.0 / (10.0 * index as f64 + 1.0)) + 0.5) as u32
    }
}

/// Rotor-loop gain from the oracle positional volume byte. The byte is a
/// mixer control value, not a linear output amplitude (audio-assets spec
/// §7): it passes through the byte-decoded `00401ded` chain - pre-pan
/// halving, signed pan multiply, rounding, and accumulator scaling. The
/// ownship rotor is front-centre in the cockpit reference frame, pan byte
/// zero. Rotor output then gates/scales the oracle gain as a separate
/// dynamic scalar; there is no invented idle floor. Normalizing the byte
/// linearly instead (byte/255) makes the loop roughly 3.3x louder than the
/// oracle chain at the canonical zero-distance class-4 byte 0x6e.
pub fn rotor_loop_gain(rotor_out: i32, volume_byte: u8) -> f32 {
    let spin = (rotor_out.max(0) as f32 / (1u32 << 30) as f32).min(1.0);
    let (left, right) = oracle_mixer_control_gains((volume_byte as u16) << 8);
    spin * (left + right) / 2.0
}

// Asset decoding (`.KDA` / `.WAV` bytes → PCM, plus the deterministic
// duration measure) lives in cg-asset — the canonical game-format decoding
// layer — so servers and headless hosts share exactly one implementation.
// The playback stack below is the client-only half.
pub use cg_asset::{decode_kda, decode_wav, duration_ticks, DecodedSample};

/// Interleave two mono f32 sample streams into stereo, left first.
/// Lengths are matched to the shorter input.
pub fn interleave_stereo(left: &[f32], right: &[f32]) -> Vec<f32> {
    let n = left.len().min(right.len());
    let mut out = Vec::with_capacity(n * 2);
    for i in 0..n {
        out.push(left[i]);
        out.push(right[i]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kda_decode_header() {
        // ROTOR.KDA stock header: SAMP, len, 0x10000000, zero, shift 1, 0.
        let mut data = Vec::new();
        data.extend_from_slice(b"SAMP");
        data.extend_from_slice(&3u32.to_le_bytes());
        data.extend_from_slice(&0x10000000u32.to_le_bytes());
        data.extend_from_slice(&[0, 0, 1, 0]);
        data.extend_from_slice(&[0x80, 0xff, 0x00]);
        let d = decode_kda(&data).expect("decodes");
        assert_eq!(d.rate, 22050);
        assert_eq!(d.channels, 1);
        assert_eq!(d.samples.len(), 3);
        assert_eq!(d.samples[0], 0.0);
        assert!(d.samples[1] > 0.9);
        assert!(d.samples[2] < -0.9);
    }

    #[test]
    fn wav_decode_walks_chunks() {
        // PCM mono 8-bit with a junk chunk before fmt/data.
        let mut data = Vec::new();
        data.extend_from_slice(b"RIFF");
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(b"WAVE");
        data.extend_from_slice(b"fact");
        data.extend_from_slice(&4u32.to_le_bytes());
        data.extend_from_slice(&0u32.to_le_bytes());
        data.extend_from_slice(b"fmt ");
        data.extend_from_slice(&16u32.to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes()); // PCM
        data.extend_from_slice(&1u16.to_le_bytes()); // mono
        data.extend_from_slice(&22050u32.to_le_bytes());
        data.extend_from_slice(&22050u32.to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&8u16.to_le_bytes());
        data.extend_from_slice(b"data");
        data.extend_from_slice(&2u32.to_le_bytes());
        data.extend_from_slice(&[0x80, 0xc0]);
        let d = decode_wav(&data).expect("decodes");
        assert_eq!(d.rate, 22050);
        assert_eq!(d.channels, 1);
        assert_eq!(d.samples.len(), 2);
        assert_eq!(d.samples[0], 0.0);
        assert!((d.samples[1] - 0.5).abs() < 0.01);
    }

    #[test]
    fn deterministic_duration_uses_decoded_frame_count_and_rate() {
        let mut data = Vec::new();
        data.extend_from_slice(b"SAMP");
        data.extend_from_slice(&368u32.to_le_bytes());
        data.extend_from_slice(&0x10000000u32.to_le_bytes());
        data.extend_from_slice(&[0, 0, 1, 0]);
        data.extend_from_slice(&vec![0x80; 368]);
        assert_eq!(duration_ticks(&data), Some(2));
    }

    #[test]
    fn interleave_matches_shorter() {
        let out = interleave_stereo(&[1.0, 2.0, 3.0], &[4.0, 5.0]);
        assert_eq!(out, vec![1.0, 4.0, 2.0, 5.0]);
    }

    #[test]
    fn ownship_loop_number_follows_inside_tracking_and_missile_override() {
        assert_eq!(
            ownship_loop_sound_number(1, false),
            OWNSHIP_INTERIOR_SOUND_NUMBER
        );
        assert_eq!(
            ownship_loop_sound_number(0, false),
            OWNSHIP_EXTERIOR_SOUND_NUMBER
        );
        assert_eq!(
            ownship_loop_sound_number(1, true),
            OWNSHIP_EXTERIOR_SOUND_NUMBER
        );
        assert_eq!(OWNSHIP_INTERIOR_SOUND_NUMBER, 2, "INSIDE.WAV");
        assert_eq!(OWNSHIP_EXTERIOR_SOUND_NUMBER, 0x25, "COMANCHE.WAV");
    }

    #[test]
    fn positional_volume_uses_exact_oracle_index_bias_and_table() {
        assert_eq!(DISTANCE_VOLUME[0], 0xff);
        assert_eq!(DISTANCE_VOLUME[20], 0x6e);
        assert_eq!(DISTANCE_VOLUME[255], 0x02);
        // Zero distance still carries the deliberate class*5 table bias.
        assert_eq!(positional_volume_byte(0, 0, 0, 4), Some(0x6e));
        assert_eq!(positional_volume_byte(0, 0, 0, 0), Some(0xff));
        // Class 4 shifts distance by 18 before adding 20. A raw displacement
        // of 18 << 18 folds to index 38, whose table byte is 0x48.
        assert_eq!(positional_volume_byte(18 << 18, 0, 0, 4), Some(0x48));
        assert_eq!(positional_volume_byte(0x394a9c58, 0, 0, 31), None);
    }

    #[test]
    fn rotor_gain_uses_oracle_mixer_chain_not_linear_volume_byte() {
        let near_byte = positional_volume_byte(0, 0, 0, ROTOR_LOOP_RANGE_CLASS as u32).unwrap();
        assert_eq!(near_byte, 0x6e, "canonical zero-distance class-4 byte");
        assert_eq!(rotor_loop_gain(0, near_byte), 0.0);
        let full = rotor_loop_gain(0x4000_0000, near_byte);
        // Byte-decoded chain at centered pan: volume 110 >> 1 = 55, pan
        // coefficient 76, rounded/doubled product high byte 0x21, mixer
        // coefficient 33/256. The linear byte/255 normalization this
        // replaces was roughly 3.3x too loud (0.431 vs 0.129).
        assert!((full - (33.0 / 256.0)).abs() < 0.000_001);
        let half = rotor_loop_gain(0x2000_0000, near_byte);
        assert!((half - full * 0.5).abs() < 0.000_001);
    }

    #[test]
    fn ground_engine_bed_gain_is_quiet_but_inside_the_oracle_chain() {
        let near_byte = positional_volume_byte(0, 0, 0, ROTOR_LOOP_RANGE_CLASS as u32).unwrap();
        assert_eq!(
            scale_oracle_volume_byte(near_byte, GROUND_ENGINE_BED_VOLUME_SCALE),
            55,
            "the host quiet trim halves the zero-distance class-4 control byte"
        );
        let gain = ground_engine_bed_gain(near_byte);
        // Volume 55 follows the same integer chain as the rotor test: 55 >> 1
        // is 27, and the centered-pan product rounds to coefficient 17/256.
        // This keeps the bed far below the full 33/256 rotor-loop amplitude.
        assert!((gain - (17.0 / 256.0)).abs() < 0.000_001);
        assert_eq!(GROUND_ENGINE_BED_RATE_Q16, 0x8000);
    }

    #[test]
    fn positional_rate_table_formula_matches_oracle_endpoints() {
        assert_eq!(positional_rate_q16(0), 0x10000);
        assert_eq!(positional_rate_q16(1 << 0x16), 0x745d);
        assert_eq!(positional_rate_q16(2 << 0x16), 0x3cf4);
        assert_eq!(positional_rate_q16(3 << 0x16), 0x294a);
        assert_eq!(positional_rate_q16(4 << 0x16), 0x1f38);
        assert_eq!(positional_rate_q16(20 << 0x16), 0x065e);
        assert_eq!(positional_rate_q16(100 << 0x16), 0x0147);
        assert_eq!(positional_rate_q16(255 << 0x16), 0x0080);
    }

    #[test]
    fn positional_rate_beyond_table_yields_short_ticks_not_degenerate_steps() {
        // Index 256 is ~192 ft; every ordinary engagement is past the table.
        assert_eq!(
            positional_rate_q16(256 << 0x16),
            POSITIONAL_RATE_BEYOND_TABLE
        );
        assert_eq!(
            positional_rate_q16(3666 << 0x16),
            POSITIONAL_RATE_BEYOND_TABLE
        );
        // 22050 Hz report (rate shift 1): ~223 output frames ≈ 10 ms.
        let gun_step =
            oracle_voice_step(POSITIONAL_RATE_BEYOND_TABLE, 1, ORACLE_MIXER_QUALITY_SHIFT);
        assert!(gun_step > 0);
        let gun_frames = oracle_sample_output_frames(28_450, gun_step);
        assert!((200..=260).contains(&gun_frames));
        // 11025 Hz tank report (rate shift 2): nonzero step, ~300 frames.
        let tank_step =
            oracle_voice_step(POSITIONAL_RATE_BEYOND_TABLE, 2, ORACLE_MIXER_QUALITY_SHIFT);
        assert!(tank_step > 0);
        let tank_frames = oracle_sample_output_frames(18_965, tank_step);
        assert!((250..=350).contains(&tank_frames));
        // The old clamp-255 endpoint must not come back: it produced step 1
        // (~11-minute drones) for 22050 Hz and step 0 (silence) for 11025 Hz.
        let clamped = oracle_voice_step(0x80, 1, ORACLE_MIXER_QUALITY_SHIFT);
        assert_eq!(clamped, 1);
        assert_eq!(oracle_voice_step(0x80, 2, ORACLE_MIXER_QUALITY_SHIFT), 0);
    }

    #[test]
    fn pan_table_cardinals_and_rear_phase_inversion_are_byte_exact() {
        let (front_l, front_r) = pan_coefficients(0x00);
        assert!((front_l - 76.0 / 127.0).abs() < 0.0001);
        assert!((front_r - 76.0 / 127.0).abs() < 0.0001);
        assert_eq!(pan_coefficients(0x40), (1.0, 0.0));
        assert_eq!(pan_coefficients(0xc0), (0.0, 1.0));
        let (rear_l, rear_r) = pan_coefficients(0x80);
        assert!((rear_l - 76.0 / 127.0).abs() < 0.0001);
        assert!((rear_r + 76.0 / 127.0).abs() < 0.0001);
        let stereo = pan_mono_samples(&[0.5], 0x40);
        assert_eq!(stereo, vec![0.5, 0.0]);
    }

    #[test]
    fn oracle_mixer_gain_includes_volume_shift_rounding_and_negative_asymmetry() {
        // Front-centre full volume: pan +76 and volume 0xff first becomes
        // 0x7f, yielding synthesized multiply coefficient 76/256 rather
        // than the approximately 76/127 amplitude of the raw pan table.
        assert_eq!(
            oracle_mixer_control_gains(0xff00),
            (76.0 / 256.0, 76.0 / 256.0)
        );
        // Hard left/right reach coefficient 127/256 in only one channel.
        assert_eq!(oracle_mixer_control_gains(0xff40), (127.0 / 256.0, 0.0));
        assert_eq!(oracle_mixer_control_gains(0xffc0), (0.0, 127.0 / 256.0));
        // Rear-centre right uses the negative pan byte. Wrapping arithmetic
        // plus the oracle's negated high-byte index makes the exact magnitude
        // 75/256, not the positive side's 76/256.
        assert_eq!(
            oracle_mixer_control_gains(0xff80),
            (76.0 / 256.0, -75.0 / 256.0)
        );
        assert_eq!(oracle_mixer_control_gains(0x0000), (0.0, 0.0));
    }

    #[test]
    fn oracle_mixer_loop_source_uses_live_control_word_without_restart() {
        let control = std::sync::Arc::new(std::sync::atomic::AtomicU16::new(0xff00));
        let mut source = OracleMixerLoopSource::new(vec![1.0], 44100, control.clone());
        assert_eq!(source.next(), Some(76.0 / 256.0));
        assert_eq!(source.next(), Some(76.0 / 256.0));
        control.store(0xff40, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(source.next(), Some(127.0 / 256.0));
        assert_eq!(source.next(), Some(0.0));
    }

    #[test]
    fn sound_master_uses_oracle_os_mixer_word_outside_the_byte_chain() {
        assert_eq!(oracle_os_mixer_volume_word(0), 0);
        assert_eq!(oracle_os_mixer_volume_word(5), 0xa000);
        assert_eq!(oracle_os_mixer_volume_word(7), 0xe000);
        assert_eq!(oracle_os_mixer_volume_word(8), 0xffff);

        let mixer = SfxMixer::from_sound_volume_index(5);
        assert_eq!(mixer.master_volume, 0xa000, "oracle default G=5 is 5 << 13");
        assert_eq!(mixer.category_control(0x6e00, SfxCategory::Rotor), 0x6e00);
        let master = 0xa000 as f32 / 0xffff as f32;
        assert_eq!(
            mixer.output_control_gains(0x6e00, SfxCategory::Rotor),
            ((33.0 / 256.0) * master, (33.0 / 256.0) * master),
            "G is the oracle's post-chain OS line scalar, not a packed volume-byte trim"
        );
    }

    #[test]
    fn sound_mixer_category_trims_scale_control_bytes_before_the_oracle_amplitude_chain() {
        assert_eq!(
            scale_oracle_volume_byte(0x6e, ORACLE_VOLUME_SCALE_FULL),
            0x6e
        );
        assert_eq!(scale_oracle_volume_byte(0x6e, 0), 0);
        // Truncating control-domain scaling: 110 * 64 / 128 = 55, while
        // 255 * 64 / 128 = 127. Full scale is an exact identity.
        assert_eq!(scale_oracle_volume_byte(0x6e, 0x40), 55);
        assert_eq!(scale_oracle_volume_byte(0xff, 0x40), 127);

        let mixer = SfxMixer {
            master_volume: 0xffff,
            category_scales: [ORACLE_VOLUME_SCALE_FULL; SfxCategory::COUNT],
        }
        .with_category_scale(SfxCategory::Weapons, 0x40);
        assert_eq!(
            mixer.scale_category_volume_byte(0x6e, SfxCategory::Rotor),
            0x6e
        );
        assert_eq!(
            mixer.scale_category_volume_byte(0x6e, SfxCategory::Weapons),
            55
        );
        assert_eq!(mixer.category_control(0x6e40, SfxCategory::Weapons), 0x3740);
        // The scaled control byte 0x37 enters the oracle chain: (0x37 >> 1)
        // * pan 76 rounds to coefficient 17/256. A naive post-chain multiplier
        // of the unscaled 33/256 coefficient would instead produce 16.5/256,
        // a value the integer mixer cannot represent.
        assert_eq!(
            mixer.output_control_gains(0x6e00, SfxCategory::Weapons),
            (17.0 / 256.0, 17.0 / 256.0)
        );
        assert_eq!(SfxCategory::for_sound_number(3), SfxCategory::Rotor);
        assert_eq!(SfxCategory::for_sound_number(12), SfxCategory::Weapons);
        assert_eq!(SfxCategory::for_sound_number(6), SfxCategory::Explosions);
        assert_eq!(SfxCategory::for_sound_number(20), SfxCategory::Speech);
        assert_eq!(SfxCategory::for_sound_number(41), SfxCategory::Effects);
        assert_eq!(
            SfxCategory::for_asset_name("INST001.WAV"),
            SfxCategory::Speech
        );
    }

    #[test]
    fn shared_sound_mixer_updates_live_loop_scaling_without_rewriting_scanner_control() {
        let mixer = std::sync::Arc::new(SharedSfxMixer::new(SfxMixer {
            master_volume: 0xffff,
            category_scales: [ORACLE_VOLUME_SCALE_FULL; SfxCategory::COUNT],
        }));
        let control = std::sync::Arc::new(std::sync::atomic::AtomicU16::new(0xff00));
        let mut source = OracleMixerLoopSource::new_categorized(
            vec![1.0],
            44100,
            control.clone(),
            std::sync::Arc::clone(&mixer),
            SfxCategory::Rotor,
        );
        assert_eq!(source.next(), Some(76.0 / 256.0));
        assert_eq!(source.next(), Some(76.0 / 256.0));
        mixer.store(
            SfxMixer {
                master_volume: 0xffff,
                category_scales: [ORACLE_VOLUME_SCALE_FULL; SfxCategory::COUNT],
            }
            .with_category_scale(SfxCategory::Rotor, 0x40),
        );
        assert_eq!(source.next(), Some(38.0 / 256.0));
        assert_eq!(source.next(), Some(38.0 / 256.0));
        mixer.store(SfxMixer::from_sound_volume_index(0));
        assert_eq!(source.next(), Some(0.0));
        assert_eq!(source.next(), Some(0.0));
        assert_eq!(
            control.load(std::sync::atomic::Ordering::Relaxed),
            0xff00,
            "the scanner's logical oracle control word is not rewritten by output mixing"
        );
    }

    #[test]
    fn music_volume_settings_follow_their_distinct_oracle_chains() {
        // In-game MIDI: linear setting * 0x2000 in the Windows synth-line
        // domain, clamped to 0xffff. UI indices cycle only 0..=7; byte 8 is
        // the first saturating out-of-menu value.
        assert_eq!(in_game_music_output_gain(0), 0.0);
        assert!(
            (in_game_music_output_gain(2) - (0x4000 as f32 / 0xffff as f32)).abs() < f32::EPSILON
        );
        assert!(
            (in_game_music_output_gain(7) - (0xe000 as f32 / 0xffff as f32)).abs() < f32::EPSILON
        );
        assert_eq!(in_game_music_output_gain(8), 1.0);

        // Frontend digitized music: nonlinear control-byte table followed by
        // the software mixer's hard-pan amplitude chain. Index 3 yields
        // 15/256, not the naive linear value 31/128.
        assert_eq!(menu_music_volume_byte(3), 0x1f);
        assert!((menu_music_output_gain(3) - (15.0 / 256.0)).abs() < 0.000_001);
        assert!((menu_music_output_gain(7) - (64.0 / 256.0)).abs() < 0.000_001);
        assert_eq!(menu_music_output_gain(0), 0.0);
    }

    #[test]
    fn warnlock_voice_gate_is_paint_and_mod32_cadence() {
        assert!(warnlock_voice_due(0, 0, true, 3));
        assert!(warnlock_voice_due(32, 9, true, 1));
        assert!(!warnlock_voice_due(31, 0, true, 3));
        assert!(!warnlock_voice_due(33, 0, true, 3));
        assert!(!warnlock_voice_due(32, 10, true, 3));
        assert!(!warnlock_voice_due(32, 0, false, 3));
        assert!(!warnlock_voice_due(32, 0, true, 0));
    }

    #[test]
    fn torque_warning_gate_is_byte_decoded_gauge_stress_threshold() {
        // 0x1db is the byte-decoded 004afcae gauge flash threshold: stress
        // at or below it is silent even at a 32-tick boundary; above it the
        // voice agrees with the flashing gauge.
        assert!(!torque_warning_eligible(true, 50, 0x1db));
        assert!(torque_warning_eligible(true, 50, 0x1dc));
        assert!(!torque_warning_eligible(false, 50, 0x1dc));
        assert!(!torque_warning_eligible(true, 0, 0x1dc));
    }

    #[test]
    fn warntorq_voice_gate_is_eligibility_and_mod32_cadence() {
        assert!(warntorq_voice_due(0, true, 50, 600));
        assert!(warntorq_voice_due(32, true, 50, 600));
        assert!(!warntorq_voice_due(31, true, 50, 600));
        assert!(!warntorq_voice_due(33, true, 50, 600));
        assert!(!warntorq_voice_due(32, true, 50, 400));
        assert!(!warntorq_voice_due(32, false, 50, 600));
        assert!(!warntorq_voice_due(32, true, 0, 600));
    }

    fn voice_entry(number: u8) -> VoiceQueueEntry {
        VoiceQueueEntry::new(VoiceSampleRef::Numbered(number), 0xc000, 0)
    }

    #[test]
    fn voice_queue_chains_fifo_and_normalizes_default_rate() {
        assert!(oracle_resolve_sample_number(0x40));
        assert!(!oracle_resolve_sample_number(0x41));
        let mut invalid_voice = OracleVoiceQueue::default();
        assert_eq!(
            invalid_voice.submit(voice_entry(0x41)),
            VoiceQueueSubmit::InvalidSample
        );
        assert_eq!(
            invalid_voice.submit(VoiceQueueEntry::default()),
            VoiceQueueSubmit::InvalidSample
        );

        let mut voice = OracleVoiceQueue::default();
        assert_eq!(voice.submit(voice_entry(1)), VoiceQueueSubmit::Started);
        assert_eq!(voice.submit(voice_entry(2)), VoiceQueueSubmit::Queued);
        assert_eq!(voice.submit(voice_entry(3)), VoiceQueueSubmit::Queued);
        assert_eq!(voice.queued_len(), 2);
        assert_eq!(voice.active().unwrap().rate_q16, 0x10000);
        assert_eq!(
            voice.finish_current(),
            VoiceQueueAdvance::Next(voice_entry(2).oracle_normalized())
        );
        assert_eq!(
            voice.finish_current(),
            VoiceQueueAdvance::Next(voice_entry(3).oracle_normalized())
        );
        assert_eq!(voice.finish_current(), VoiceQueueAdvance::Idle);
        assert_eq!(voice.active(), None);
    }

    #[test]
    fn voice_queue_ring_accepts_31_and_drops_when_full() {
        let mut voice = OracleVoiceQueue::default();
        assert_eq!(voice.submit(voice_entry(0)), VoiceQueueSubmit::Started);
        for number in 1..=31 {
            assert_eq!(
                voice.submit(voice_entry(number)),
                VoiceQueueSubmit::Queued,
                "entry {number}"
            );
        }
        assert_eq!(voice.queued_len(), ORACLE_VOICE_QUEUE_CAPACITY);
        assert_eq!(voice.submit(voice_entry(32)), VoiceQueueSubmit::Full);
        assert_eq!(voice.queued_len(), ORACLE_VOICE_QUEUE_CAPACITY);
        let queued = voice.queued_entries();
        assert_eq!(queued.len(), 31);
        assert_eq!(queued.first().unwrap().sample, VoiceSampleRef::Numbered(1));
        assert_eq!(queued.last().unwrap().sample, VoiceSampleRef::Numbered(31));
        for number in 1..=31 {
            assert_eq!(
                voice.finish_current(),
                VoiceQueueAdvance::Next(voice_entry(number).oracle_normalized()),
                "fifo order at ring-wrap boundary {number}"
            );
        }
        assert_eq!(voice.finish_current(), VoiceQueueAdvance::Idle);
    }

    #[test]
    fn voice_queue_loop_binding_restarts_only_after_queued_chain() {
        let mut voice = OracleVoiceQueue::default();
        voice.start_looping(voice_entry(9));
        assert_eq!(voice.submit(voice_entry(10)), VoiceQueueSubmit::Queued);
        assert_eq!(
            voice.finish_current(),
            VoiceQueueAdvance::Next(voice_entry(10).oracle_normalized())
        );
        assert_eq!(
            voice.finish_current(),
            VoiceQueueAdvance::RestartedLoop(voice_entry(9).oracle_normalized())
        );

        let mut stolen = OracleVoiceQueue::default();
        stolen.start_interrupting(voice_entry(1));
        assert_eq!(stolen.submit(voice_entry(2)), VoiceQueueSubmit::Queued);
        stolen.start_looping(voice_entry(9));
        assert_eq!(
            stolen.queued_len(),
            1,
            "00401cbe does not clear entries already queued on the victim"
        );
        assert_eq!(
            stolen.finish_current(),
            VoiceQueueAdvance::Next(voice_entry(2).oracle_normalized())
        );
        assert_eq!(
            stolen.finish_current(),
            VoiceQueueAdvance::RestartedLoop(voice_entry(9).oracle_normalized())
        );
    }

    #[test]
    fn mixer_allocation_scans_activity_and_same_sample_ties_then_interrupts() {
        let mut pool = OracleMixerVoices::default();
        assert_eq!(
            pool.allocate_voice(VoiceSampleRef::Numbered(1)),
            Some(15),
            "all idle ties scan downward and keep slot 15"
        );

        for index in 0..16 {
            pool.set_activity(index, 0xff);
        }
        assert_eq!(
            pool.allocate_voice(VoiceSampleRef::Numbered(1)),
            None,
            "all saturated voices reject a new sample"
        );
        pool.set_activity(4, 0x20);
        pool.set_activity(9, 0x20);
        assert_eq!(
            pool.allocate_voice(VoiceSampleRef::Numbered(1)),
            Some(9),
            "equal quietest activity keeps the higher-scanned slot"
        );

        let same = voice_entry(7);
        pool.voice_mut(3).start_interrupting(same);
        pool.set_activity(3, 0x20);
        assert_eq!(
            pool.allocate_voice(VoiceSampleRef::Numbered(7)),
            Some(3),
            "equal-activity same-sample voices win the tie"
        );

        pool.voice_mut(3).submit(voice_entry(8));
        assert_eq!(pool.voice(3).queued_len(), 1);
        assert_eq!(pool.sound_play(voice_entry(7), 0xc0), Some(3));
        assert_eq!(
            pool.voice(3).active().unwrap().sample,
            VoiceSampleRef::Numbered(7)
        );
        assert_eq!(
            pool.voice(3).queued_len(),
            0,
            "sound_play allocation steals and clears the victim queue"
        );

        let mut persistent = OracleMixerVoices::default();
        for index in 0..16 {
            persistent.set_activity(index, 0xff);
        }
        persistent.voice_mut(15).start_interrupting(voice_entry(1));
        assert_eq!(
            persistent.voice_mut(15).submit(voice_entry(2)),
            VoiceQueueSubmit::Queued
        );
        persistent.set_activity(15, 0x20);
        assert_eq!(persistent.sound_voice_steal(voice_entry(9), 0xc0), Some(15));
        assert_eq!(
            persistent.voice(15).active().unwrap().sample,
            VoiceSampleRef::Numbered(9)
        );
        assert_eq!(
            persistent.voice(15).queued_len(),
            1,
            "004016b0/00401cbe preserve victim ring entries"
        );
    }

    #[test]
    fn oracle_voice_step_matches_disassembly_arithmetic() {
        // step = rate >> ((7 - quality + sample_shift) mod 32), decoded from
        // 00401ded (`mov cl,7; sub cl,[quality]; add cl,[sample+0xe]; shr esi,cl`).
        assert_eq!(oracle_voice_step(0x10000, 1, 0), 0x100, "22050 Hz sample at unit rate and 44100 Hz output steps half an input frame per output frame");
        assert_eq!(
            oracle_voice_step(0x10000, 2, 0),
            0x80,
            "11025 Hz sample at unit rate"
        );
        assert_eq!(
            oracle_voice_step(0x10000, 0, 0),
            0x200,
            "44100 Hz sample at unit rate steps one input frame per output frame"
        );
        assert_eq!(
            oracle_voice_step(0x180, 1, 0),
            1,
            "the artillery gap rate stretches silence to the radio pause"
        );
        assert_eq!(
            oracle_voice_step(0x20000, 1, 0),
            0x200,
            "double rate doubles the step"
        );
        assert_eq!(
            oracle_voice_step(0x10000, 1, 1),
            0x200,
            "quality shift 1 halves the output rate and doubles the step"
        );
    }

    #[test]
    fn oracle_chain_position_machine_is_byte_exact() {
        // pos_init = -((len-1) << 9) - step in wrapping u32, from 00401ec8
        // (`mov eax,[edx+4]; dec eax; shl eax,9; neg eax; sub eax,esi`).
        assert_eq!(
            oracle_voice_position_init(4, 0x200),
            0u32.wrapping_sub(3 << 9).wrapping_sub(0x200)
        );
        assert_eq!(
            oracle_voice_position_init(0x56, 1),
            0u32.wrapping_sub(0x55 << 9).wrapping_sub(1)
        );

        // Natural-rate playback (step 512 = one input frame per output
        // frame) terminates after len-1 contributing frames: the carry-out
        // addition ends the sample exactly when the counter wraps.
        assert_eq!(oracle_sample_output_frames(4, 0x200), 3);
        assert_eq!(oracle_sample_output_frames(2, 0x100), 2);
        // The oracle edge case: a one-frame sample carries immediately and
        // contributes zero output frames.
        assert_eq!(oracle_sample_output_frames(1, 0x200), 0);
        // Half-rate stepping (step 256) doubles the coverage of len-1
        // input frames: ceil(((len-1)*512+step)/step)-1.
        assert_eq!(oracle_sample_output_frames(4, 0x100), 6);
        // The artillery gap: 86 input frames at step 1 occupy
        // 85*512 output frames - ~1.98 s of radio silence at the stock
        // 22050 Hz output rate.
        assert_eq!(oracle_sample_output_frames(0x56, 1), 85 * 512);
        // Zero step never terminates in the oracle machine.
        assert_eq!(oracle_sample_output_frames(100, 0), 0);
    }

    #[test]
    fn oracle_chain_read_indices_are_nearest_neighbour_backwards_from_end() {
        // At natural rate the stepper reads consecutive input bytes once
        // each, indexed backward from the patched payload end pointer.
        let indices = oracle_sample_read_indices(4, 0x200);
        assert_eq!(indices, vec![1, 2, 3]);
        // Half-rate stepping repeats indices in nondecreasing order with no
        // interpolation positions in between.
        let stretched = oracle_sample_read_indices(4, 0x100);
        assert_eq!(stretched.len(), 6);
        assert!(stretched.windows(2).all(|pair| pair[0] <= pair[1]));
        assert_eq!(*stretched.last().unwrap(), 3);
    }

    fn chain_segment(
        values: &[f32],
        control: u16,
        rate_q16: u32,
        rate_shift: u32,
    ) -> OracleChainSegment {
        OracleChainSegment {
            input: std::sync::Arc::new(values.to_vec()),
            rate_shift,
            control,
            rate_q16,
        }
    }

    #[test]
    fn chain_source_transitions_are_gapless_with_fresh_positions() {
        // Two segments with distinct sample signatures, both at unit rate
        // under the stock quality shift (step 0x400). Pan 0x40 is full left;
        // its oracle synthesized coefficient at full volume is 127/256.
        let shared = std::sync::Arc::new(std::sync::Mutex::new(OracleChainShared::default()));
        {
            let mut guard = shared.lock().unwrap();
            guard
                .segments
                .push_back(chain_segment(&[0.11, 0.21, 0.31, 0.41], 0xff40, 0x10000, 0));
            guard
                .segments
                .push_back(chain_segment(&[0.52, 0.62, 0.72], 0xff40, 0x10000, 0));
        }
        let mut source = OracleChainSource::new(std::sync::Arc::clone(&shared));
        let frames_a = oracle_sample_output_frames(4, 0x400) as usize;
        let frames_b = oracle_sample_output_frames(3, 0x400) as usize;
        assert_eq!(frames_a, 2);
        assert_eq!(frames_b, 1);

        // Pull exactly the first segment's frames: stereo pairs, left loud.
        let mut first_frames = Vec::new();
        for _ in 0..frames_a {
            let left = source.next().expect("left frame");
            let right = source.next().expect("right frame");
            first_frames.push((left, right));
        }
        // Completion is recorded exactly at the final emitted frame of the
        // segment, not before.
        assert_eq!(
            shared.lock().unwrap().completed,
            1,
            "first segment completes at its exact final output frame"
        );
        // Doubled stepping reads input indices 1 and 3 (oracle
        // backward-from-end indexing), with the byte-exact full-left oracle
        // mixer coefficient.
        let gain = 127.0 / 256.0;
        assert!((first_frames[0].0 - 0.21 * gain).abs() < 0.0001);
        assert!((first_frames[1].0 - 0.41 * gain).abs() < 0.0001);
        assert!(first_frames.iter().all(|&(_, right)| right == 0.0));

        // The very next output frame already belongs to the second segment:
        // no inserted silence, no repeated frame, and a fresh position
        // counter (no fractional carry-over from the first segment).
        let left = source.next().expect("chained frame left");
        assert!(
            (left - 0.62 * gain).abs() < 0.0001,
            "chained continuation starts at the second segment's fresh position"
        );
        let right = source.next().expect("chained frame right");
        assert_eq!(right, 0.0);
        assert_eq!(
            shared.lock().unwrap().completed,
            2,
            "the single-frame second segment completes with its only stereo frame"
        );

        // Drain the rest: the stream ends exactly after the second
        // segment's frame count, with both completions recorded in order.
        let mut rest = 0usize;
        while source.next().is_some() {
            rest += 1;
        }
        assert_eq!(
            rest,
            (frames_b - 1) * 2,
            "total physical length is exactly the per-segment oracle frame counts"
        );
        assert_eq!(shared.lock().unwrap().completed, 2);
    }

    #[test]
    fn chain_source_streams_exact_half_rate_stepper_indices() {
        // A rate-shift-1 asset under the stock quality shift steps at 0x200.
        // The live source must reproduce the oracle position machine one
        // frame at a time: repeated nondecreasing input reads, exact output
        // length, and completion only after the final stereo frame's right
        // channel.
        let input = [0.11, 0.21, 0.31, 0.41];
        let shared = std::sync::Arc::new(std::sync::Mutex::new(OracleChainShared::default()));
        shared
            .lock()
            .unwrap()
            .segments
            .push_back(chain_segment(&input, 0xff40, 0x10000, 1));
        let mut source = OracleChainSource::new(std::sync::Arc::clone(&shared));
        let step = oracle_voice_step(0x10000, 1, ORACLE_MIXER_QUALITY_SHIFT);
        assert_eq!(step, 0x200);
        let frames = oracle_sample_output_frames(input.len() as u32, step) as usize;
        let indices = oracle_sample_read_indices(input.len() as u32, step);
        assert_eq!(indices.len(), frames);
        let gain = 127.0 / 256.0;
        for frame in 0..frames {
            let left = source.next().expect("left channel");
            assert!((left - input[indices[frame] as usize] * gain).abs() < 0.0001);
            if frame + 1 == frames {
                assert_eq!(
                    shared.lock().unwrap().completed,
                    0,
                    "completion waits for the whole final stereo frame"
                );
            }
            let right = source.next().expect("right channel");
            assert_eq!(right, 0.0);
        }
        assert_eq!(shared.lock().unwrap().completed, 1);
        assert_eq!(source.next(), None);
    }

    #[test]
    fn independent_one_shot_chains_overlap_without_sharing_position() {
        let mixer = std::sync::Arc::new(SharedSfxMixer::default());
        let segment = || chain_segment(&[0.2, 0.4, 0.6, 0.8], 0xff00, 0x10000, 1);
        let mut first = OracleChainSource::independent_one_shot_with_sound_mixer(
            segment(),
            std::sync::Arc::clone(&mixer),
        );
        let mut second = OracleChainSource::independent_one_shot_with_sound_mixer(
            segment(),
            std::sync::Arc::clone(&mixer),
        );
        let first_frame = (first.next(), first.next());
        let second_frame = (second.next(), second.next());
        assert_eq!(first_frame, second_frame);
        assert!(matches!(first_frame.0, Some(value) if value != 0.0));
        while first.next().is_some() {}
        assert!(
            second.next().is_some(),
            "draining one independent report must not consume or interrupt the overlapping report"
        );
    }

    #[test]
    fn chain_source_zero_frame_segments_complete_immediately_in_order() {
        // Oracle edge case: a one-frame sample contributes zero output
        // frames but still occupies its chain slot and completes in order.
        let shared = std::sync::Arc::new(std::sync::Mutex::new(OracleChainShared::default()));
        {
            let mut guard = shared.lock().unwrap();
            guard
                .segments
                .push_back(chain_segment(&[0.5], 0xff40, 0x10000, 0));
            guard
                .segments
                .push_back(chain_segment(&[0.11, 0.21, 0.31], 0xff40, 0x10000, 0));
        }
        let mut source = OracleChainSource::new(std::sync::Arc::clone(&shared));
        let first = source
            .next()
            .expect("second segment still emits after the empty first");
        assert!((first - 0.21 * (127.0 / 256.0)).abs() < 0.0001);
        assert!(
            shared.lock().unwrap().completed >= 1,
            "the zero-frame segment completed without emitting silence"
        );
    }

    #[test]
    fn chain_completion_pops_logical_entries_per_entry_not_per_chain() {
        // Behavioral contract of the host plumbing: one logical ring pop per
        // physical segment completion, in FIFO order, with the oracle commit
        // activity byte following the newly active sample.
        let mut voice = OracleVoiceQueue::default();
        assert_eq!(
            voice.submit(VoiceQueueEntry::new(
                VoiceSampleRef::Numbered(0x14),
                0xc020,
                0
            )),
            VoiceQueueSubmit::Started
        );
        assert_eq!(
            voice.submit(VoiceQueueEntry::new(
                VoiceSampleRef::EmbeddedArtilleryGap,
                0xc0e0,
                0x180
            )),
            VoiceQueueSubmit::Queued
        );
        assert_eq!(
            voice.submit(VoiceQueueEntry::new(
                VoiceSampleRef::Numbered(0x15),
                0xc0e0,
                0
            )),
            VoiceQueueSubmit::Queued
        );

        // First physical completion: CPLT029 ends, the embedded gap becomes
        // active while one entry remains queued.
        let gap = VoiceQueueEntry::new(VoiceSampleRef::EmbeddedArtilleryGap, 0xc0e0, 0x180)
            .oracle_normalized();
        let base =
            VoiceQueueEntry::new(VoiceSampleRef::Numbered(0x15), 0xc0e0, 0).oracle_normalized();
        assert_eq!(voice.finish_current(), VoiceQueueAdvance::Next(gap));
        assert_eq!(
            voice.active().unwrap().sample,
            VoiceSampleRef::EmbeddedArtilleryGap
        );
        assert_eq!(
            voice.queued_len(),
            1,
            "BASE012 still waits while the gap plays"
        );
        // Second completion: BASE012 activates; the ring is empty but the
        // voice is not idle.
        assert_eq!(voice.finish_current(), VoiceQueueAdvance::Next(base));
        assert_eq!(
            voice.active().unwrap().sample,
            VoiceSampleRef::Numbered(0x15)
        );
        // Final completion retires the voice with no loop restart.
        assert_eq!(voice.finish_current(), VoiceQueueAdvance::Idle);
    }

    #[test]
    fn positional_one_shot_is_silence_delay_then_report_at_pitch() {
        // Oracle tail 0040dc59..0040dc76: the distance-table rate belongs to
        // the embedded silence template (the speed-of-sound delay), and the
        // real numbered sample queues behind it at the pitch rate. Playing
        // the report itself at the distance rate - the previous host shape -
        // stretched mid-range reports into seconds of slow audio and
        // collapsed distant ones into ~10 ms ticks.
        let distance = 100i64 << 0x16;
        let delay_rate = positional_rate_q16(distance);
        let entries = positional_one_shot_entries(7, 0x6e40, delay_rate, 0);
        assert_eq!(entries[0].sample, VoiceSampleRef::EmbeddedArtilleryGap);
        assert_eq!(entries[0].rate_q16, delay_rate);
        assert_eq!(entries[1].sample, VoiceSampleRef::Numbered(7));
        assert_eq!(
            entries[1].rate_q16, 0,
            "pitch 0 normalizes to the oracle default 0x10000 at enqueue"
        );
        assert_eq!(
            entries[0].control, entries[1].control,
            "both segments share the positional control word"
        );
        assert_eq!(entries[0].pan(), 0x40);
        assert_eq!(entries[0].volume(), 0x6e);
    }

    #[test]
    fn positional_chain_emits_delay_silence_then_full_rate_report() {
        // End-to-end shape through the physical chain source: the delay
        // segment contributes exactly its oracle position-machine frame
        // count of zeros, then the report segment plays at its own rate
        // with no gap and no carry-over.
        let distance = 100i64 << 0x16;
        let delay_rate = positional_rate_q16(distance);
        let delay_step = oracle_voice_step(delay_rate, 1, ORACLE_MIXER_QUALITY_SHIFT);
        let delay_frames =
            oracle_sample_output_frames(ARTILLERY_GAP_FRAMES as u32, delay_step) as usize;
        assert!(
            delay_frames > 1000,
            "a class-2 mid-distance report delays by roughly a second, not milliseconds"
        );

        let shared = std::sync::Arc::new(std::sync::Mutex::new(OracleChainShared::default()));
        {
            let mut guard = shared.lock().unwrap();
            guard.segments.push_back(chain_segment(
                &vec![0.0; ARTILLERY_GAP_FRAMES],
                0x6e00,
                delay_rate,
                1,
            ));
            guard
                .segments
                .push_back(chain_segment(&[0.5, -0.5, 0.5], 0xff00, 0x10000, 1));
        }
        let mut source = OracleChainSource::new(std::sync::Arc::clone(&shared));
        // Drain the delay: every emitted sample must be exactly zero.
        for _ in 0..delay_frames * 2 {
            assert_eq!(source.next(), Some(0.0), "delay segment emits only silence");
        }
        assert_eq!(
            shared.lock().unwrap().completed,
            1,
            "the delay completes before the report's first frame"
        );
        // The report then plays at the natural 22050 Hz rate: three input
        // frames step at 0x200 and contribute two output frames.
        let report_step = oracle_voice_step(0x10000, 1, ORACLE_MIXER_QUALITY_SHIFT);
        let report_frames = oracle_sample_output_frames(3, report_step) as usize;
        assert_eq!(report_frames, 2);
        let indices = oracle_sample_read_indices(3, report_step);
        let gain = oracle_mixer_control_gains(0xff00).0;
        for frame in 0..report_frames {
            let left = source.next().expect("report frame");
            assert!((left - [0.5f32, -0.5, 0.5][indices[frame] as usize] * gain).abs() < 0.0001);
            source.next().expect("report right channel");
        }
        assert_eq!(shared.lock().unwrap().completed, 2);
    }

    #[test]
    fn rate_shift_classification_inverts_samp_classes() {
        assert_eq!(oracle_rate_shift_for_rate(44100), 0);
        assert_eq!(oracle_rate_shift_for_rate(22050), 1);
        assert_eq!(oracle_rate_shift_for_rate(11025), 2);
        assert_eq!(oracle_rate_shift_for_rate(ARTILLERY_GAP_RATE), 1);
    }

    #[test]
    fn artillery_launch_report_sequence_is_byte_exact() {
        let entries = artillery_launch_report_entries();
        assert_eq!(
            entries[0],
            VoiceQueueEntry::new(VoiceSampleRef::Numbered(0x14), 0xc020, 0)
        );
        assert_eq!(
            entries[1],
            VoiceQueueEntry::new(VoiceSampleRef::EmbeddedArtilleryGap, 0xc0e0, 0x180)
        );
        assert_eq!(
            entries[2],
            VoiceQueueEntry::new(VoiceSampleRef::Numbered(0x15), 0xc0e0, 0)
        );
        assert_eq!(ARTILLERY_GAP_FRAMES, 0x56);
        assert_eq!(ARTILLERY_GAP_RATE, 22050);

        let mut voice = OracleVoiceQueue::default();
        assert_eq!(voice.submit(entries[0]), VoiceQueueSubmit::Started);
        assert_eq!(voice.submit(entries[1]), VoiceQueueSubmit::Queued);
        assert_eq!(voice.submit(entries[2]), VoiceQueueSubmit::Queued);
        assert_eq!(
            voice.finish_current(),
            VoiceQueueAdvance::Next(entries[1].oracle_normalized())
        );
        assert_eq!(
            voice.finish_current(),
            VoiceQueueAdvance::Next(entries[2].oracle_normalized())
        );
        assert_eq!(voice.finish_current(), VoiceQueueAdvance::Idle);
    }

    #[test]
    fn doppler_rate_matches_fixed_point_oracle_chain_at_sampled_inputs() {
        assert_eq!(
            object_loop_doppler_rate_q16(0x10000, 0, 0, 0, 0, 0),
            0x10000
        );
        assert_eq!(
            object_loop_doppler_rate_q16(0x10000, 0, 0, 0x1000, 0, 0),
            0x100bf
        );
        assert_eq!(
            object_loop_doppler_rate_q16(0x10000, 0, 0x1000, 0, 0, 0),
            0x10000
        );
        assert_eq!(
            object_loop_doppler_rate_q16(0x10000, 0x4000_0000, 0x1000, 0, 0, 0),
            0x100bf
        );
        assert_eq!(
            object_loop_doppler_rate_q16(0x10000, 0x1234_5678, 123456, -654321, 22222, -33333),
            0xa122
        );
        assert_eq!(
            object_loop_doppler_rate_q16(
                0x20000,
                0xdead_beef,
                -2_000_000_000,
                1_500_000_000,
                -1_000_000_000,
                900_000_000
            ),
            0x3321e0f
        );
        assert_eq!(
            object_loop_doppler_rate_q16(0x10000, 0x8000_0000, 0, 100000, 0, 50000),
            0xf6d8
        );
        assert!(object_loop_doppler_rate_accepted(0x800));
        assert!(!object_loop_doppler_rate_accepted(0x7ff));
        assert!(
            !object_loop_doppler_rate_accepted(-1),
            "the oracle threshold is signed, not unsigned"
        );
    }

    #[test]
    fn ownship_cannon_report_uses_flat_full_scale_numbered_voice() {
        // Sound 12 maps to the Weapons category like the WING report, but
        // the ownship control word carries full volume and centered pan -
        // no distance fold, bearing pan, or Doppler applies.
        assert_eq!(
            SfxCategory::for_sound_number(OWNSHIP_CANNON_SOUND_NUMBER),
            SfxCategory::Weapons
        );
        assert_eq!(OWNSHIP_CANNON_CONTROL, 0xff00);
        assert_eq!(OWNSHIP_CANNON_RATE_Q16, 0x10000);
        // Accepted shots subtract exactly the two-round oracle decrement;
        // resupply and cheat writes only ever raise the lane.
        assert!(ownship_cannon_shot(5000, 4998));
        assert!(!ownship_cannon_shot(5000, 5000));
        assert!(!ownship_cannon_shot(4998, 5000));
        // The odd-count defect lane keeps decrementing below zero: still a shot.
        assert!(ownship_cannon_shot(1, -1));
    }

    #[test]
    fn ownship_cannon_channel_roundtrips_publish_then_observe() {
        // The level channel is a process-wide atomic: publish then observe
        // returns the latest lane, and the sentinel stays `None` only before
        // any interactive sample.
        publish_ownship_cannon_rounds(5000);
        assert_eq!(ownship_cannon_rounds(), Some(5000));
        publish_ownship_cannon_rounds(4998);
        assert_eq!(ownship_cannon_rounds(), Some(4998));
    }
}
