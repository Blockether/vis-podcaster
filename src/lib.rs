//! Two-host podcasts with Vis speech engines: script checks, ASR-verified takes and quality gates.
//!
//! The worker in `main.rs` binds these modules to the host; the modules only need the speech
//! interface, the file system and FFmpeg.

pub mod audio;
pub mod music;
pub mod pipeline;
pub mod script;
pub mod series;
pub mod speech;
pub mod text;
