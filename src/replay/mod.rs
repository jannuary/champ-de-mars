mod audio;
mod libav;
mod mux;
mod ring;
mod video;

use std::{
    ffi::CStr,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, ExportMem, Offscreen,
            damage::OutputDamageTracker,
            gles::{GlesRenderer, GlesTexture},
        },
    },
    output::Output,
    reexports::calloop::timer::{TimeoutAction, Timer},
    utils::{Buffer, Physical, Rectangle, Size, Transform},
};

use self::{
    audio::{AudioCapture, AudioSource},
    libav::StreamParameters,
    ring::{EncodedPacket, PacketRing, VIDEO_STREAM},
    video::{CapturedFrame, VideoEncoder, VideoSettings},
};
use crate::{
    logging::state_directory,
    render::{DesktopElement, clear_color, desktop_elements, output_scale},
    state::Desktop,
};

const LENGTH_VARIABLE: &str = "CHAMP_DE_MARS_REPLAY_SECONDS";
const FRAME_RATE_VARIABLE: &str = "CHAMP_DE_MARS_REPLAY_FPS";
const VIDEO_BITRATE_VARIABLE: &str = "CHAMP_DE_MARS_REPLAY_KBITS";
const ENCODER_VARIABLE: &str = "CHAMP_DE_MARS_REPLAY_ENCODER";
const DESKTOP_AUDIO_VARIABLE: &str = "CHAMP_DE_MARS_REPLAY_AUDIO";
const MICROPHONE_VARIABLE: &str = "CHAMP_DE_MARS_REPLAY_MICROPHONE";
const VAAPI_DEVICE_VARIABLE: &str = "CHAMP_DE_MARS_VAAPI_DEVICE";
const SWITCHED_ON: &str = "1";
const SWITCHED_OFF: &str = "0";

const DEFAULT_LENGTH_SECONDS: u64 = 60;
const DEFAULT_FRAMES_PER_SECOND: u32 = 60;
const SLOWEST_FRAMES_PER_SECOND: u32 = 1;
const FASTEST_FRAMES_PER_SECOND: u32 = 240;
// About 8 Mbit/s for 1920x1080 at 60 frames a second.
const BITS_PER_PIXEL_PER_FRAME: f64 = 0.064;
const LOWEST_DEFAULT_BITS_PER_SECOND: i64 = 4_000_000;
const HIGHEST_DEFAULT_BITS_PER_SECOND: i64 = 40_000_000;
const BITS_PER_KILOBIT: i64 = 1000;
// An unchanged screen is still recorded this often, so every stretch of the
// buffer has frames and keyframes to start a clip from.
const UNCHANGED_SCREEN_FRAME_INTERVAL: Duration = Duration::from_secs(1);
const FULL_REDRAW_BUFFER_AGE: usize = 0;
const BUFFER_AGE_OF_OWN_TEXTURE: usize = 1;
const BYTES_PER_PIXEL: usize = 4;
const BLACK: u8 = 0;

const WAS_ON_FILE_NAME: &str = "replay-buffer-on";
const CLIP_DIRECTORY_NAME: &str = "Replays";
const FALLBACK_VIDEOS_DIRECTORY_BELOW_HOME: &str = "Videos";
const USER_DIRECTORIES_FILE_BELOW_HOME: &str = ".config/user-dirs.dirs";
const VIDEOS_DIRECTORY_KEY: &str = "XDG_VIDEOS_DIR=";
const HOME_PLACEHOLDER: &str = "$HOME";
const CLIP_TIME_FORMAT: &CStr = c"%Y-%m-%d %H-%M-%S";
const CLIP_TIME_CAPACITY: usize = 32;
const UNFINISHED_CLIP_SUFFIX: &str = ".part";
const SAVED_HOOK_BELOW_HOME: &str = ".config/champ-de-mars/replay-saved";
const NOTIFICATION_ICON: &str = "media-record-symbolic";
const NOTIFICATION_SENDER: &str = "Champ de Mars";

struct ReplaySettings {
    length: Duration,
    frames_per_second: u32,
    video_bits_per_second: Option<i64>,
    preferred_encoder: Option<String>,
    vaapi_device: Option<String>,
    records_desktop_audio: bool,
    records_microphone: bool,
}

