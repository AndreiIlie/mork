//! The shell around `core`: it stores the changes, carries out the intents (jobs, actions)
//! and gives `core` what happened as events (1.12.1). One module per outside world (1.12.2).
#![forbid(unsafe_code)]

pub mod access;
pub mod agy_login;
pub mod attachments;
mod azure;
mod bitbucket;
pub mod board;
pub mod builds;
pub mod choice;
pub mod claude_accounts;
pub mod claude_login;
pub mod cli;
pub mod clipboard;
pub mod clock;
pub mod codex_login;
mod codex_resets;
pub mod config;
mod config_checks;
mod config_edit;
mod container_config;
pub mod container_login;
pub mod doctor;
pub mod door;
pub mod encoding;
pub mod files;
mod forge;
pub mod git;
mod github;
pub mod images;
pub mod init;
pub mod jobs;
mod lock;
pub mod login_files;
pub mod paths;
pub mod random;
pub mod relay;
pub mod resources;
pub mod runtime;
pub mod seat_homes;
pub mod secrets;
pub mod settings;
pub mod sockets;
pub mod store;
mod tickets;
pub mod tree;
mod update_check;
pub mod vibe_billing;
pub mod vibe_login;
pub mod web;

#[cfg(test)]
mod tests;
