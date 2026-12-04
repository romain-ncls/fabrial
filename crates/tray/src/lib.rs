//! fabrial's tray icon. The service shows it itself (see docs/roadmap.md):
//! no window, no GPU, only a picture it hands the panel.

pub mod icon;
pub mod service;

pub use service::{OnClick, Tray, spawn};