fn variable(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

impl ReplaySettings {
    fn from_environment() -> Self {
        Self {
            length: Duration::from_secs(
                variable(LENGTH_VARIABLE)
                    .and_then(|seconds| seconds.parse().ok())
                    .filter(|seconds| *seconds > 0)
                    .unwrap_or(DEFAULT_LENGTH_SECONDS),
            ),
            frames_per_second: variable(FRAME_RATE_VARIABLE)
                .and_then(|rate| rate.parse().ok())
                .unwrap_or(DEFAULT_FRAMES_PER_SECOND)
                .clamp(SLOWEST_FRAMES_PER_SECOND, FASTEST_FRAMES_PER_SECOND),
            video_bits_per_second: variable(VIDEO_BITRATE_VARIABLE)
                .and_then(|kilobits| kilobits.parse::<i64>().ok())
                .filter(|kilobits| *kilobits > 0)
                .map(|kilobits| kilobits * BITS_PER_KILOBIT),
            preferred_encoder: variable(ENCODER_VARIABLE),
            vaapi_device: variable(VAAPI_DEVICE_VARIABLE),
            records_desktop_audio: variable(DESKTOP_AUDIO_VARIABLE).as_deref()
                != Some(SWITCHED_OFF),
            records_microphone: variable(MICROPHONE_VARIABLE).as_deref() == Some(SWITCHED_ON),
        }
    }

    fn frame_interval(&self) -> Duration {
        Duration::from_secs(1) / self.frames_per_second
    }
}

fn default_video_bits_per_second(width: u32, height: u32, frames_per_second: u32) -> i64 {
    let pixels_per_second = f64::from(width) * f64::from(height) * f64::from(frames_per_second);
    ((pixels_per_second * BITS_PER_PIXEL_PER_FRAME) as i64).clamp(
        LOWEST_DEFAULT_BITS_PER_SECOND,
        HIGHEST_DEFAULT_BITS_PER_SECOND,
    )
}

// What the encoder threads, the compositor and the thread saving a clip share.
pub struct Shared {
    started_at: Instant,
    ring: Mutex<PacketRing>,
    streams: Mutex<Vec<Option<Arc<StreamParameters>>>>,
    has_failed: AtomicBool,
    has_a_keyframe: AtomicBool,
}

fn locked<Guarded>(mutex: &Mutex<Guarded>) -> MutexGuard<'_, Guarded> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn now_microseconds(&self) -> i64 {
        self.started_at.elapsed().as_micros() as i64
    }

    fn keep(&self, packet: EncodedPacket) {
        if packet.stream == VIDEO_STREAM && packet.is_keyframe {
            self.has_a_keyframe.store(true, Ordering::Relaxed);
        }
        locked(&self.ring).push(packet);
    }

    fn describe_stream(&self, stream: usize, parameters: StreamParameters) {
        let mut streams = locked(&self.streams);
        if streams.len() <= stream {
            streams.resize_with(stream + 1, || None);
        }
        streams[stream] = Some(Arc::new(parameters));
    }

    fn note_failure(&self) {
        self.has_failed.store(true, Ordering::Relaxed);
    }
}

enum AfterCapture {
    KeepRecording,
    StartAgain,
}

pub struct ReplayBuffer {
    shared: Arc<Shared>,
    settings: ReplaySettings,
    output: Output,
    output_size: Size<i32, Physical>,
    encoded_width: usize,
    encoded_height: usize,
    video: VideoEncoder,
    _audio: Vec<AudioCapture>,
    texture: Option<GlesTexture>,
    damage_tracker: OutputDamageTracker,
    next_frame_is_due_at: Instant,
    last_frame_was_recorded_at: Option<Instant>,
    desktop_changed_since_last_frame: bool,
    last_frame_hid_the_desktop: bool,
    wakes_at: Option<Instant>,
    is_remembered_as_on: bool,
}

