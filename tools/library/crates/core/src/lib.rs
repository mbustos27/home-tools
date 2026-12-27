//! Pure rules for the library suite. Nothing here reads a file, asks the clock or touches Windows: `library_sys` does that and hands the results in.
pub mod basis;
pub mod browse;
pub mod date;
pub mod fetch;
pub mod flags;
pub mod manifest;
pub mod plan;
pub mod rel;
pub mod serve;
pub mod settle;
pub mod shelf;
pub mod summary;
pub mod titles;
pub mod verify;
pub mod view;
