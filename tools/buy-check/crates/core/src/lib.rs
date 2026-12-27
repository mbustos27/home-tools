//! buy-check: works out what a purchase needs to actually be usable with the gear you
//! already own, before you buy it.
//!
//! The crate never talks to a store. Product facts come in as data (an item file written
//! by hand or by a research agent that read the public listing), get checked against
//! your setup and your purchase ledger, and come out as a short list of what to buy,
//! with cleaned links. You do the buying, signed in on your own.

pub mod boards;
pub mod cli;
pub mod date;
pub mod edition;
pub mod extract;
pub mod ledger;
pub mod links;
pub mod model;
mod parts;
pub mod paste;
pub mod report;
pub mod rules;
pub mod source;

pub use edition::Edition;