impl ReplayBuffer {
    fn start(output: Output, output_size: Size<i32, Physical>) -> Self {
        let settings = ReplaySettings::from_environment();
        let shared = Arc::new(Shared {
            started_at: Instant::now(),
            ring: Mutex::new(PacketRing::new(settings.length.as_micros() as i64)),
            streams: Mutex::new(Vec::new()),
            has_failed: AtomicBool::new(false),
            has_a_keyframe: AtomicBool::new(false),
        });
        // H.264 with 4:2:0 chroma needs even sizes; an odd last row or column is left out.
        let encoded_width = (output_size.w as u32) & !1;
        let encoded_height = (output_size.h as u32) & !1;
        let video = VideoEncoder::start(
            VideoSettings {
                width: encoded_width,
                height: encoded_height,
                frames_per_second: settings.frames_per_second,
                bits_per_second: settings.video_bits_per_second.unwrap_or_else(|| {
                    default_video_bits_per_second(
                        encoded_width,
                        encoded_height,
                        settings.frames_per_second,
                    )
                }),
                preferred_encoder: settings.preferred_encoder.clone(),
                vaapi_device: settings.vaapi_device.clone(),
            },
            shared.clone(),
        );
        let audio_sources = [
            (settings.records_desktop_audio, AudioSource::Desktop),
            (settings.records_microphone, AudioSource::Microphone),
        ];
        let audio = audio_sources
            .into_iter()
            .filter(|(is_recorded, _)| *is_recorded)
            .enumerate()
            .map(|(index, (_, source))| {
                AudioCapture::start(source, VIDEO_STREAM + 1 + index, shared.clone())
            })
            .collect();
        Self {
            shared,
            damage_tracker: OutputDamageTracker::new(
                output_size,
                output_scale(&output),
                Transform::Normal,
            ),
            output,
            output_size,
            encoded_width: encoded_width as usize,
            encoded_height: encoded_height as usize,
            video,
            _audio: audio,
            texture: None,
            next_frame_is_due_at: Instant::now(),
            last_frame_was_recorded_at: None,
            desktop_changed_since_last_frame: true,
            last_frame_hid_the_desktop: false,
            wakes_at: None,
            is_remembered_as_on: false,
            settings,
        }
    }

    fn wake_event_loop_at(&mut self, desktop: &Desktop, moment: Instant) {
        if self.wakes_at.is_some_and(|wakes_at| wakes_at <= moment) {
            return;
        }
        self.wakes_at = Some(moment);
        let delay = moment.saturating_duration_since(Instant::now());
        let scheduled =
            desktop
                .loop_handle
                .insert_source(Timer::from_duration(delay), |_, _, desktop| {
                    if let Some(replay) = desktop.replay.as_mut()
                        && replay
                            .wakes_at
                            .is_some_and(|wakes_at| wakes_at <= Instant::now())
                    {
                        replay.wakes_at = None;
                    }
                    TimeoutAction::Drop
                });
        if let Err(schedule_error) = scheduled {
            tracing::warn!("failed to schedule a replay frame: {schedule_error}");
        }
    }

    fn submit(&mut self, rgba_pixels: Vec<u8>, now: Instant) {
        self.video.submit(CapturedFrame {
            rgba_pixels,
            captured_at_microseconds: self.shared.now_microseconds(),
        });
        self.last_frame_was_recorded_at = Some(now);
        self.desktop_changed_since_last_frame = false;
    }

    fn record_desktop(
        &mut self,
        desktop: &mut Desktop,
        renderer: &mut GlesRenderer,
        now: Instant,
        is_time_for_an_unchanged_frame: bool,
    ) -> Result<(), String> {
        let describe = |error: &dyn std::fmt::Debug| format!("{error:?}");
        let elements: Vec<DesktopElement> = desktop_elements(desktop, &self.output, renderer, true)
            .map_err(|error| describe(&error))?;
        let buffer_size: Size<i32, Buffer> = (self.output_size.w, self.output_size.h).into();
        let must_redraw_everything = self.texture.is_none() || self.last_frame_hid_the_desktop;
        let texture = match &mut self.texture {
            Some(texture) => texture,
            empty => empty.insert(
                renderer
                    .create_buffer(Fourcc::Abgr8888, buffer_size)
                    .map_err(|error| describe(&error))?,
            ),
        };
        let mut framebuffer = renderer.bind(texture).map_err(|error| describe(&error))?;
        let buffer_age = match must_redraw_everything {
            true => FULL_REDRAW_BUFFER_AGE,
            false => BUFFER_AGE_OF_OWN_TEXTURE,
        };
        let rendered = self
            .damage_tracker
            .render_output(
                renderer,
                &mut framebuffer,
                buffer_age,
                &elements,
                clear_color(desktop),
            )
            .map_err(|error| describe(&error))?;
        let screen_changed = rendered.damage.is_some();
        rendered.sync.wait().map_err(|error| describe(&error))?;
        self.last_frame_hid_the_desktop = false;
        if !screen_changed && !is_time_for_an_unchanged_frame {
            self.desktop_changed_since_last_frame = false;
            return Ok(());
        }

        let whole_output = Rectangle::<i32, Buffer>::from_size(buffer_size);
        let mapping = renderer
            .copy_framebuffer(&framebuffer, whole_output, Fourcc::Abgr8888)
            .map_err(|error| describe(&error))?;
        let rendered_pixels = renderer
            .map_texture(&mapping)
            .map_err(|error| describe(&error))?;
        let mut rgba_pixels = self.video.pixel_buffer();
        let rendered_row_length = self.output_size.w as usize * BYTES_PER_PIXEL;
        let encoded_row_length = self.encoded_width * BYTES_PER_PIXEL;
        for (encoded_row, rendered_row) in rgba_pixels
            .chunks_exact_mut(encoded_row_length)
            .zip(rendered_pixels.chunks_exact(rendered_row_length))
            .take(self.encoded_height)
        {
            encoded_row.copy_from_slice(&rendered_row[..encoded_row_length]);
        }
        drop(framebuffer);
        self.submit(rgba_pixels, now);
        Ok(())
    }

