//! Grid-based PFD / P&ID generator: auto layout and fewest-bend orthogonal
//! pipe routing.

#![allow(
    clippy::collapsible_if,
    clippy::type_complexity,
    clippy::needless_range_loop,
    clippy::manual_range_contains,
    clippy::too_many_arguments
)]

pub mod colors;
pub mod elements;
pub mod error;
pub mod expand;
pub mod flow;
pub mod freeze;
pub mod geometry;
pub mod layout;
pub mod levels;
pub mod model;
pub mod netlist;
pub mod pool;
pub mod pyjson;
pub mod pyval;
pub mod raster;
pub mod render;
pub mod revise;
pub mod router;
pub mod slide;
pub mod style;
pub mod svg;
pub mod symmetry;
pub mod xlsx;

pub use error::{Error, Result};
pub use model::{Diagram, Flowsheet};
