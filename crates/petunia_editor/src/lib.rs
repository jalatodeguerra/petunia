//! Petunia editor: Bevy + egui desktop shell around `petunia_core`.
//!
//! Everything that does not need a window lives in plain modules with unit
//! tests (`pose`, `camera`, `picking`, `selection`, `modal`, `input`,
//! `editor`, `demo`). The Bevy/egui glue (`ui`, `app`) is thin.
//!
//! Rule: the [`petunia_core::Document`] is the source of truth. Nothing here
//! mutates it except through `CommandHistory` (see [`editor::Editor`]).

pub mod app;
pub mod camera;
pub mod demo;
pub mod editor;
pub mod gesture;
pub mod input;
pub mod modal;
pub mod picking;
pub mod pose;
pub mod selection;
pub mod ui;
