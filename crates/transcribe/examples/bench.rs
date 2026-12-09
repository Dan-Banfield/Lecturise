//! Measure whisper speed on a 16 kHz mono WAV with different settings.
//!
//! cargo run --release -p transcribe --example bench -- <model.bin> <clip.wav>
//! Env: THREADS (default 4), BEAM (0 = greedy, default 5), FA (1 = flash attention, default 0).

use std::time::Instant;

use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

fn env(name: &str, default: i32) -> i32 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (model, wav) = (&args[1], &args[2]);
    let (threads, beam, fa) = (env("THREADS", 4), env("BEAM", 5), env("FA", 0) == 1);

    let mut reader = hound::WavReader::open(wav).expect("open wav");
    let samples: Vec<f32> = reader
        .samples::<i16>()
        .map(|s| f32::from(s.expect("sample")) / 32768.0)
        .collect();
    let secs = samples.len() as f64 / 16_000.0;

    if std::env::var_os("WHISPER_LOG").is_none() {
        whisper_rs::install_logging_hooks();
    }
    let mut cp = WhisperContextParameters::default();
    cp.flash_attn(fa);
    let ctx = WhisperContext::new_with_params(model, cp).expect("model");
    let mut state = ctx.create_state().expect("state");
    let strategy = if beam > 0 {
        SamplingStrategy::BeamSearch { beam_size: beam, patience: -1.0 }
    } else {
        SamplingStrategy::Greedy { best_of: 1 }
    };
    let mut p = FullParams::new(strategy);
    p.set_n_threads(threads);
    p.set_language(Some("en"));
    p.set_print_progress(false);
    p.set_print_realtime(false);
    if std::env::var_os("NO_FALLBACK").is_some() {
        p.set_temperature_inc(0.0);
    }

    let t = Instant::now();
    state.full(p, &samples).expect("full");
    let took = t.elapsed().as_secs_f64();
    let text: String = (0..state.full_n_segments())
        .filter_map(|i| state.get_segment(i))
        .filter_map(|s| s.to_str_lossy().ok().map(|c| c.into_owned()))
        .collect();
    println!(
        "threads={threads} beam={beam} fa={fa}: {took:.1}s for {secs:.0}s audio = {:.2}x realtime",
        secs / took
    );
    println!("{}", text.chars().take(300).collect::<String>());
}
