//! Mission editing library: lossless mission document model, canonical
//! serializers for the proprietary mission files, an asset catalog, a 2D
//! hillshaded terrain map renderer, and a static + headless-sim validator.
//!
//! This crate is shared by the dedicated server (`cg-server`), the Web
//! Mission Editor backend, and the MCP tool surface. It has no web, network,
//! or UI dependencies; all proprietary byte formats are decoded/encoded
//! through the canonical engine crates (`cg-asset`, `cg-mission`) except the
//! lossless *writers* owned here (`cg-mission` only carries parsers plus the
//! canonical `.POS` serializer).

pub mod catalog;
pub mod document;
pub mod map_glyph;
pub mod ops;
pub mod pff_write;
pub mod preview;
pub mod serialize;
pub mod terrain_map;
pub mod validate;
pub mod zip;

pub use catalog::{
    terrain_stem, AssetCatalog, CatalogMission, CatalogTerrain, CatalogUnit, NamedAssets,
};
pub use document::{
    BriefingDoc, HeaderDoc, JimRecordDoc, MissionDocument, NpcRouteDoc, OverviewDoc, Placement,
    WaypointDoc, WindDoc,
};
pub use ops::{apply_op, apply_op_with_team, EditDiff, EditOp, OpError};
pub use serialize::{
    export_dir, export_pff, export_zip, export_zip_with_extra, validate_document_bounds,
    MissionBundle, SerializeError,
};
pub use terrain_map::{
    render_terrain_map_png, MapMarker, MapOptions, MapOverlay, MapPolyline, MapStyle, MapUnit,
    TerrainMapError,
};
pub use validate::{elevation_probe, validate_mission, SimSmokeResult, ValidationIssue, ValidationReport};
