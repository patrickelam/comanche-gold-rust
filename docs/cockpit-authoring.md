# Procedural cockpit authoring

How the non-Comanche cockpit artwork is built, how it flows through the
render pipeline, and how the oracle dynamic-lighting system acts on it.
Read this before creating a new cockpit or reworking an existing one.

## 1. Architecture overview

A procedural cockpit has two halves, deliberately separated:

- **The layout contract** (`CockpitLayout`) is consumed by mission
  rendering: it fixes the world aperture bottom and the two live MFD
  display rectangles. It is small, static, and resolution-independent.
- **The plan** (`CockpitPlan`) is pure decoration: a vector-art list of
  elements drawn into the same indexed-color channels the oracle cockpit
  compositor consumes. It has no effect on simulation or display logic.

This separation exists so that live-display placement can never drift
from the artwork around it: the display holes erased in the art and the
rectangles the MFD pages render into are scaled from the same layout
rectangles by the same function.

Everything content-side lives in the `cg-aircraft` crate, one module per
airframe (`engine/crates/cg-aircraft/src/hind.rs`, `mi8.rs`, ...). Each
module exports:

- `COCKPIT_LAYOUT` — the static layout contract;
- `cockpit_plan()` — the builder producing the vector plan;
- a shared `CockpitSpec { layout, build_plan }` inside the aircraft's
  `SPEC`.

The rendering machinery lives in the `comanche` crate:

- `cockpit/plan.rs` — the plan renderer (`render_plan` /
  `render_plan_margined`), design-coordinate scaling, the seat-shift
  helpers;
- `cockpit/canvas.rs` — the indexed-color drawing canvas and theme-to-
  palette pen resolution;
- `cockpit/custom.rs` — the registry seam: `build_panel_for_style` ties
  a cockpit style to its profile, applies the seat shift, and packs the
  token representation;
- `cockpit/light.rs` — the oracle cockpit compositor and the dynamic
  lighting evaluation. This is shared byte-exact oracle machinery; the
  procedural panels are deliberately built into its input format rather
  than composited by any custom path.

## 2. The layout contract

```rust
pub const COCKPIT_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 330,
    left_display: DesignRect::new(92, 306, 116, 92),
    right_display: DesignRect::new(432, 306, 116, 92),
    rotor_instrument_fill_height: true,
    extend_aperture_to_frame_bottom: true,
    panel_extension: PanelExtension::RepeatBottomRow,
};
```

Every coordinate in both halves is in **design space**, conventionally
640×480. All scaling to the live framebuffer happens in the renderer;
author everything at design resolution.

- `world_bottom` — the bottom edge of the world viewport aperture in
  design rows. The world render covers the frame above this line; panel
  art normally occludes everything below it.
- `left_display` / `right_display` — the two live MFD slots. The
  compositor erases these rectangles to transparent in the artwork
  (regardless of what the plan draws there) and the MFD pages render
  into exactly the same scaled rectangles, so bezel art can hug the
  holes precisely. Place them first, compose the panel around them.
- `rotor_instrument_fill_height` — whether the rotor-instrument page
  fills its display rectangle instead of preserving the retail page's
  internal aspect ratio.
- `extend_aperture_to_frame_bottom` — declare this when the artwork has
  transparent openings below `world_bottom` (chin windows, footwell
  glass, an open center column). See §8.
- `panel_extension` — how the bottom rows of the panel channels fill the
  small forward extra row band the compositor expects.
  `RepeatBottomRow` is the standard choice.

## 3. The plan and its elements

`cockpit_plan()` returns a `CockpitPlan { theme, elements }`. Elements
are painter's-ordered: later elements paint over earlier ones. The
composition is conventionally split into helper functions
(`push_canopy`, `push_panel_shell`, ...) called in order — canopy frame
members first, then the panel shell, then any erase openings, then the
detail layers that must survive them.

