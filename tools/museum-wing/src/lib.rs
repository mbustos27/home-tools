//! The Museum Wing: a pixel-art museum of your games, books and PC. Games from both ES-DE libraries,
//! the offline library (readable in the museum), the machines and drives, and the
//! nights you played.

// The window's own files name the crate as another program would.
extern crate self as museum_wing;

mod app;
pub mod art;
pub mod catalog;
pub mod catrin;
pub mod consoles;
pub mod covers;
pub mod exhibits;
pub mod font;
pub mod launch;
pub mod layout;
pub mod library;
pub mod machines;
pub mod nav;
pub mod nights;
pub mod pixel;
pub mod plaques;
pub mod reader;
pub mod run;
pub mod tonight;

/// The library suite's article renderer (library-rs `crates/app/src/html.rs`), shared
/// as source so both readers show pages the same way.
#[path = "../../library/crates/app/src/html.rs"]
pub mod html;