    // A locked or blanked screen is recorded as black, like any other capture of it.
    fn record_hidden_desktop(&mut self, now: Instant, is_time_for_an_unchanged_frame: bool) {
        if self.last_frame_hid_the_desktop && !is_time_for_an_unchanged_frame {
            return;
        }
        let mut rgba_pixels = self.video.pixel_buffer();
        rgba_pixels.fill(BLACK);
        self.submit(rgba_pixels, now);
        self.last_frame_hid_the_desktop = true;
    }

    fn record_frame_if_due(
        &mut self,
        desktop: &mut Desktop,
        renderer: &mut GlesRenderer,
        desktop_changed: bool,
    ) -> Result<AfterCapture, String> {
        if self.shared.has_failed.load(Ordering::Relaxed) {
            return Err("its video encoder failed".to_string());
        }
        if desktop.output_size(&self.output) != Some(self.output_size) {
            return Ok(AfterCapture::StartAgain);
        }
        if !self.is_remembered_as_on && self.shared.has_a_keyframe.load(Ordering::Relaxed) {
            self.is_remembered_as_on = true;
            remember_whether_buffer_is_on(true);
        }
        self.desktop_changed_since_last_frame |= desktop_changed;
        let now = Instant::now();
        let is_time_for_an_unchanged_frame = self
            .last_frame_was_recorded_at
            .is_none_or(|recorded_at| now - recorded_at >= UNCHANGED_SCREEN_FRAME_INTERVAL);
        if !self.desktop_changed_since_last_frame && !is_time_for_an_unchanged_frame {
            return Ok(AfterCapture::KeepRecording);
        }
        if now < self.next_frame_is_due_at {
            self.wake_event_loop_at(desktop, self.next_frame_is_due_at);
            return Ok(AfterCapture::KeepRecording);
        }
        self.next_frame_is_due_at = now + self.settings.frame_interval();
        match desktop.desktop_is_hidden() {
            true => self.record_hidden_desktop(now, is_time_for_an_unchanged_frame),
            false => self.record_desktop(desktop, renderer, now, is_time_for_an_unchanged_frame)?,
        }
        let next_unchanged_frame_at =
            self.last_frame_was_recorded_at.unwrap_or(now) + UNCHANGED_SCREEN_FRAME_INTERVAL;
        self.wake_event_loop_at(desktop, next_unchanged_frame_at);
        Ok(AfterCapture::KeepRecording)
    }
}

// Called on every pass of the event loop that could have changed the screen.
// It records at most one frame per frame interval, and only when the screen
// changed or has been unchanged for a second.
pub fn record_replay_frame(
    desktop: &mut Desktop,
    renderer: &mut GlesRenderer,
    desktop_changed: bool,
) {
    let Some(mut replay) = desktop.replay.take() else {
        return;
    };
    match replay.record_frame_if_due(desktop, renderer, desktop_changed) {
        Ok(AfterCapture::KeepRecording) => desktop.replay = Some(replay),
        Ok(AfterCapture::StartAgain) => {
            tracing::info!("the recorded display changed, so the replay buffer starts again");
            drop(replay);
            desktop.start_replay_buffer();
        }
        Err(capture_error) => {
            tracing::warn!("the replay buffer stopped: {capture_error}");
            remember_whether_buffer_is_on(false);
            notify(
                "Replay buffer stopped",
                "Recording failed. The log has the reason.",
            );
        }
    }
}

