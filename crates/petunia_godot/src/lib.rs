//! `petunia_godot`: Godot 4 GDExtension that plays Petunia runtime exports in 2D games.
//!
//! The engine-independent modules ([`atlas`], [`convert`], [`draw`], [`player`]) hold all the
//! logic and are unit-tested without a Godot binary; [`node`] is the thin `PetuniaSkeleton2D`
//! wrapper around them.

pub mod atlas;
pub mod convert;
pub mod draw;
mod node;
pub mod player;

pub use node::PetuniaSkeleton2D;

use godot::prelude::*;

struct PetuniaExtension;

#[gdextension]
unsafe impl ExtensionLibrary for PetuniaExtension {}
