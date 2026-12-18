use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use smithay::utils::{Clock, Monotonic};

const FRAME_STATS_SAMPLES: usize = 240;

#[derive(Default)]
pub struct FrameStats {
    render_durations: VecDeque<Duration>,
    present_intervals: VecDeque<Duration>,
    flip_intervals: VecDeque<Duration>,
    handler_delays: VecDeque<Duration>,
    queue_latencies: VecDeque<Duration>,
    queue_intervals: VecDeque<Duration>,
    last_presented_at: Option<Instant>,
    last_flip_at: Option<Duration>,
    last_queued_at: Option<Instant>,
    queued_at: VecDeque<Instant>,
    presented_frames: u64,
    empty_renders: u64,
    scanout_frames: u64,
    composited_frames: u64,
}

impl FrameStats {
    pub fn note_render(&mut self, duration: Duration) {
        push_bounded(&mut self.render_durations, duration);
    }

    pub fn note_queued(&mut self, at: Instant) {
        if let Some(previous) = self.last_queued_at.replace(at) {
            push_bounded(&mut self.queue_intervals, at.duration_since(previous));
        }
        push_bounded(&mut self.queued_at, at);
    }

    pub fn note_empty_render(&mut self) {
        self.empty_renders += 1;
    }

    pub fn note_scanout(&mut self, scanned_out: bool) {
        match scanned_out {
            true => self.scanout_frames += 1,
            false => self.composited_frames += 1,
        }
    }

    pub fn note_presented(&mut self, output: &str, now: Instant, flip_time: Option<Duration>) {
        self.presented_frames += 1;
        if let Some(previous) = self.last_presented_at.replace(now) {
            push_bounded(&mut self.present_intervals, now.duration_since(previous));
        }
        if let Some(flip_time) = flip_time {
            let handler_delay = Duration::from_micros(
                Clock::<Monotonic>::new()
                    .now()
                    .as_micros()
                    .saturating_sub(u64::try_from(flip_time.as_micros()).unwrap_or(u64::MAX)),
            );
            push_bounded(&mut self.handler_delays, handler_delay);
            if let Some(previous) = self.last_flip_at.replace(flip_time) {
                push_bounded(&mut self.flip_intervals, flip_time.saturating_sub(previous));
            }
        }
        if let Some(queued_at) = self.queued_at.pop_front() {
            push_bounded(&mut self.queue_latencies, now.duration_since(queued_at));
        }
        if self.present_intervals.len() >= FRAME_STATS_SAMPLES {
            self.log(output);
            self.present_intervals.clear();
            self.render_durations.clear();
            self.queue_latencies.clear();
            self.queue_intervals.clear();
            self.flip_intervals.clear();
            self.handler_delays.clear();
            self.presented_frames = 0;
            self.empty_renders = 0;
            self.scanout_frames = 0;
            self.composited_frames = 0;
        }
    }

    fn log(&self, output: &str) {
        let (present_avg, present_p95, present_max) = summarize(&self.present_intervals);
        let fps = match present_avg > 0.0 {
            true => 1000.0 / present_avg,
            false => 0.0,
        };
        let (render_avg, render_p95, render_max) = summarize(&self.render_durations);
        let (queue_avg, queue_p95, queue_max) = summarize(&self.queue_latencies);
        let (queue_interval_avg, queue_interval_p95, queue_interval_max) =
            summarize(&self.queue_intervals);
        let (flip_avg, flip_p95, flip_max) = summarize(&self.flip_intervals);
        let (handler_avg, handler_p95, handler_max) = summarize(&self.handler_delays);
        tracing::info!(
            "frame times {output}: presented={} present_avg={present_avg:.2}ms present_p95={present_p95:.2}ms present_max={present_max:.2}ms fps={fps:.1} render_avg={render_avg:.2}ms render_p95={render_p95:.2}ms render_max={render_max:.2}ms queue_avg={queue_avg:.2}ms queue_p95={queue_p95:.2}ms queue_max={queue_max:.2}ms queue_int_avg={queue_interval_avg:.2}ms queue_int_p95={queue_interval_p95:.2}ms queue_int_max={queue_interval_max:.2}ms flip_avg={flip_avg:.2}ms flip_p95={flip_p95:.2}ms flip_max={flip_max:.2}ms handler_avg={handler_avg:.2}ms handler_p95={handler_p95:.2}ms handler_max={handler_max:.2}ms empty_renders={} scanout={} composited={}",
            self.presented_frames,
            self.empty_renders,
            self.scanout_frames,
            self.composited_frames,
        );
    }
}

fn push_bounded<T>(samples: &mut VecDeque<T>, sample: T) {
    if samples.len() >= FRAME_STATS_SAMPLES {
        samples.pop_front();
    }
    samples.push_back(sample);
}

fn summarize(samples: &VecDeque<Duration>) -> (f64, f64, f64) {
    if samples.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut sorted: Vec<Duration> = samples.iter().copied().collect();
    sorted.sort_unstable();
    let total_ms: f64 = sorted
        .iter()
        .map(|sample| sample.as_secs_f64() * 1000.0)
        .sum();
    let average_ms = total_ms / sorted.len() as f64;
    let p95_index = (sorted.len() * 95 / 100).min(sorted.len() - 1);
    let to_ms = |sample: Duration| sample.as_secs_f64() * 1000.0;
    (
        average_ms,
        to_ms(sorted[p95_index]),
        to_ms(sorted[sorted.len() - 1]),
    )
}
