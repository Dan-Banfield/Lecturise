use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use whisper_rs::{FullParams, SegmentCallbackData, SamplingStrategy, WhisperContext, WhisperContextParameters};

use crate::{Segment, TranscribeError};

#[derive(Debug, Clone)]
pub struct TranscribeOptions {
    /// Worker threads; callers pass the physical-core count (default 4).
    pub threads: i32,
    /// Use the GPU when the build has one (Vulkan); whisper.cpp falls back to CPU otherwise.
    pub gpu: bool,
    /// The model is English-only: always decode English, whatever `language` says.
    pub english_only: bool,
    /// `None` = auto-detect.
    pub language: Option<String>,
    /// Lecture title + course, to bias vocabulary.
    pub initial_prompt: String,
}

impl Default for TranscribeOptions {
    fn default() -> Self {
        Self {
            threads: 4,
            gpu: true,
            english_only: false,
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
    on_progress: impl FnMut(f32) + 'static,
    cancel: Arc<AtomicBool>,
) -> Result<(Vec<Segment>, String), TranscribeError> {
    whisper_rs::install_logging_hooks();
    let mut cp = WhisperContextParameters::default();
    cp.use_gpu(opts.gpu);
    // Flash attention is 3x slower on Vulkan (measured on an Iris Xe: small.en q5_1,
    // 2-minute clip), so keep it off explicitly.
    cp.flash_attn(false);
    let ctx = WhisperContext::new_with_params(model, cp)?;
    let mut state = ctx.create_state()?;
    let language = effective_language(opts);

    // Greedy decoding with whisper's default temperature fallback: several times faster
    // than beam search for near-identical lecture text.
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_n_threads(opts.threads);
    params.set_language(language.as_deref());
    if !opts.initial_prompt.is_empty() {
        params.set_initial_prompt(&opts.initial_prompt);
    }
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    let total_secs = samples.len() as f64 / SAMPLE_RATE;
    let mut on_progress = on_progress;
    let mut last = 0.0f32;
    // Model and state are ready: the first segment can take a while.
    on_progress(0.0);
    let progress = Rc::new(RefCell::new(on_progress));
    let in_segments = Rc::clone(&progress);
    params.set_segment_callback_safe_lossy(move |seg: SegmentCallbackData| {
        last = segment_fraction(seg.end_timestamp, total_secs, last);
        (in_segments.borrow_mut())(last);
    });
    // `whisper-rs` 0.16's `set_abort_callback_safe` has UB: it double-boxes into
    // `Box<Box<dyn FnMut() -> bool>>` but registers `trampoline::<F>`, so the trampoline
    // reads out-of-bounds heap memory as `F` and spuriously aborts with error code -6.
    // Pass `&*cancel` directly through the C callback instead (no extra allocation or leak).
    unsafe extern "C" fn should_abort(user_data: *mut std::ffi::c_void) -> bool {
        // SAFETY: `user_data` points to `cancel`'s `AtomicBool`, which outlives `state.full`.
        unsafe { (*(user_data as *const AtomicBool)).load(Ordering::Relaxed) }
    }
    // SAFETY: `cancel` is an `Arc<AtomicBool>` alive for the whole `state.full` call, and
    // `AtomicBool` is `Sync` across whisper.cpp's worker threads.
    unsafe {
        params.set_abort_callback(Some(should_abort));
        params.set_abort_callback_user_data((&*cancel as *const AtomicBool).cast_mut().cast());
    }

    let run = state.full(params, samples);
    if cancel.load(Ordering::Relaxed) {
        return Err(TranscribeError::Cancelled);
    }
    run?;
    (progress.borrow_mut())(1.0);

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
    let lang = language
        .clone()
        .or_else(|| whisper_rs::get_lang_str(state.full_lang_id_from_state()).map(str::to_string))
        .unwrap_or_default();
    Ok((segments, lang))
}

const SAMPLE_RATE: f64 = 16_000.0;

/// English-only models are always decoded as English.
fn effective_language(opts: &TranscribeOptions) -> Option<String> {
    if opts.english_only {
        Some("en".to_string())
    } else {
        opts.language.clone()
    }
}

/// Progress after a segment ending at `end_centis` (10 ms units): clamped to `0..=1`, never
/// below `last`.
fn segment_fraction(end_centis: i64, total_secs: f64, last: f32) -> f32 {
    if total_secs <= 0.0 {
        return last;
    }
    let f = (end_centis as f64 / 100.0 / total_secs).clamp(0.0, 1.0) as f32;
    f.max(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fraction_is_proportional_clamped_and_monotonic() {
        assert!((segment_fraction(3000, 120.0, 0.0) - 0.25).abs() < 1e-6);
        assert_eq!(segment_fraction(99_999, 120.0, 0.0), 1.0);
        assert_eq!(segment_fraction(-5, 120.0, 0.0), 0.0);
        assert_eq!(segment_fraction(1000, 120.0, 0.5), 0.5);
        assert_eq!(segment_fraction(1000, 0.0, 0.3), 0.3);
    }

    #[test]
    fn english_only_models_ignore_the_language_setting() {
        let mut o = TranscribeOptions {
            language: Some("fr".into()),
            ..TranscribeOptions::default()
        };
        assert_eq!(effective_language(&o).as_deref(), Some("fr"));
        o.english_only = true;
        assert_eq!(effective_language(&o).as_deref(), Some("en"));
        o.language = None;
        assert_eq!(effective_language(&o).as_deref(), Some("en"));
    }
}
