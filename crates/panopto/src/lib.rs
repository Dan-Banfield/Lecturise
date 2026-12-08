//! Panopto/Recap access: lecture URLs, session cookies, delivery info.

mod audio;
mod client;
mod delivery;
mod session;
mod url;

pub use audio::{download_audio, ffmpeg_args, parse_progress_line};
pub use client::Client;
pub use delivery::{DeliveryInfo, parse_delivery_info};
pub use session::{AUTH_COOKIE, Session, StoredCookie};
pub use url::{LectureRef, parse_lecture_url};

use std::io;

#[derive(Debug, thiserror::Error)]
pub enum PanoptoError {
    #[error("Not a Panopto lecture link: {0}")]
    BadUrl(String),
    #[error("Signed out of Recap — sign in again")]
    NotAuthorized,
    #[error("This lecture has no audio or video stream")]
    NoStream,
    #[error("Saved sign-in is unreadable — sign in again")]
    CorruptSession,
    #[error("Panopto error: {0}")]
    Api(String),
    #[error("Network error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("File error: {0}")]
    Io(#[from] io::Error),
    #[error("Cancelled")]
    Cancelled,
    #[error("Bad JSON: {0}")]
    Json(#[from] serde_json::Error),
}
