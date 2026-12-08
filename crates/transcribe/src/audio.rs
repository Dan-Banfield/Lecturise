use std::path::Path;

use crate::TranscribeError;

/// Load a 16 kHz mono 16-bit PCM WAV as f32 samples in `-1.0..=1.0`.
pub fn load_wav_16k_mono(path: &Path) -> Result<Vec<f32>, TranscribeError> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    if spec.channels != 1
        || spec.sample_rate != 16_000
        || spec.sample_format != hound::SampleFormat::Int
        || spec.bits_per_sample != 16
    {
        return Err(TranscribeError::BadAudio(format!(
            "expected 16 kHz mono 16-bit PCM WAV, got {} Hz, {} channel(s), {}-bit {:?}",
            spec.sample_rate, spec.channels, spec.bits_per_sample, spec.sample_format
        )));
    }
    reader
        .samples::<i16>()
        .map(|s| s.map(|v| f32::from(v) / 32768.0).map_err(Into::into))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, channels: u16, rate: u32) {
        let spec = hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for _ in 0..(rate * u32::from(channels) / 10) {
            w.write_sample(16384i16).unwrap();
        }
        w.finalize().unwrap();
    }

    #[test]
    fn rejects_stereo_wav() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("s.wav");
        write(&p, 2, 16_000);
        let err = load_wav_16k_mono(&p).unwrap_err();
        assert!(matches!(err, TranscribeError::BadAudio(_)));
        assert!(err.to_string().contains("2 channel"));
    }

    #[test]
    fn loads_mono_16k() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("m.wav");
        write(&p, 1, 16_000);
        let s = load_wav_16k_mono(&p).unwrap();
        assert_eq!(s.len(), 1600);
        assert!((s[0] - 0.5).abs() < 1e-4);
    }
}
