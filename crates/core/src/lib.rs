//! Serge Code core: the service that owns sessions, the tools the models use,
//! the model providers, and the client side of the local protocol.

pub mod agent;
pub mod catalog;
pub mod chain;
pub mod client;
pub mod config;
pub mod i18n;
pub mod journal;
pub mod prompt;
pub mod protocol;
pub mod provider;
pub mod remote;
pub mod service;
pub mod session;
pub mod skills;
pub mod tools;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