fn was_on_file() -> PathBuf {
    state_directory().join(WAS_ON_FILE_NAME)
}

fn remember_whether_buffer_is_on(is_on: bool) {
    let remembered = match is_on {
        true => std::fs::create_dir_all(state_directory())
            .and_then(|()| std::fs::write(was_on_file(), "")),
        false => match std::fs::remove_file(was_on_file()) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        },
    };
    if let Err(error) = remembered {
        tracing::warn!("failed to remember whether the replay buffer is on: {error}");
    }
}

fn home_directory() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

fn videos_directory_named_in(user_directories: &str, home: &Path) -> Option<PathBuf> {
    let named = user_directories
        .lines()
        .find_map(|line| line.trim().strip_prefix(VIDEOS_DIRECTORY_KEY))?
        .trim_matches('"');
    let directory = match named.strip_prefix(HOME_PLACEHOLDER) {
        Some(below_home) => home.join(below_home.trim_start_matches('/')),
        None => PathBuf::from(named),
    };
    (directory.is_absolute() && directory != home).then_some(directory)
}

fn clip_directory() -> PathBuf {
    let home = home_directory();
    std::fs::read_to_string(home.join(USER_DIRECTORIES_FILE_BELOW_HOME))
        .ok()
        .and_then(|user_directories| videos_directory_named_in(&user_directories, &home))
        .unwrap_or_else(|| home.join(FALLBACK_VIDEOS_DIRECTORY_BELOW_HOME))
        .join(CLIP_DIRECTORY_NAME)
}

fn local_time_text() -> String {
    let seconds_since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since_epoch| since_epoch.as_secs() as libc::time_t);
    let mut text = [0 as libc::c_char; CLIP_TIME_CAPACITY];
    // SAFETY: localtime_r fills the zeroed struct, and strftime writes a
    // terminated string of at most the given capacity.
    unsafe {
        let mut local_time: libc::tm = std::mem::zeroed();
        libc::localtime_r(&seconds_since_epoch, &mut local_time);
        libc::strftime(
            text.as_mut_ptr(),
            CLIP_TIME_CAPACITY,
            CLIP_TIME_FORMAT.as_ptr(),
            &local_time,
        );
        CStr::from_ptr(text.as_ptr()).to_string_lossy().into_owned()
    }
}

fn quoted_for_gdbus(text: &str) -> String {
    format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"))
}

