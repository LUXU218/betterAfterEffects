//! Standalone bidirectional converter between BAE projects (`.bae`, `.baez`)
//! and After Effects projects (`.aep`, `.jsx`, `.mogrt`, `.bae-interchange.json`).

pub mod cli;
pub mod engine;
pub mod gui;
pub mod legacy_aep;
