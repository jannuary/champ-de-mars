use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const FRAME_STATS_SAMPLES: usize = 240;

#[derive(Default)]
pub struct FrameStats {
    render_durations: VecDeque<Duration>,
    present_intervals: VecDeque<Duration>,
    queue_latencies: VecDeque<Duration>,
    queue_intervals: VecDeque<Duration>,
    last_presented_at: Option<Instant>,
    last_queued_at: Option<Instant>,
    queued_at: VecDeque<Instant>,
    presented_frames: u64,
    empty_renders: u64,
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

    pub fn note_presented(&mut self, output: &str, now: Instant) {
        self.presented_frames += 1;
        if let Some(previous) = self.last_presented_at.replace(now) {
            push_bounded(&mut self.present_intervals, now.duration_since(previous));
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
            self.presented_frames = 0;
            self.empty_renders = 0;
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
        tracing::info!(
            "frame times {output}: presented={} present_avg={present_avg:.2}ms present_p95={present_p95:.2}ms present_max={present_max:.2}ms fps={fps:.1} render_avg={render_avg:.2}ms render_p95={render_p95:.2}ms render_max={render_max:.2}ms queue_avg={queue_avg:.2}ms queue_p95={queue_p95:.2}ms queue_max={queue_max:.2}ms queue_int_avg={queue_interval_avg:.2}ms queue_int_p95={queue_interval_p95:.2}ms queue_int_max={queue_interval_max:.2}ms empty_renders={}",
            self.presented_frames,
            self.empty_renders,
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
