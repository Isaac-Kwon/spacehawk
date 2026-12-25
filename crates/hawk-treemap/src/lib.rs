#![forbid(unsafe_code)]
//! Treemap layout and rasterisation, independent of any GUI and of the file tree model.
//!
//! The caller describes its tree through [`TreeSource`], gets a flat list of [`Item`]s from
//! [`layout()`], looks up cells with [`hit_test`] and paints them with [`render_bgra`].
//!
//! The layout is the squarified treemap of Bruls, Huizing and van Wijk, "Squarified
//! Treemaps" (2000). Nothing here uses recursion, so arbitrarily deep trees are safe.

mod color;
mod layout;
mod render;

pub use color::extension_color;
pub use layout::{Item, LayoutOptions, Rect, TreeSource, hit_test, layout};
pub use render::{MAX_BITMAP_BYTES, render_bgra};
