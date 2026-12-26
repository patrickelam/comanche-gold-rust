//! Cockpit presentation: panel artwork composition, lighting, and the
//! vector-plan renderer.
//!
//! The per-aircraft cockpit content (layouts and decorative plans) lives in
//! the cg-aircraft crate as part of each airframe's module; this folder is
//! the host rendering pipeline that interprets it. The modules keep their
//! historical flat names at the crate root through the re-exports in
//! `main.rs` (`crate::cockpit_light` and friends) so the folder
//! organization does not churn every consumer path at once.

pub(crate) mod canvas;
pub(crate) mod custom;
pub(crate) mod generic;
pub(crate) mod light;
pub(crate) mod plan;