Element variants (see `cg-aircraft/src/cockpit.rs`):

- `FillPolygon` / `Rect` / `RectOutline` / `Line` / `ThickLine` /
  `Circle` / `Ring` — the basic primitives. `ThickLine` is the frame
  member workhorse; its width is in design pixels.
- `Gauge` — an analog round gauge with needle at a fixed angle;
  `AttitudeGauge` — the attitude ball.
- `DisplayBezel { display }` — draws the bezel frame around one of the
  layout's display rectangles. Always reference the layout rectangle
  rather than copying coordinates, so the frame can never drift from the
  hole it surrounds.
- `ErasePolygon` — punches transparent holes through everything drawn so
  far. Used for chin windows, footwell glass, open center glass. Must be
  ordered after the fills it cuts and before the structural members that
  redraw the opening's edges.
- `SurfaceNoise` / `SurfaceNoiseInPolygon` — deterministic speckle
  texture. See the flicker guidance in §7.3 before using it.
- `HazardStripes`, `RivetLine`, `StaticText` — decorations. `RivetLine`
  distributes fasteners *along a line segment* mathematically; use it
  rather than hand-placed circles (see §10).

### Paint slots and theme

Art is authored against eleven semantic paint slots (`Paint::Panel`,
`Paint::Rubber`, ...), not raw colors. The theme maps each slot to an
RGB triple. At panel build time every theme color is:

1. passed through the **mission palette-adaptation filter** — the same
   brightness/saturation/color-cast transform the oracle applies to the
   retail cockpit artwork — so the panel picks up the night green cast
   or the desert warm cast exactly like the byte-decoded PCX art does;
2. then nearest-matched into the 256-entry mission master palette.

Consequences:

- Saturated colors may collapse to distant palette entries or shift
  hue depending on the mission. The palette simply cannot hold some
  colors; probe before committing to a look (§9).
- Near-boundary colors are temporally unstable: a ±1 lighting step can
  flip a pixel between two visually distinct palette entries. Prefer
  theme colors that sit comfortably inside a palette cell.

## 4. Coordinate scaling and the margin canvas

At panel build time the canvas maps design coordinates into device
pixels independently on both axes. With one exception — the seat-shift
margin — design x=0..640 maps onto output columns 0..width.

The margined renderer (`render_plan_margined`) widens each row by
`2 × margin` columns and anchors design x=0 one margin width inside the
wider row. Elements drawn at negative x or beyond the design width
therefore rasterize into the margins instead of clipping away. This
exists for exactly one purpose: the lateral seat shift (§5). Scaling is
unchanged — design coordinates still map against the unmargined width.

## 5. The lateral seat offset and wrap art

Side-by-side airframes (Blackhawk, Mi-8, Gazelle) carry
`seat_lateral_offset` in their `VehicleProfile` — model units, positive
for the right seat, negative for the left. It has two effects:

1. the camera eye displaces laterally in the pilot-attitude frame;
2. the cockpit artwork and both live display rectangles shift
   horizontally *opposite* the seat (`seat_art_shift_px`: the right seat
   pushes the panel left). The panel is physically fixed to the airframe
   while the eye moves, so the panel appears displaced opposite the
   pilot.

The shift vacates a strip at one screen edge — for a right-seat pilot,
the right edge. Without artwork there the glareshield end and canopy
bars hang in midair. That strip can only be filled by content that
originated **beyond the design edge**, because the strip width in design
units equals the shift magnitude (`lateral / 2500` at 640 wide). Rules
for authoring wrap art:

- Draw the side cockpit structure (door frame posts, overhead rail,
  side consoles) past the design edge on the pilot's side: beyond x=640
  for right-seat aircraft, at negative x for left-seat aircraft.
- Extend content at least as far as the strip is wide. Compute the strip
  width from the lateral offset: 2500 units per design pixel.
