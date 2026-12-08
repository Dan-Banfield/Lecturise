//! Global application state.

use dioxus::prelude::*;

use crate::settings::Settings;

/// Job and Viewer are navigated to by later tasks.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    Library,
    NewLecture,
    /// Lecture id.
    Job(String),
    Viewer(String),
    Settings,
}

/// Defaults until `App` loads the settings file once at startup.
pub static SETTINGS: GlobalSignal<Settings> = Signal::global(Settings::default);
/// Set at startup when the settings file exists but could not be parsed; defaults are in use.
pub static SETTINGS_ERROR: GlobalSignal<Option<String>> = Signal::global(|| None);
pub static ROUTE: GlobalSignal<Route> = Signal::global(|| Route::Library);
/// The captured Recap (Panopto) session; `None` when signed out.
pub static SESSION: GlobalSignal<Option<panopto::Session>> = Signal::global(|| None);
/// True while a Recap sign-in window is open; shared so every sign-in button reflects it.
pub static SIGNIN_BUSY: GlobalSignal<bool> = Signal::global(|| false);
