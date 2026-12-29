//! Clipflow's engine. Knows nothing about windows or screens; the desktop shell and tests call `api::call`.
pub mod ai;
pub mod analytics;
pub mod api;
pub mod backup;
pub mod brands;
pub mod business;
pub mod captions;
pub mod db;
pub mod engine;
pub mod error;
pub mod jobs;
pub mod media;
pub mod meta;
pub mod oauth;
pub mod pipeline;
pub mod projects;
pub mod publish;
pub mod schedule;
pub mod secrets;
pub mod settings;
pub mod sources;
pub mod tools;
pub mod trends;
pub mod util;
pub mod youtube;

pub use engine::{Config, Endpoints, Engine};
pub use error::{Error, Kind, Result};
