pub mod audio;
#[cfg(target_os = "linux")]
mod ducking;
#[cfg(target_os = "macos")]
#[path = "ducking_macos.rs"]
mod ducking;
pub mod gguf_meta;
#[cfg(target_os = "linux")]
mod headphones;
pub mod history;
pub mod model;
pub mod model_capabilities;
pub mod transcription;
pub mod transcription_jobs;

#[cfg(all(test, target_os = "linux"))]
#[path = "ducking_macos.rs"]
mod ducking_macos_test;
