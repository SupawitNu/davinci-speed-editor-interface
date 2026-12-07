use std::time::{Duration, Instant};

const IDLE_GAP: Duration = Duration::from_millis(120);
const MIN_SAMPLE_PERIOD: f64 = 0.012;
const FINE_SPEED: f64 = 850_000.0;
const FULL_SPEED: f64 = 3_200_000.0;

#[derive(Clone, Copy)]
pub(super) struct WheelSample {
    pub(super) at: Instant,
    pub(super) counts: i64,
}

#[derive(Default)]
pub(super) struct DialMotion {
    previous: Option<(Instant, i64)>,
    speed: f64,
    remainder: f64,
}

impl DialMotion {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn scale(&mut self, frames: i64, sample: WheelSample, max_gain: f64) -> i64 {
        if frames == 0 {
            return 0;
        }
        let direction = frames.signum();
        let previous = self.previous.replace((sample.at, direction));
        let Some((at, prior_direction)) = previous else {
            return frames;
        };
        let elapsed = sample.at.saturating_duration_since(at);
        if elapsed >= IDLE_GAP || direction != prior_direction {
            self.speed = 0.;
            self.remainder = 0.;
            return frames;
        }

        // Use unscaled HID counts so changing profile sensitivity does not
        // change the physical speed at which the acceleration kicks in.
        let seconds = elapsed.as_secs_f64().max(MIN_SAMPLE_PERIOD);
        let measured = (sample.counts.unsigned_abs() as f64 / seconds).min(FULL_SPEED * 2.);
        // Ease into the boost and return to precision faster when slowing down.
        let response = if measured > self.speed { 0.050 } else { 0.022 };
        self.speed += (measured - self.speed) * (1. - (-seconds / response).exp());

        let ramp = ((self.speed - FINE_SPEED) / (FULL_SPEED - FINE_SPEED)).clamp(0., 1.);
        if ramp == 0. {
            self.remainder = 0.;
            return frames;
        }
        let eased = ramp * ramp * (3. - 2. * ramp);
        let gain = 1. + (max_gain - 1.) * eased;
        let output = frames.unsigned_abs() as f64 * gain + self.remainder;
        self.remainder = output.fract();
        output as i64 * direction
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_motion_stays_precise_and_fast_motion_eases_into_a_bounded_boost() {
        let start = Instant::now();
        let check = |counts, steps| {
            let mut curve = DialMotion::default();
            (0..6)
                .map(|index| {
                    curve.scale(
                        steps,
                        WheelSample {
                            at: start + Duration::from_millis(25 * index),
                            counts,
                        },
                        3.,
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(check(8_000, 1), vec![1; 6]);
        let fast = check(90_000, 2);
        assert_eq!(fast[0], 2);
        assert!(fast[5] > fast[1]);
        assert!(fast.iter().all(|step| (2..=6).contains(step)));
    }

    #[test]
    fn pausing_or_reversing_does_not_carry_the_previous_boost() {
        let mut curve = DialMotion::default();
        let start = Instant::now();
        let sample = |index: u64, counts| WheelSample {
            at: start + Duration::from_millis(25 * index),
            counts,
        };
        for index in 0..5 {
            curve.scale(4, sample(index, 120_000), 3.);
        }
        assert_eq!(curve.scale(-1, sample(5, -12_000), 3.), -1);
        assert_eq!(curve.scale(2, sample(18, 90_000), 3.), 2);
        assert_eq!(curve.scale(0, sample(19, 0), 3.), 0);
    }
}