- **Members must exit the strip, never terminate inside it.** Anything
  ending midair inside the strip reads as a trailing broken strut. Frame
  members should run off the strip's far edge or connect into other
  members.
- The wrap art is clipped away entirely in centered presentation
  (tandem aircraft and the Comanche), so it costs nothing when unused.

The pipeline: the canvas renders one shift-width margin on each side,
the rows shift at the wider stride, and the center is cropped back to
the output width — margin content pulled into the strip survives,
vacated-edge margin content is cropped away.

Note on iteration renders: `--cockpit <id>` overrides the cockpit style,
and an explicit override also carries that airframe's seat lateral —
otherwise previews over a Comanche-recorded replay would never show the
shift.

## 6. Frame members and connectivity

The single most visible quality cue: **every frame member must
terminate on another member or exit the frame.** The canopy reads as one
welded lattice or it reads as scattered sticks. Specifics learned from
iteration:

- Vertical windshield posts should run down through the lower glass to
  the panel top edge, not end midair at the aperture line.
- Horizontal/brow members must connect into the side posts; if a pane
  shape wants a shorter member, tie the ends with diagonal braces.
- Where a member passes behind an erase opening, redraw the segment you
  want to survive after the erase (the erase cuts pixels of everything
  drawn before it).
- Avoid members crossing each other without a joint; real frames join at
  intersections.
- Hand-placed rivet circles at fixed coordinates do not survive geometry
  edits — they end up floating in the glass and read exactly like radar
  contacts. Use `RivetLine` along a member, or nothing.

## 7. Dynamic lighting

This is the part most likely to surprise an author. The cockpit is not
composited with fixed colors: the oracle re-shades it every frame.

### 7.1 Zones and surface vectors

Every opaque panel pixel carries a **zone** in the token's high byte.
Zones 1–9 select fixed view-space surface directions (`SURFACE_VECTORS`
in `cockpit/light.rs`). The retail forward panel loads its authored
mask from `CC_Z.PCX`: broad faces share a zone, while the ridges and
recesses follow the geometry of the artwork. Procedural panels likewise
use zone 1 for the main faces and mark the four recessed MFD bezel
faces separately (`bezel_light_zones` in `plan.rs`). The mask scales and
shifts with the art; the aperture, seat position, and screen thirds
do not create shading boundaries.

### 7.2 Per-frame evaluation

Immediately before compositing, `refresh_cockpit_lighting` runs:

1. The sun direction is rotated into the camera view frame (camera roll,
   yaw, pitch). As the aircraft maneuvers, the sun moves across the
   cockpit surfaces.
2. `evaluate_light_row` dots each zone surface vector with the view-space
   sun, scales by the diffuse coefficient, adds the ambient base, and
   quantizes the result to a shade row 0–63 per zone.
3. The diffuse scale and ambient base themselves come from
   `terrain_shadow_coefficients`, which reads the terrain occlusion grid
   under the aircraft: flying inside a terrain shadow darkens the whole
   cockpit.
4. Procedural forward panels compress the lit zones' shade-row
   deviations toward row 24 to one third of the retail range. This
   keeps directional and terrain-shadow shading without abrupt shifts
   across flat fills. Zone 0 and retail panels keep their original rows.
5. The compositor writes each panel pixel as
   `shade_table[(row << 8) | color]` — the token color re-mapped through
   that zone's current lighting row.

This is byte-exact oracle behavior; the retail Comanche panel reshades
identically every frame. Do not try to defeat it — author *for* it.

### 7.3 Flicker: what amplifies it and what to do

Adjacent frames can differ even on the retail panel: the lighting row
can change, the panel can slide a pixel, or a live display can redraw.
Compare the same painted region, excluding world and MFD pixels, to
assess visible shading changes. Whether they read as flicker depends
on the artwork:

