//! The pictures of assets, for the Assets grid, the Inspector and the pickers:
//! made for what a frame shows, a few per frame, and kept (ADR 0111). A
//! project of thousands of models opens without drawing one, and a card
//! scrolled to has its picture a few frames later.
//!
//! A model's and a sprite's picture is on the asset, so a bake that brings the
//! asset again drops it; a material's and a prefab's are kept with what they
//! were made from. Either way it is made again when it is next shown.

use std::cell::RefCell;

/// An asset something shows with a picture, by its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picture {
    Model(String),
    Sprite(String),
    Material(String),
    Prefab(String),
}

/// The pictures this frame showed, in the order it drew them.
#[derive(Default)]
pub struct Wanted(RefCell<Vec<Picture>>);

impl Wanted {
    pub fn want(&self, picture: Picture) {
        self.0.borrow_mut().push(picture);
    }

    pub fn take(&mut self) -> Vec<Picture> {
        std::mem::take(self.0.get_mut())
    }
}

/// How many pictures of each kind a frame makes at most.
#[derive(Clone, Copy)]
pub struct PerFrame {
    pub models: usize,
    pub sprites: usize,
    pub materials: usize,
    pub prefabs: usize,
}

/// A model, a material or a prefab is drawn and read back from the graphics
/// card; a sprite is scaled down.
pub const PER_FRAME: PerFrame = PerFrame {
    models: 3,
    sprites: 4,
    materials: 3,
    prefabs: 2,
};
