pub mod audio;
#[cfg(target_os = "linux")]
mod headphones;
pub mod gguf_meta;
pub mod history;
pub mod model;
pub mod model_capabilities;
pub mod transcription;
pub mod transcription_jobs;
