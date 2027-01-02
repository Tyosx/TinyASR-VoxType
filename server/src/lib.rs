//! tinyasr-server: a lightweight OpenAI-compatible HTTP server around the TinyASR runtime.
#![allow(clippy::all)]

pub mod audio;
pub mod config;
pub mod engine;
pub mod api;
pub mod http;
pub mod inflate;
pub mod log;
pub mod metrics;
pub mod multipart;
pub mod payload;
