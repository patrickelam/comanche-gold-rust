use serde::{Deserialize, Serialize};

/// `.MIS` mission header — the 34 order-significant lines before the first
/// `<` delimiter. Raw byte lanes are kept where the oracle loader truncates
/// the script integer to a byte (`line_of_sight`, `copilot`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeaderDoc {
    /// Terrain camo selector (`green` | `desert` | `snow`); free-form string
    /// preserved for unknown values.
    pub terrain_camo: String,
    pub color_map: String,
    pub elevation_map: String,
    pub character_map: String,
    pub char_displacement: String,
    pub char_shader: String,
    pub char_color: String,
    pub cloud_layer: String,
    pub sky_gradient: String,
    pub sun_object: String,
    pub star_field: String,
    pub sun_slope: i32,
    pub lowest_elevation: i32,
    pub cloud_layer_feet: i32,
    /// Terrain scale bits: 19 | 20 | 21.
    pub terrain_scale_bits: i32,
    pub gamma: i32,
    pub saturation: i32,
    pub rgb: [i32; 3],
    pub cannon_rounds: i32,
    pub rockets: i32,
    pub stingers: i32,
    pub hellfire: i32,
    pub artillery: i32,
    pub wingmen: i32,
    pub sidewinders: i32,
    /// Oracle LOS byte (header line 25): nonzero enables terrain occlusion
    /// of radar and moving-map blips.
    pub line_of_sight: u8,
    /// Nonzero shows EFAMS instrumentation.
    pub show_efams: bool,
    /// Music playlist letter.
    pub music: String,
    /// 0 = co-op, 1 = melee.
    pub mission_type: i32,
    /// Oracle copilot-suppression byte (header line 29): zero = copilot
    /// voice reports enabled.
    pub copilot: u8,
    pub ideal_altitude: i32,
    pub magic_pal: i32,
    pub obj_weight: i32,
    /// Precipitation mode: 0 clear, 1 snow, 2 rain.
    pub snowfall: i32,
    /// Nonzero suppresses adjustable-loadout initialization (training gate).
    pub fixed_loadout_suppression: i32,
}

impl Default for HeaderDoc {
    fn default() -> Self {
        HeaderDoc {
            terrain_camo: "green".into(),
            color_map: String::new(),
            elevation_map: String::new(),
            character_map: String::new(),
            char_displacement: String::new(),
            char_shader: String::new(),
            char_color: String::new(),
            cloud_layer: String::new(),
            sky_gradient: String::new(),
            sun_object: String::new(),
            star_field: "-".into(),
            sun_slope: 25,
            lowest_elevation: 600,
            cloud_layer_feet: 1250,
            terrain_scale_bits: 20,
            gamma: 128,
            saturation: 128,
            rgb: [128, 128, 128],
            cannon_rounds: 500,
            rockets: 38,
            stingers: 0,
            hellfire: 0,
            artillery: 0,
            wingmen: 0,
            sidewinders: 0,
            line_of_sight: 1,
            show_efams: true,
            music: "A".into(),
            mission_type: 0,
            copilot: 0,
            ideal_altitude: 40,
            magic_pal: 0,
            obj_weight: 0,
            snowfall: 0,
            fixed_loadout_suppression: 1,
        }
    }
}

impl From<&cg_mission::MissionHeader> for HeaderDoc {
    fn from(header: &cg_mission::MissionHeader) -> Self {
        HeaderDoc {
            terrain_camo: header.terrain_camo.clone(),
            color_map: header.color_map.clone(),
            elevation_map: header.elevation_map.clone(),
            character_map: header.character_map.clone(),
            char_displacement: header.char_displacement.clone(),
            char_shader: header.char_shader.clone(),
            char_color: header.char_color.clone(),
            cloud_layer: header.cloud_layer.clone(),
            sky_gradient: header.sky_gradient.clone(),
            sun_object: header.sun_object.clone(),
            star_field: header.star_field.clone(),
            sun_slope: header.sun_slope,
            lowest_elevation: header.lowest_elevation,
            cloud_layer_feet: header.cloud_layer_feet,
            terrain_scale_bits: header.terrain_scale_bits,
            gamma: header.gamma,
            saturation: header.saturation,
            rgb: header.rgb,
            cannon_rounds: header.cannon_rounds,
            rockets: header.rockets,
            stingers: header.stingers,
            hellfire: header.hellfire,
            artillery: header.artillery,
            wingmen: header.wingmen,
            sidewinders: header.sidewinders,
            line_of_sight: header.line_of_sight_byte,
            show_efams: header.show_efams,
            music: header.music.clone(),
            mission_type: header.mission_type,
            copilot: header.copilot_byte,
            ideal_altitude: header.ideal_altitude,
            magic_pal: header.magic_pal,
            obj_weight: header.obj_weight,
            snowfall: header.snowfall,
            fixed_loadout_suppression: header.fixed_loadout_suppression,
        }
    }
}

impl HeaderDoc {
    pub fn to_header(&self) -> cg_mission::MissionHeader {
        cg_mission::MissionHeader {
            terrain_camo: self.terrain_camo.clone(),
            color_map: self.color_map.clone(),
            elevation_map: self.elevation_map.clone(),
            character_map: self.character_map.clone(),
            char_displacement: self.char_displacement.clone(),
            char_shader: self.char_shader.clone(),
            char_color: self.char_color.clone(),
            cloud_layer: self.cloud_layer.clone(),
            sky_gradient: self.sky_gradient.clone(),
            sun_object: self.sun_object.clone(),
            star_field: self.star_field.clone(),
            sun_slope: self.sun_slope,
            lowest_elevation: self.lowest_elevation,
            cloud_layer_feet: self.cloud_layer_feet,
            terrain_scale_bits: self.terrain_scale_bits,
            gamma: self.gamma,
            saturation: self.saturation,
            rgb: self.rgb,
            cannon_rounds: self.cannon_rounds,
            rockets: self.rockets,
            stingers: self.stingers,
            hellfire: self.hellfire,
            artillery: self.artillery,
            wingmen: self.wingmen,
            sidewinders: self.sidewinders,
            line_of_sight: self.line_of_sight != 0,
            line_of_sight_byte: self.line_of_sight,
            show_efams: self.show_efams,
            music: self.music.clone(),
            mission_type: self.mission_type,
            copilot: self.copilot == 0,
            copilot_byte: self.copilot,
            ideal_altitude: self.ideal_altitude,
            magic_pal: self.magic_pal,
            obj_weight: self.obj_weight,
            snowfall: self.snowfall,
            fixed_loadout_suppression: self.fixed_loadout_suppression,
        }
    }
}
