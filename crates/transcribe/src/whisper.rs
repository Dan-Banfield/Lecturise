use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use crate::{Segment, TranscribeError};

#[derive(Debug, Clone)]
pub struct TranscribeOptions {
    /// Worker threads (default 8).
    pub threads: i32,
    /// `None` = auto-detect.
    pub language: Option<String>,
    /// Lecture title + course, to bias vocabulary.
    pub initial_prompt: String,
}

impl Default for TranscribeOptions {
    fn default() -> Self {
        Self {
            threads: 8,
            language: None,
            initial_prompt: String::new(),
        }
    }
}

/// Transcribe 16 kHz mono samples. Returns segments and the language code used.
pub fn transcribe(
    model: &Path,
    samples: &[f32],
    opts: &TranscribeOptions,
    on_progress: impl FnMut(i32) + 'static,
    cancel: Arc<AtomicBool>,
) -> Result<(Vec<Segment>, String), TranscribeError> {
    whisper_rs::install_logging_hooks();
    let ctx = WhisperContext::new_with_params(model, WhisperContextParameters::default())?;
    let mut state = ctx.create_state()?;

    let mut params = FullParams::new(SamplingStrategy::BeamSearch {
        beam_size: 5,
        patience: -1.0,
    });
    params.set_n_threads(opts.threads);
    params.set_language(opts.language.as_deref());
    if !opts.initial_prompt.is_empty() {
        params.set_initial_prompt(&opts.initial_prompt);
    }
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_progress_callback_safe(on_progress);
    let abort = Arc::clone(&cancel);
    params.set_abort_callback_safe(move || abort.load(Ordering::Relaxed));

    let run = state.full(params, samples);
    if cancel.load(Ordering::Relaxed) {
        return Err(TranscribeError::Cancelled);
    }
    run?;

    let segments = (0..state.full_n_segments())
        .filter_map(|i| state.get_segment(i))
        .map(|s| {
            Ok(Segment {
                start_ms: s.start_timestamp() * 10,
                end_ms: s.end_timestamp() * 10,
                text: s.to_str_lossy()?.trim().to_string(),
            })
        })
        .collect::<Result<Vec<_>, TranscribeError>>()?;
    let lang = opts
        .language
        .clone()
        .or_else(|| whisper_rs::get_lang_str(state.full_lang_id_from_state()).map(str::to_string))
        .unwrap_or_default();
    Ok((segments, lang))
}
