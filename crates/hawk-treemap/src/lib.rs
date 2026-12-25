#![forbid(unsafe_code)]
//! Treemap layout and rasterisation, independent of any GUI.
//!
//! [`Treemap`] is the treemap of a [`hawk_model::Tree`] with everything a view needs:
//! picture, highlight overlay, hit tests and the place of a node.
//!
//! Below it are general parts. The caller describes its tree through [`TreeSource`], gets a
//! flat list of [`Item`]s from [`layout()`], looks up cells with [`hit_test`] or a
//! [`HitIndex`] and paints them with [`render_shaded`] or [`render_bgra`].
//!
//! The layout is the squarified treemap of Bruls, Huizing and van Wijk, "Squarified
//! Treemaps" (2000). Nothing here uses recursion, so arbitrarily deep trees are safe.

mod age;
mod blocks;
mod color;
mod index;
mod layout;
mod map;
mod render;
#[cfg(test)]
mod vision;

pub use age::AgeBand;
pub use blocks::{BlockClick, Blocks};
pub use color::{extension_color, extension_of};
pub use index::HitIndex;
pub use layout::{Item, LayoutOptions, Rect, TreeSource, hit_test, layout, layout_until};
pub use map::{ColorBy, MapOptions, ModelSource, Tile, Treemap, zoom_step};
pub use render::{Fill, MAX_BITMAP_BYTES, render_bgra, render_shaded, render_veil};
