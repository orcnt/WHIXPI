//! Voice Activity Detection (Energy & Silero ONNX) and 4-layer HallucinationShield.
//!
//! Public entry points follow `docs/CRATE_API_CONTRACT.md` §6:
//! - [`EnergyVad`]
//! - [`SileroVad`]
//! - [`HallucinationShield`]

pub mod energy;
pub mod segments;
pub mod shield;
pub mod silero;

pub use energy::EnergyVad;
pub use shield::HallucinationShield;
pub use silero::SileroVad;
