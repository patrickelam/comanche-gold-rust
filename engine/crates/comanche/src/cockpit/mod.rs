//! Cockpit presentation: panel artwork composition, lighting, custom canvas
//! layout plans, and per-aircraft panel designs.
//!
//! The modules keep their historical flat names at the crate root through
//! the re-exports in `main.rs` (`crate::cockpit_light` and friends) so the
//! folder organization does not churn every consumer path at once.

pub(crate) mod apache;
pub(crate) mod blackhawk;
pub(crate) mod canvas;
pub(crate) mod custom;
pub(crate) mod gazelle;
pub(crate) mod generic;
pub(crate) mod havoc;
pub(crate) mod hind;
pub(crate) mod light;
pub(crate) mod mi8;
pub(crate) mod plan;
pub(crate) mod rooivalk;
pub(crate) mod scobra;
pub(crate) mod tiger;
pub(crate) mod werewolf;
