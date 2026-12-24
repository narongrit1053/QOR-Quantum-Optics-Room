//! The LabSetup application logic library.
//!
//! Holds the pure, testable application layer: session management, edit pipeline
//! and UI view-models. Free of Slint runtime types, windowing and GPU dependencies.

pub mod agents;
pub mod aim;
pub mod beam_camera;
pub mod beam_paths;
pub mod block_move;
pub mod bundle;
pub mod bom_rows;
pub mod diff;
pub mod dxf;
pub mod edit;
pub mod live;
pub mod modes;
pub mod multi_select;
pub mod preflight;
pub mod profile;
pub mod session;
pub mod stock;
pub mod svg;
pub mod svg_beams;
pub mod svg_symbols;
pub mod views;

pub use edit::*;
pub use session::*;
pub use views::*;
