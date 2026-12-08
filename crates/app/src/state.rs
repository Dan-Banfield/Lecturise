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

pub static SETTINGS: GlobalSignal<Settings> =
    Signal::global(|| Settings::load().unwrap_or_default());
/// Set when the settings file exists but could not be parsed; defaults are in use.
pub static SETTINGS_ERROR: GlobalSignal<Option<String>> =
    Signal::global(|| Settings::load().err().map(|e| e.to_string()));
pub static ROUTE: GlobalSignal<Route> = Signal::global(|| Route::Library);
/// Read and written by the Panopto login flow in a later task.
#[allow(dead_code)]
pub static SESSION: GlobalSignal<Option<panopto::Session>> = Signal::global(|| None);
