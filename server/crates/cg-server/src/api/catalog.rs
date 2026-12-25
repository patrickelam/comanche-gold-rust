//! Catalog and preview REST handlers: mission/unit/terrain listings,
//! rendered terrain map and 3DO unit preview PNGs, and the retail editor
//! map-icon files. Split from `api.rs`.

use super::{err, S};
use cg_asset::AssetSource;
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;

pub(super) async fn cat_missions(State(state): State<S>) -> Json<serde_json::Value> {
    Json(serde_json::json!({"missions": state.catalog().missions}))
}
pub(super) async fn cat_units(State(state): State<S>) -> Json<serde_json::Value> {
    Json(serde_json::json!({"units": state.catalog().units}))
}
pub(super) async fn cat_terrains(State(state): State<S>) -> Json<serde_json::Value> {
    Json(serde_json::json!({"terrains": state.catalog().terrains}))
}

#[derive(Deserialize)]
pub(super) struct TerrainMapQuery {
    /// `depth` renders the retail editor's F3 elevation grayscale.
    style: Option<String>,
}

pub(super) async fn terrain_map(
    State(state): State<S>,
    AxumPath(stem): AxumPath<String>,
    axum::extract::Query(q): axum::extract::Query<TerrainMapQuery>,
) -> Response {
    let catalog = state.catalog();
    let Some(terrain) = catalog.terrain(&stem) else {
        return err(StatusCode::NOT_FOUND, "terrain not found");
    };
    let color_name = terrain.color_map.clone();
    let elev_name = terrain.elevation_map.clone();
    let style = match q.style.as_deref() {
        Some("depth") => cg_mission_edit::MapStyle::Depth,
        _ => cg_mission_edit::MapStyle::Hillshade,
    };
    let png = state.with_vault(|vault| {
        let color = vault.extract(&color_name).ok().flatten();
        let elev = vault.extract(&elev_name).ok().flatten();
        match (color, elev) {
            (Some(color), Some(elev)) => cg_mission_edit::render_terrain_map_png(
                &color,
                &elev,
                &cg_mission_edit::MapOptions { style, ..Default::default() },
            )
            .ok(),
            _ => None,
        }
    });
    match png.flatten() {
        Some(bytes) => (
            [(header::CONTENT_TYPE, "image/png")],
            bytes,
        )
            .into_response(),
        None => err(StatusCode::UNPROCESSABLE_ENTITY, "terrain maps undecodable or assets missing"),
    }
}

#[derive(Deserialize)]
pub(super) struct UnitPreviewQuery {
    /// Terrain-set stem supplying the render palette (its `*_c.pcx`).
    #[serde(default)]
    terrain: Option<String>,
    /// Mission camo string selecting the .AI theater (green/desert/snow).
    #[serde(default)]
    camo: Option<String>,
    /// Camera attitude in degrees — drag-rotate previews send these.
    #[serde(default)]
    yaw: Option<f64>,
    #[serde(default)]
    pitch: Option<f64>,
    #[serde(default)]
    roll: Option<f64>,
    /// Optional render size override, clamped to 64..=1280 x 64..=1024.
    /// The default ships at 640x400 so browser-downscaled inspector
    /// thumbnails keep smooth rasterized edges.
    #[serde(default)]
    width: Option<usize>,
    #[serde(default)]
    height: Option<usize>,
}

