//! Petunia editor logic: the headless core of the Tauri + three.js shell.
//!
//! Everything that does not need a window lives in plain modules with unit
//! tests (`pose`, `camera`, `picking`, `selection`, `modal`, `input`,
//! `editor`, `demo`). [`session::EditorSession`] is what the shell drives and
//! [`view::ViewModel`] is what it renders.
//!
//! Rule: the [`petunia_core::Document`] is the source of truth. Nothing here
//! mutates it except through `CommandHistory` (see [`editor::Editor`]).

pub mod anim;
pub mod animate;
pub mod camera;
pub mod demo;
pub mod dope_view;
pub mod dopesheet;
pub mod editor;
pub mod export;
pub mod gesture;
pub mod images;
pub mod input;
pub mod io;
pub mod layers;
pub mod modal;
pub mod onion;
pub mod picking;
pub mod pose;
pub mod selection;
pub mod session;
pub mod session_dope;
pub mod sprites;
pub mod view;
pub mod watch;