fn notify(title: &str, body: &str) {
    let sent = Command::new("gdbus")
        .args(["call", "--session"])
        .args(["--dest", "org.freedesktop.Notifications"])
        .args(["--object-path", "/org/freedesktop/Notifications"])
        .args(["--method", "org.freedesktop.Notifications.Notify"])
        .args([NOTIFICATION_SENDER, "0", NOTIFICATION_ICON])
        .args([quoted_for_gdbus(title), quoted_for_gdbus(body)])
        .args(["[]", "{}", "-1"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match sent {
        Ok(mut sender) => {
            std::thread::spawn(move || sender.wait());
        }
        Err(spawn_error) => tracing::warn!("failed to notify \"{title}\": {spawn_error}"),
    }
}

fn run_saved_hook(clip: &Path) {
    let hook = home_directory().join(SAVED_HOOK_BELOW_HOME);
    if !hook.is_file() {
        return;
    }
    match Command::new(&hook).arg(clip).spawn() {
        Ok(mut running_hook) => {
            std::thread::spawn(move || running_hook.wait());
        }
        Err(spawn_error) => {
            tracing::warn!("failed to run {}: {spawn_error}", hook.display())
        }
    }
}

fn save_clip(shared: &Shared, length: Duration) -> Result<PathBuf, String> {
    let packets = locked(&shared.ring).latest(length.as_micros() as i64);
    let streams = locked(&shared.streams).clone();
    let directory = clip_directory();
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("failed to create {}: {error}", directory.display()))?;
    let clip = directory.join(format!("Replay {}.mp4", local_time_text()));
    let mut unfinished_clip = clip.clone().into_os_string();
    unfinished_clip.push(UNFINISHED_CLIP_SUFFIX);
    let unfinished_clip = PathBuf::from(unfinished_clip);
    let written = mux::write_clip(&unfinished_clip, &streams, &packets).and_then(|()| {
        std::fs::rename(&unfinished_clip, &clip)
            .map_err(|error| format!("failed to name the clip: {error}"))
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&unfinished_clip);
    }
    written.map(|()| clip)
}

impl Desktop {
    pub fn start_replay_buffer(&mut self) {
        let pointer_location = self.pointer.current_location();
        let output = self
            .space
            .output_under(pointer_location)
            .next()
            .or_else(|| self.monitors.first().map(|monitor| &monitor.output))
            .cloned();
        let Some((output, output_size)) =
            output.and_then(|output| Some((output.clone(), self.output_size(&output)?)))
        else {
            tracing::warn!("there is no display for the replay buffer to record");
            return;
        };
        tracing::info!("the replay buffer records {}", output.name());
        self.replay = Some(ReplayBuffer::start(output, output_size));
        self.redraw_requested = true;
    }

    pub fn start_replay_buffer_if_it_was_on(&mut self) {
        if !was_on_file().exists() {
            return;
        }
        // Remembered again once it records, so a crash while starting leaves it off.
        remember_whether_buffer_is_on(false);
        self.start_replay_buffer();
    }

    pub fn toggle_replay_buffer(&mut self) {
        match self.replay.take() {
            Some(_stopped) => {
                remember_whether_buffer_is_on(false);
                tracing::info!("the replay buffer is off");
                notify("Replay buffer off", "The recorded video was discarded.");
            }
            None => {
                self.start_replay_buffer();
                if let Some(replay) = &self.replay {
                    notify(
                        "Replay buffer on",
                        &format!(
                            "Keeping the last {} seconds of {}.",
                            replay.settings.length.as_secs(),
                            replay.output.name()
                        ),
                    );
                }
            }
        }
    }

    pub fn save_replay(&mut self) {
        let Some(replay) = &self.replay else {
            notify("Replay buffer is off", "Turn it on to save replays.");
            return;
        };
        let shared = replay.shared.clone();
        let length = replay.settings.length;
        std::thread::spawn(move || match save_clip(&shared, length) {
            Ok(clip) => {
                tracing::info!("saved a replay to {}", clip.display());
                notify("Replay saved", &clip.to_string_lossy());
                run_saved_hook(&clip);
            }
            Err(save_error) => {
                tracing::warn!("failed to save a replay: {save_error}");
                notify("Replay not saved", &save_error);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_hd_at_sixty_frames_gets_about_eight_megabits() {
        let bits_per_second = default_video_bits_per_second(1920, 1080, 60);
        assert!((7_500_000..8_500_000).contains(&bits_per_second));
    }

    #[test]
    fn default_bitrate_stays_within_its_limits() {
        assert_eq!(
            default_video_bits_per_second(640, 480, 30),
            LOWEST_DEFAULT_BITS_PER_SECOND
        );
        assert_eq!(
            default_video_bits_per_second(7680, 4320, 120),
            HIGHEST_DEFAULT_BITS_PER_SECOND
        );
    }

    #[test]
    fn videos_directory_follows_the_user_directories_file() {
        let home = Path::new("/home/someone");
        let user_directories = "XDG_MUSIC_DIR=\"$HOME/Musique\"\nXDG_VIDEOS_DIR=\"$HOME/Vidéos\"\n";
        assert_eq!(
            videos_directory_named_in(user_directories, home),
            Some(PathBuf::from("/home/someone/Vidéos"))
        );
    }

    #[test]
    fn a_videos_directory_that_is_just_home_is_not_used() {
        let home = Path::new("/home/someone");
        assert_eq!(
            videos_directory_named_in("XDG_VIDEOS_DIR=\"$HOME/\"\n", home),
            None
        );
    }

    const TEST_WIDTH: u32 = 320;
    const TEST_HEIGHT: u32 = 240;
    const TEST_FRAMES_PER_SECOND: u32 = 30;
    const TEST_SECONDS: i64 = 6;
    const MICROSECONDS_PER_SECOND: i64 = 1_000_000;

    fn software_encoder_in_this_ffmpeg() -> Option<String> {
        libav::quieten_library_log();
        ["libx264", "libopenh264"]
            .into_iter()
            .find(|name| libav::CodecContext::for_encoder_named(name).is_ok())
            .map(str::to_string)
    }

    fn atom_position(file: &[u8], name: &[u8; 4]) -> Option<usize> {
        file.windows(name.len()).position(|bytes| bytes == name)
    }

    // Encodes six seconds of moving colour on a made-up clock, then saves the
    // last three as a clip, as the compositor does with real frames.
    #[test]
    fn encoded_frames_become_a_clip_that_starts_on_a_keyframe() {
        let Some(encoder_name) = software_encoder_in_this_ffmpeg() else {
            eprintln!("skipped: this FFmpeg has no software H.264 encoder");
            return;
        };
        let shared = Arc::new(Shared {
            started_at: Instant::now(),
            ring: Mutex::new(PacketRing::new(4 * MICROSECONDS_PER_SECOND)),
            streams: Mutex::new(Vec::new()),
            has_failed: AtomicBool::new(false),
            has_a_keyframe: AtomicBool::new(false),
        });
        let video = VideoEncoder::start(
            VideoSettings {
                width: TEST_WIDTH,
                height: TEST_HEIGHT,
                frames_per_second: TEST_FRAMES_PER_SECOND,
                bits_per_second: 1_000_000,
                preferred_encoder: Some(encoder_name),
                vaapi_device: None,
            },
            shared.clone(),
        );
        let frame_count = TEST_SECONDS * i64::from(TEST_FRAMES_PER_SECOND);
        for frame_number in 0..frame_count {
            let mut rgba_pixels = video.pixel_buffer();
            for (pixel_number, pixel) in rgba_pixels.chunks_exact_mut(BYTES_PER_PIXEL).enumerate() {
                let shade = (pixel_number as i64 + frame_number * 7) as u8;
                pixel.copy_from_slice(&[shade, 255 - shade, frame_number as u8, 255]);
            }
            video.submit_when_there_is_room(CapturedFrame {
                rgba_pixels,
                captured_at_microseconds: frame_number * MICROSECONDS_PER_SECOND
                    / i64::from(TEST_FRAMES_PER_SECOND),
            });
        }
        drop(video);
        let last_frame_time =
            (frame_count - 1) * MICROSECONDS_PER_SECOND / i64::from(TEST_FRAMES_PER_SECOND);
        let deadline = Instant::now() + Duration::from_secs(30);
        while locked(&shared.ring)
            .latest(0)
            .last()
            .map(|packet| packet.presented_at_microseconds)
            != Some(last_frame_time)
        {
            assert!(Instant::now() < deadline, "the encoder never finished");
            std::thread::sleep(Duration::from_millis(10));
        }

        let packets = locked(&shared.ring).latest(3 * MICROSECONDS_PER_SECOND);
        assert!(packets[0].is_keyframe);
        // Keyframes come every 2 s, so a 3 s clip ending at 5.97 s starts at 2 s.
        assert_eq!(
            packets[0].presented_at_microseconds,
            2 * MICROSECONDS_PER_SECOND
        );
        let oldest_kept =
            locked(&shared.ring).latest(60 * MICROSECONDS_PER_SECOND)[0].presented_at_microseconds;
        assert_eq!(
            oldest_kept, 0,
            "4 s are kept, and the keyframe before 1.97 s is at 0 s"
        );

        let clip = std::env::temp_dir().join(format!(
            "champ-de-mars-replay-test-{}.mp4",
            std::process::id()
        ));
        let streams = locked(&shared.streams).clone();
        mux::write_clip(&clip, &streams, &packets).unwrap();
        let file = std::fs::read(&clip).unwrap();
        let _ = std::fs::remove_file(&clip);
        let index = atom_position(&file, b"moov").expect("the clip has an index");
        let media = atom_position(&file, b"mdat").expect("the clip has media");
        assert!(index < media, "the index comes before the media");
    }

    #[test]
    fn notification_text_is_quoted_for_gdbus() {
        assert_eq!(quoted_for_gdbus("it's"), "'it\\'s'");
    }
}