/// Rendered 3DO preview of a catalog unit — the retail editor's
/// "which gas tank is it" thumbnail. `?terrain=` supplies the palette;
/// `?camo=` picks the theater part set; both fall back sensibly.
pub(super) async fn unit_preview(
    State(state): State<S>,
    AxumPath(stem): AxumPath<String>,
    axum::extract::Query(q): axum::extract::Query<UnitPreviewQuery>,
) -> Response {
    let catalog = state.catalog();
    // `ai_types` in .MIS files are lowercase stems; the catalog indexes the
    // uppercase filenames — match case-insensitively.
    let Some(unit) = catalog
        .units
        .iter()
        .find(|unit| unit.stem.eq_ignore_ascii_case(&stem))
    else {
        return err(StatusCode::NOT_FOUND, "unit not in catalog");
    };
    let ai_name = format!("{}.AI", unit.stem);
    // Palette: the requested terrain's color map, else any terrain's.
    let color_map = q
        .terrain
        .as_deref()
        .and_then(|stem| catalog.terrain(stem))
        .or_else(|| catalog.terrains.first())
        .map(|terrain| terrain.color_map.clone());
    let Some(color_map) = color_map else {
        return err(StatusCode::UNPROCESSABLE_ENTITY, "no terrain palette available");
    };
    let camo = q.camo.unwrap_or_else(|| "GREEN".into());
    let view = match (q.yaw, q.pitch, q.roll) {
        (None, None, None) => cg_mission_edit::preview::PreviewView::default(),
        (yaw, pitch, roll) => cg_mission_edit::preview::PreviewView::from_deg(
            yaw.unwrap_or(135.0),
            pitch.unwrap_or(-22.5),
            roll.unwrap_or(0.0),
        ),
    };
    let png = state.with_vault(|vault| {
        let mut source = vault.as_source();
        let pcx_raw = source.extract(&color_map).ok().flatten()?;
        let palette = cg_mission_edit::preview::palette_from_image(&pcx_raw)?;
        let ai_raw = source.extract(&ai_name).ok().flatten()?;
        let ai_text = cg_mission::decode_oracle_text_bytes(&ai_raw);
        let width = q.width.unwrap_or(cg_mission_edit::preview::WIDTH).clamp(64, 1280);
        let height = q.height.unwrap_or(cg_mission_edit::preview::HEIGHT).clamp(64, 1024);
        cg_mission_edit::preview::render_unit_preview_png_sized(
            &ai_text, &camo, &mut source, &palette, view, width, height,
        )
        .ok()
    });
    match png.flatten() {
        Some(bytes) => ([(header::CONTENT_TYPE, "image/png")], bytes).into_response(),
        None => err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "preview unavailable (missing AI/3DO parts or assets)",
        ),
    }
}

/// Retail moving-map object glyph — the `HUD*.FNT` font character the
/// oracle draws per object at `object_class + 1`, rendered
/// white-on-transparent so the client tints it per team pen. `{code}` is
/// the decimal glyph character; a `.png` suffix is stripped if sent.
pub(super) async fn map_glyph(State(state): State<S>, AxumPath(code): AxumPath<String>) -> Response {
    let digits: String = code
        .chars()
        .filter(|ch| ch.is_ascii_digit())
        .collect();
    let parsed: u32 = digits.parse().unwrap_or(0);
    if parsed == 0 || parsed > 32 {
        return err(StatusCode::NOT_FOUND, "glyph not found");
    }
    let png = state.with_vault(|vault| {
        for font_name in cg_mission_edit::map_glyph::GLYPH_FONT_CANDIDATES {
            let Some(font_bytes) = vault.extract(font_name).ok().flatten() else {
                continue;
            };
            if let Ok(png) = cg_mission_edit::map_glyph::render_map_glyph_png(&font_bytes, parsed as u8) {
                return Some(png);
            }
        }
        None
    });
    match png.flatten() {
        Some(bytes) => (
            [
                (header::CONTENT_TYPE, "image/png".to_string()),
                (header::CACHE_CONTROL, "max-age=3600".to_string()),
            ],
            bytes,
        )
            .into_response(),
        None => err(StatusCode::NOT_FOUND, "glyph not found"),
    }
}

/// Retail editor map icons — RGBA PNGs composed from the `Editor.exe`
/// bitmap/mask resources into `<data_dir>/editor-icons/*.png` by
/// `work/compose_editor_icons.py` (runtime assets, not committed). The
/// `{name}` segment must own the whole path segment, so callers request
/// `/api/icons/BLUE_COPTER1` — a `.png` suffix is stripped if sent.
pub(super) async fn editor_icon(State(state): State<S>, AxumPath(name): AxumPath<String>) -> Response {
    let mut safe: String = name
        .to_ascii_uppercase()
        .chars()
        .filter(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || *ch == '_')
        .collect();
    // A `.png` suffix survives the filter as a trailing "PNG" — strip it.
    if let Some(stripped) = safe.strip_suffix("PNG") {
        safe = stripped.to_string();
    }
    if safe.is_empty() || safe.len() > 32 {
        return err(StatusCode::NOT_FOUND, "icon not found");
    }
    let path = state
        .config
        .data_dir
        .join("editor-icons")
        .join(format!("{safe}.png"));
    match std::fs::read(&path) {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, "image/png".to_string()),
                (header::CACHE_CONTROL, "max-age=3600".to_string()),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => err(StatusCode::NOT_FOUND, "icon not found"),
    }
}
