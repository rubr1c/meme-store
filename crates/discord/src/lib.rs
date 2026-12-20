//! Discord integration: a small REST client plus the sync logic that imports history,
//! downloads attachments with retries, uploads to a vault channel and refreshes expiring links.

pub mod backup;
pub mod bot;
pub mod client;
pub mod gateway;
pub mod sync;

pub use client::{ApiError, Client};
