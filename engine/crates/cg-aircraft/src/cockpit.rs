//! Procedural cockpit data types: the declarative vocabulary per-aircraft
//! content modules compose their panel artwork from.
//!
//! These types are pure data. The renderer that interprets them lives in the
//! client host (`comanche`), because rasterization needs the mission palette
//! and fonts at render time; nothing here produces output by itself.

/// Semantic paint slots available to cockpit vector plans. Keeping plans in
/// semantic colors lets each aircraft profile tune material and illumination
/// colors without duplicating geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    Black,
    PanelDark,
    Panel,
    PanelLight,
    Edge,
    Rubber,
    Green,
    GreenDim,
    Amber,
    Red,
    White,
}

/// RGB theme resolved into the mission palette. The values are presentation
/// colors only; palette matching remains resolution- and mission-dependent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CockpitTheme {
    pub black: [u8; 3],
    pub panel_dark: [u8; 3],
    pub panel: [u8; 3],
    pub panel_light: [u8; 3],
    pub edge: [u8; 3],
    pub rubber: [u8; 3],
    pub green: [u8; 3],
    pub green_dim: [u8; 3],
    pub amber: [u8; 3],
    pub red: [u8; 3],
    pub white: [u8; 3],
}

/// Rectangle in a cockpit profile's design coordinate space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesignRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl DesignRect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
}

/// How generated panel art fills the extra forward-panel rows used by the
/// oracle pitch-slide compositor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelExtension {
    /// Leave rows below the visible logical frame transparent/black.
    Transparent,
    /// Repeat the final visible row. This is useful while a profile's visible
    /// reference layout is authored only through the bottom screen edge.
    RepeatBottomRow,
}

/// Resolution-independent cockpit layout contract. Coordinates are design
/// units, not pixels. `left_display` and `right_display` are the single source
/// of truth for both transparent artwork holes and live MFD rendering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CockpitLayout {
    pub design_width: i32,
    pub design_height: i32,
    /// Bottom of the outside-world aperture in design units.
    pub world_bottom: i32,
    pub left_display: DesignRect,
    pub right_display: DesignRect,
    /// Rotor spin-up art normally uses the retail page's fixed internal
    /// viewport. Large square custom displays look better when that page is
    /// allowed to use the full supplied rectangle.
    pub rotor_instrument_fill_height: bool,
    /// The artwork carries transparent openings below `world_bottom` (chin
    /// or foot windows), so the world render aperture must extend to the
    /// frame bottom. The voxel fan is linear in scanline quantum and
    /// zero-anchored at the unextended aperture center, so the continuation
    /// rows are geometrically exact as long as the camera horizon stays
    /// anchored to the unextended center.
    pub extend_aperture_to_frame_bottom: bool,
    pub panel_extension: PanelExtension,
}

/// Procedural vector primitive. The variants are deliberately semantic and
/// reusable rather than aircraft-specific; aircraft modules assemble these
/// primitives into a cockpit composition.
#[derive(Clone, Debug)]
pub enum CockpitElement {
    FillPolygon {
        points: Vec<(i32, i32)>,
        paint: Paint,
    },
    Rect {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        paint: Paint,
    },
    RectOutline {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        paint: Paint,
    },
    Line {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        paint: Paint,
    },
    ThickLine {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        thickness: i32,
        paint: Paint,
    },
    Circle {
        cx: i32,
        cy: i32,
        radius: i32,
        paint: Paint,
    },
    Ring {
        cx: i32,
        cy: i32,
        radius: i32,
        paint: Paint,
    },
    RivetLine {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        count: i32,
        paint: Paint,
    },
    HazardStripes {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
    },
    SurfaceNoise {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        spacing: i32,
        seed: u32,
        dark: Paint,
        light: Paint,
    },
    SurfaceNoiseInPolygon {
        points: Vec<(i32, i32)>,
        spacing: i32,
        seed: u32,
        dark: Paint,
        light: Paint,
    },
    Gauge {
        cx: i32,
        cy: i32,
        radius: i32,
        needle_angle: f32,
    },
    AttitudeGauge {
        cx: i32,
        cy: i32,
    },
    /// Heavy multi-function-display surround. The rectangle is the live
    /// transparent display opening, not the outer bezel extent.
    DisplayBezel {
        display: DesignRect,
    },
    /// Punch a transparent opening through everything painted so far by
    /// filling the polygon with the transparent zero key. Ordering matters:
    /// later elements paint back over the opening, so window frames and
    /// bezels must follow the erase. Used for chin/foot windows that open
    /// the lower panel corners to the outside world.
    ErasePolygon {
        points: Vec<(i32, i32)>,
    },
    /// Static text baked into the panel skin. Dynamic cockpit data belongs in
    /// the runtime instrument/MFD passes, not in this generated artwork.
    StaticText {
        center_x: i32,
        y: i32,
        text: &'static str,
        paint: Paint,
    },
}

/// Decorative vector plan for one cockpit profile. Layout is intentionally
/// not stored here so artwork cannot accidentally define a second, divergent
/// set of display holes.
#[derive(Clone, Debug)]
pub struct CockpitPlan {
    pub theme: CockpitTheme,
    pub elements: Vec<CockpitElement>,
}

// ---- shared plan-assembly helpers ----
//
// Every aircraft cockpit composes from the same small primitive constructors;
// they used to be duplicated per cockpit module when the modules lived in
// separate flat files.

pub fn poly(points: &[(i32, i32)], paint: Paint) -> CockpitElement {
    CockpitElement::FillPolygon {
        points: points.to_vec(),
        paint,
    }
}

pub fn rect(x0: i32, y0: i32, x1: i32, y1: i32, paint: Paint) -> CockpitElement {
    CockpitElement::Rect { x0, y0, x1, y1, paint }
}

pub fn outline(x0: i32, y0: i32, x1: i32, y1: i32, paint: Paint) -> CockpitElement {
    CockpitElement::RectOutline { x0, y0, x1, y1, paint }
}

pub fn line(x0: i32, y0: i32, x1: i32, y1: i32, paint: Paint) -> CockpitElement {
    CockpitElement::Line { x0, y0, x1, y1, paint }
}

pub fn thick_line(
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    thickness: i32,
    paint: Paint,
) -> CockpitElement {
    CockpitElement::ThickLine {
        x0,
        y0,
        x1,
        y1,
        thickness,
        paint,
    }
}

pub fn circle(cx: i32, cy: i32, radius: i32, paint: Paint) -> CockpitElement {
    CockpitElement::Circle { cx, cy, radius, paint }
}

pub fn ring(cx: i32, cy: i32, radius: i32, paint: Paint) -> CockpitElement {
    CockpitElement::Ring { cx, cy, radius, paint }
}

pub fn gauge(cx: i32, cy: i32, radius: i32, needle_angle: f32) -> CockpitElement {
    CockpitElement::Gauge {
        cx,
        cy,
        radius,
        needle_angle,
    }
}
