//! Limits how often progress reaches the UI: a download can report thousands of tiny steps.

use std::sync::Mutex;
use std::time::{Duration, Instant};

const MIN_DELTA: f32 = 0.005;
const MIN_INTERVAL: Duration = Duration::from_millis(250);

/// Lets a progress value through when it moved by >= 0.005 or >= 250 ms passed since the last
/// one let through; 0 and 1 always pass.
#[derive(Default)]
pub struct Throttle {
    last: Option<(f32, Instant)>,
}

impl Throttle {
    pub fn allow(&mut self, value: f32, now: Instant) -> bool {
        let pass = match self.last {
            None => true,
            Some(_) if value <= 0.0 || value >= 1.0 => true,
            Some((v, t)) => (value - v).abs() >= MIN_DELTA || now.duration_since(t) >= MIN_INTERVAL,
        };
        if pass {
            self.last = Some((value, now));
        }
        pass
    }
}

/// A [`Throttle`] usable from a shared `Fn` sink.
#[derive(Default)]
pub struct SharedThrottle(Mutex<Throttle>);

impl SharedThrottle {
    pub fn allow(&self, value: f32) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .allow(value, Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throttles_small_fast_steps_but_not_edges() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut t = Throttle::default();
        assert!(t.allow(0.0, ms(0)));
        assert!(!t.allow(0.001, ms(10)));
        assert!(!t.allow(0.004, ms(20)));
        assert!(t.allow(0.006, ms(30)), "moved >= 0.005 since last emitted");
        assert!(!t.allow(0.007, ms(100)));
        assert!(t.allow(0.007, ms(300)), "250 ms elapsed");
        assert!(t.allow(1.0, ms(301)), "1 always passes");
        assert!(t.allow(0.0, ms(302)), "0 always passes");
    }
}