- **Noise contrast is the dominant amplifier.** `SurfaceNoiseInPolygon`
  with pens at opposite ends of the theme (e.g. `PanelDark` vs
  `PanelLight`) turns every lighting step into thousands of
  high-contrast specks flipping together. Use narrow-contrast noise
  pens — e.g. dark-only speckle against the base panel color — or skip
  noise on large surfaces.
- **Boundary colors shimmer.** A theme color near the edge of a palette
  cell flips between visibly different entries as lighting steps ±1 row.
  Probe the mission palette (§9) and prefer colors with margin.
- **The panel slide crawls.** The pitch-smoothed panel slide moves the
  artwork by whole pixel rows; dense per-pixel detail crawls at edges.
  Flat-shaded large surfaces are immune — another reason the retail art
  reads as stable.

## 8. Transparency and the world aperture

Normally the world render covers only the aperture above `world_bottom`.
A cockpit with transparent openings below that line (chin windows,
footwell glass) declares `extend_aperture_to_frame_bottom`, which:

1. extends the clipped world viewport to the frame bottom while keeping
   the voxel fan's ray seeds anchored to the *unextended* aperture
   geometry — the extension rows are the natural continuation of the
   fan, exact at zero roll because the fan is linear in scanline
   quantum;
2. keeps the camera horizon and the object/celestial projection centers
   anchored to the unextended aperture center;
3. fills never-written extension rows per column from the nearest
   written pixel above (`fill_uncovered_extension_columns`), because at
   steep downward angles the fan terminates before covering the frame
   corners. The fill is confined to the extension rows; oracle-aperture
   rows are untouched and byte-exact behavior is preserved for layouts
   that do not declare the extension.

The transparency itself is authored with `ErasePolygon` — the erase cuts
through the panel fills and exposes the world render behind. Draw the
opening's structural sill/frame members *after* the erase so they read
as the window boundary.

Performance note: the extension renders more of the world per frame,
including rows later hidden behind opaque panel. No culling currently —
measure before optimizing.

## 9. Iteration workflow

The render-iteration loop uses the deterministic replay:

```
build/target/release/comanche replay game/install/C1M1.REC \
    --pff game/install/Cgold.pff \
    --frame-dump work/fdump --frame-dump-frames 700 \
    --cockpit hind
build/target/release/cg-tools fb capture-to-png \
    work/fdump/c1m1_frame_000700.json out.png
```

- `--pff` falls back to the configured asset directory or a working-copy
  `Cgold.pff`; pass it explicitly when neither resolves. `--frame-dump`
  takes an output directory.
- `--cockpit <id>` selects any roster cockpit and carries that
  airframe's seat lateral for the preview.
- `cg-tools fb palette-histogram <capture.json> --region x0,x1,y0,y1`
  shows which palette indices dominate a region — use it to learn what
  the palette actually did with a theme color instead of guessing.
- `cg-tools fb palette-probe` reports nearest-match indices for RGB
  triples.
- Parked-on-ground frames show dark dirt in the transparent regions;
  pick an airborne frame to judge openings properly.

Validation after touching the pipeline: `cargo test -p comanche
--release cockpit` covers shift alignment, display-hole registration,
and night adaptation; the cg-render byte-exact suite must stay green
because the session render path feeds the same compositor.

## 10. Authoring checklist

Hard-won rules, in rough priority order:

1. Place the display rectangles first; compose the panel around them.
2. Every frame member connects to another member or exits the frame.
3. No floating rivet dots — `RivetLine` or nothing.
4. Narrow-contrast noise, or none.
5. Wrap art for offset-seat aircraft extends past the strip width, and
   its members exit the strip rather than ending inside it.
6. Erase openings first, then redraw the structural edges you want to
   survive.
7. Probe the mission palette before committing to saturated theme
   colors.
8. Judge transparency on an airborne frame, not the parked one.
9. When moving a panel assembly vertically, move the display rectangles
   in the layout *and* the artwork together — or use a drop transform
   over the panel elements, excluding the bezels whose rectangles
   already carry the offset.
