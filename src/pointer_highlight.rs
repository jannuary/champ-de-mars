use std::time::{Duration, Instant};

use smithay::utils::{Logical, Point};

const SAMPLE_INTERVAL: Duration = Duration::from_millis(10);
const HISTORY_DURATION: Duration = Duration::from_millis(500);
const MINIMUM_TURNING_DEGREES: f64 = 500.0;
const MINIMUM_PEAK_SPEED_PIXELS_PER_SECOND: f64 = 1500.0;
const GROW_DURATION: Duration = Duration::from_millis(350);
const SHRINK_DURATION: Duration = Duration::from_millis(250);
pub const MAXIMUM_CURSOR_SCALE: f64 = 3.0;
const RESTING_CURSOR_SCALE: f64 = 1.0;

struct PointerSample {
    time: Instant,
    location: Point<f64, Logical>,
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Resting,
    Growing,
    Shrinking,
}

pub struct PointerHighlight {
    samples: Vec<PointerSample>,
    phase: Phase,
    phase_started: Instant,
    scale_at_phase_start: f64,
}

impl PointerHighlight {
    pub fn new() -> Self {
        Self {
            samples: Vec::new(),
            phase: Phase::Resting,
            phase_started: Instant::now(),
            scale_at_phase_start: RESTING_CURSOR_SCALE,
        }
    }

    pub fn record_movement(&mut self, location: Point<f64, Logical>) {
        let now = Instant::now();
        let sampled_recently = self
            .samples
            .last()
            .is_some_and(|sample| now.duration_since(sample.time) < SAMPLE_INTERVAL);
        if sampled_recently {
            return;
        }
        self.samples.push(PointerSample {
            time: now,
            location,
        });
        self.update(now);
    }

    pub fn is_active(&self) -> bool {
        self.phase != Phase::Resting
    }

    pub fn cursor_scale(&mut self) -> f64 {
        let now = Instant::now();
        self.update(now);
        self.scale_at(now)
    }

    fn update(&mut self, now: Instant) {
        self.samples
            .retain(|sample| now.duration_since(sample.time) <= HISTORY_DURATION);
        let jiggling = self.is_jiggling();
        match self.phase {
            Phase::Growing if !jiggling => self.enter_phase(Phase::Shrinking, now),
            Phase::Resting | Phase::Shrinking if jiggling => self.enter_phase(Phase::Growing, now),
            Phase::Shrinking if self.phase_progress(now) >= 1.0 => {
                self.enter_phase(Phase::Resting, now)
            }
            _ => {}
        }
    }

    fn enter_phase(&mut self, phase: Phase, now: Instant) {
        self.scale_at_phase_start = self.scale_at(now);
        self.phase = phase;
        self.phase_started = now;
    }

    fn phase_progress(&self, now: Instant) -> f64 {
        let duration = match self.phase {
            Phase::Growing => GROW_DURATION,
            Phase::Shrinking | Phase::Resting => SHRINK_DURATION,
        };
        (now.duration_since(self.phase_started).as_secs_f64() / duration.as_secs_f64()).min(1.0)
    }

    fn scale_at(&self, now: Instant) -> f64 {
        let progress = self.phase_progress(now);
        let (target_scale, eased_progress) = match self.phase {
            Phase::Resting => return RESTING_CURSOR_SCALE,
            Phase::Growing => (MAXIMUM_CURSOR_SCALE, ease_out_quadratic(progress)),
            Phase::Shrinking => (RESTING_CURSOR_SCALE, ease_in_quadratic(progress)),
        };
        self.scale_at_phase_start + (target_scale - self.scale_at_phase_start) * eased_progress
    }

    fn is_jiggling(&self) -> bool {
        let turning_degrees: f64 = self
            .samples
            .windows(3)
            .map(|triple| turning_angle_degrees(&triple[0], &triple[1], &triple[2]))
            .sum();
        let peak_speed = self
            .samples
            .windows(2)
            .map(|pair| speed_pixels_per_second(&pair[0], &pair[1]))
            .fold(0.0, f64::max);
        turning_degrees > MINIMUM_TURNING_DEGREES
            && peak_speed > MINIMUM_PEAK_SPEED_PIXELS_PER_SECOND
    }
}

fn turning_angle_degrees(
    first: &PointerSample,
    middle: &PointerSample,
    last: &PointerSample,
) -> f64 {
    let incoming = middle.location - first.location;
    let outgoing = last.location - middle.location;
    let length_product = length(incoming) * length(outgoing);
    if length_product == 0.0 {
        return 0.0;
    }
    let cosine = (incoming.x * outgoing.x + incoming.y * outgoing.y) / length_product;
    cosine.clamp(-1.0, 1.0).acos().to_degrees()
}

fn speed_pixels_per_second(earlier: &PointerSample, later: &PointerSample) -> f64 {
    let elapsed_seconds = later.time.duration_since(earlier.time).as_secs_f64();
    length(later.location - earlier.location) / elapsed_seconds
}

fn length(vector: Point<f64, Logical>) -> f64 {
    vector.x.hypot(vector.y)
}

fn ease_out_quadratic(progress: f64) -> f64 {
    1.0 - (1.0 - progress).powi(2)
}

fn ease_in_quadratic(progress: f64) -> f64 {
    progress * progress
}
