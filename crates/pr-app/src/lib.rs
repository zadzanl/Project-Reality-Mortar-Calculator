//! Indirect-fire calculator UI for Project Reality: BF2.
//!
//! Everything that is not drawing lives in the public modules, so it can be
//! tested without a window.

pub mod app;
pub mod arsenal;
pub mod buildings;
pub mod canvas;
pub mod cli;
pub mod contours;
pub mod dial;
pub mod fire;
pub mod flow;
pub mod keypad;
pub mod library;
pub mod mission;
mod overlay;
mod panel;
mod profile;
pub mod prspy;
mod readout;
#[cfg(all(feature = "shots", not(target_arch = "wasm32")))]
mod screenshot;
pub mod settings;
mod theme;
pub mod view;
#[cfg(target_arch = "wasm32")]
pub mod web;
