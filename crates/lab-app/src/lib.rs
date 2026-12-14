//! The LabSetup application logic library.
//!
//! Holds the pure, testable application layer: session management, edit pipeline
//! and UI view-models. Free of Slint runtime types, windowing and GPU dependencies.

pub mod agents;
pub mod block_move;
pub mod bundle;
pub mod bom_rows;
pub mod edit;
pub mod live;
pub mod multi_select;
pub mod preflight;
pub mod session;
pub mod views;

pub use edit::*;
pub use session::*;
pub use views::*;
