//! XRMimic's interface kit ("Vetro"): frosted-glass panels, gradients and
//! continuous corners in the Deep Space palette, shared by the headset window
//! and xrmimic-select.
//!
//! The interface is rebuilt every frame: code asks a [`Ui`] for panels and
//! controls, which answer whether they were clicked and leave behind a list
//! of [`Layer`]s to draw. [`gpu`] draws the layers with compushady (D3D12 on
//! Windows, Vulkan on Linux): shapes and glass in one shader, text and icons
//! from an atlas that [`text`] fills. [`app`] reads a compushady window's
//! input for it; [`sys`] has the Windows settings it follows.

#[cfg(feature = "app")]
pub mod app;
pub mod draw;
pub mod edit;
#[cfg(any(windows, target_os = "linux"))]
pub mod gpu;
pub mod svg;
pub mod text;
pub mod theme;
pub mod ui;
#[cfg(windows)]
pub mod sys;

pub use draw::{Align, Color, Font, Icon, Ink, Layer, Rect, Shape};
pub use ui::{Id, Input, Key, Measure, Resp, State, Ui};
