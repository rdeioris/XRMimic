//! XRMimic's interface kit ("Vetro"): frosted-glass panels, gradients and
//! continuous corners in the Deep Space palette, shared by the headset window
//! and xrmimic-select.
//!
//! The interface is rebuilt every frame: code asks a [`Ui`] for panels and
//! controls, which answer whether they were clicked and leave behind a list
//! of [`Layer`]s to draw. Nothing here touches Windows but [`win`], which
//! draws the layers: shapes and glass in one shader (Direct3D 11), text and
//! icons with Direct2D and DirectWrite.

pub mod draw;
pub mod edit;
pub mod svg;
pub mod theme;
pub mod ui;
#[cfg(windows)]
pub mod win;

pub use draw::{Align, Color, Font, Icon, Ink, Layer, Rect, Shape};
pub use ui::{Id, Input, Key, Measure, Resp, State, Ui};
