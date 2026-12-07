use std::fmt;
use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use crate::speed_editor::{Button, Report};

const JOG_INTERVAL: Duration = Duration::from_millis(20);
pub(crate) const MAX_BATCH_AGE: Duration = Duration::from_millis(350);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    StepFrames(i64),
    Press(Button),
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StepFrames(frames) => write!(f, "Step {frames:+} frame(s)"),
            Self::Press(button) => write!(f, "Press {button}"),
        }
    }
}

pub(crate) struct Batch {
    pub(crate) created: Instant,
    pub(crate) actions: Vec<Action>,
    #[cfg(windows)]
    pub(crate) wheel_counts: i64,
}

pub(crate) struct Router {
    counts_per_frame: i64,
    direction: i64,
    pending_counts: i64,
    #[cfg(windows)]
    counts_since_step: i64,
    flush_at: Option<Instant>,
    held: [Option<Button>; 6],
}

impl Router {
    pub(crate) fn new(counts_per_frame: NonZeroU32, invert_jog: bool) -> Self {
        Self {
            counts_per_frame: i64::from(counts_per_frame.get()),
            direction: if invert_jog { -1 } else { 1 },
            pending_counts: 0,
            #[cfg(windows)]
            counts_since_step: 0,
            flush_at: None,
            held: [None; 6],
        }
    }

    #[cfg(windows)]
    pub(crate) fn set_jog(&mut self, counts_per_frame: NonZeroU32, invert_jog: bool) {
        self.counts_per_frame = i64::from(counts_per_frame.get());
        self.direction = if invert_jog { -1 } else { 1 };
        self.pending_counts = 0;
        self.counts_since_step = 0;
        self.flush_at = None;
    }

    pub(crate) fn accept(&mut self, now: Instant, report: Option<Report>) -> Option<Batch> {
        let mut actions = Vec::new();
        match report {
            Some(Report::Jog { mode: 0, counts }) if counts != 0 => {
                let counts = self.direction * i64::from(counts);
                self.pending_counts += counts;
                #[cfg(windows)]
                {
                    self.counts_since_step += counts;
                }
                self.flush_at.get_or_insert(now + JOG_INTERVAL);
            }
            Some(Report::Keys(keys)) => {
                let mut presses = new_buttons(keys, self.held).peekable();
                self.held = keys;
                if presses.peek().is_some() {
                    self.flush(&mut actions);
                    actions.extend(presses.map(Action::Press));
                }
            }
            _ => {}
        }
        if self.flush_at.is_some_and(|due| now >= due) {
            self.flush(&mut actions);
        }
        (!actions.is_empty()).then(|| Batch {
            created: now,
            #[cfg(windows)]
            wheel_counts: if actions.iter().any(|a| matches!(a, Action::StepFrames(_))) {
                std::mem::take(&mut self.counts_since_step)
            } else {
                0
            },
            actions,
        })
    }

    fn flush(&mut self, actions: &mut Vec<Action>) {
        self.flush_at = None;
        let frames = self.pending_counts / self.counts_per_frame;
        self.pending_counts %= self.counts_per_frame;
        if frames != 0 {
            actions.push(Action::StepFrames(frames));
        }
    }
}

pub(crate) fn new_buttons(
    current: [Option<Button>; 6],
    previous: [Option<Button>; 6],
) -> impl Iterator<Item = Button> {
    (0..current.len()).filter_map(move |index| {
        let button = current[index]?;
        (!previous.contains(&Some(button)) && !current[..index].contains(&Some(button)))
            .then_some(button)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_flushes_before_press_and_carries_fraction_across_batches() {
        let mut router = Router::new(NonZeroU32::new(10).unwrap(), false);
        let start = Instant::now();
        let mark = Button::named("IN").unwrap();
        let keys = [Some(mark), None, None, None, None, None];
        assert!(
            router
                .accept(
                    start,
                    Some(Report::Jog {
                        mode: 0,
                        counts: 15
                    })
                )
                .is_none()
        );
        let batch = router.accept(start, Some(Report::Keys(keys))).unwrap();
        assert_eq!(batch.actions, [Action::StepFrames(1), Action::Press(mark)]);
        #[cfg(windows)]
        assert_eq!(batch.wheel_counts, 15);
        assert!(router.accept(start, Some(Report::Keys(keys))).is_none());
        assert!(
            router
                .accept(
                    start,
                    Some(Report::Jog {
                        mode: 0,
                        counts: -15
                    })
                )
                .is_none()
        );
        let batch = router.accept(start + JOG_INTERVAL, None).unwrap();
        assert_eq!(batch.actions, [Action::StepFrames(-1)]);
        #[cfg(windows)]
        assert_eq!(batch.wheel_counts, -15);
        assert!(
            router
                .accept(start + JOG_INTERVAL, Some(Report::Keys([None; 6])))
                .is_none()
        );
        assert_eq!(
            router
                .accept(start + JOG_INTERVAL, Some(Report::Keys(keys)))
                .unwrap()
                .actions,
            [Action::Press(mark)]
        );
    }
}
