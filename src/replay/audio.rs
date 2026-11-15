use std::{
    ffi::c_int,
    io::Read,
    process::{Child, ChildStdout, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use ffmpeg_sys_next as ffmpeg;

use super::{
    Shared,
    libav::{self, CodecContext, Frame, Packet, check},
};
use crate::logind::end_with_the_compositor;

const RECORDER_PROGRAM: &str = "pw-record";
const RAW_OUTPUT_FLAG: &str = "--raw";
const STANDARD_OUTPUT: &str = "-";
const CAPTURE_LATENCY: &str = "20ms";
const DESKTOP_AUDIO_PROPERTIES: &str =
    "{ stream.capture.sink=true node.name=champ-de-mars-replay }";
const MICROPHONE_PROPERTIES: &str = "{ node.name=champ-de-mars-replay-microphone }";
const SAMPLE_RATE: i64 = 48_000;
const CHANNEL_COUNT: usize = 2;
const BYTES_PER_SAMPLE: usize = 2;
const BYTES_PER_SAMPLE_FRAME: usize = CHANNEL_COUNT * BYTES_PER_SAMPLE;
const SAMPLE_FULL_SCALE: f32 = 32_768.0;
const MICROSECONDS_PER_SECOND: i64 = 1_000_000;
// Sound that arrives this much later than its place in the stream means the
// recorder stalled; the stream then jumps ahead instead of drifting from the video.
const TOLERATED_LATENESS_MICROSECONDS: i64 = 100_000;
const AU_MAGIC: [u8; 4] = *b".snd";
const AU_HEADER_FIELD_BYTES: usize = 4;
const NO_RECORDER: u32 = 0;

#[derive(Clone, Copy, PartialEq)]
pub enum AudioSource {
    Desktop,
    Microphone,
}

impl AudioSource {
    fn properties(self) -> &'static str {
        match self {
            Self::Desktop => DESKTOP_AUDIO_PROPERTIES,
            Self::Microphone => MICROPHONE_PROPERTIES,
        }
    }

    fn bits_per_second(self) -> i64 {
        match self {
            Self::Desktop => 160_000,
            Self::Microphone => 128_000,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Desktop => "desktop audio",
            Self::Microphone => "the microphone",
        }
    }
}

// Stops the recorder when dropped, which ends the encoding thread reading from it.
pub struct AudioCapture {
    recorder_process_id: Arc<AtomicU32>,
}

impl AudioCapture {
    pub fn start(source: AudioSource, stream: usize, shared: Arc<Shared>) -> Self {
        let recorder_process_id = Arc::new(AtomicU32::new(NO_RECORDER));
        let process_id_for_thread = recorder_process_id.clone();
        std::thread::spawn(move || {
            if let Err(capture_error) =
                capture_and_encode(source, stream, &shared, &process_id_for_thread)
            {
                tracing::warn!(
                    "the replay buffer isn't recording {}: {capture_error}",
                    source.name()
                );
            }
        });
        Self {
            recorder_process_id,
        }
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        let process_id = self.recorder_process_id.swap(NO_RECORDER, Ordering::SeqCst);
        if process_id != NO_RECORDER {
            // SAFETY: signalling a child process that the thread still waits for.
            unsafe { libc::kill(process_id as libc::pid_t, libc::SIGTERM) };
        }
    }
}

fn recorder_writes_raw_samples_only_when_asked() -> bool {
    Command::new(RECORDER_PROGRAM)
        .arg("--help")
        .output()
        .is_ok_and(|help| String::from_utf8_lossy(&help.stdout).contains(RAW_OUTPUT_FLAG))
}

fn start_recorder(source: AudioSource) -> Result<Child, String> {
    let mut command = Command::new(RECORDER_PROGRAM);
    command
        .args(["--rate", &SAMPLE_RATE.to_string()])
        .args(["--channels", &CHANNEL_COUNT.to_string()])
        .args(["--format", "s16"])
        .args(["--latency", CAPTURE_LATENCY])
        .args(["--properties", source.properties()]);
    if recorder_writes_raw_samples_only_when_asked() {
        command.arg(RAW_OUTPUT_FLAG);
    }
    command
        .arg(STANDARD_OUTPUT)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    end_with_the_compositor(&mut command);
    command
        .spawn()
        .map_err(|spawn_error| format!("failed to start {RECORDER_PROGRAM}: {spawn_error}"))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum SampleOrder {
    LittleEndian,
    BigEndian,
}

// Older pw-record writes bare samples to a pipe; newer ones wrap them in an
// AU file, whose samples are big-endian, unless asked for raw output.
fn skip_container_header(samples: &mut impl Read) -> Result<(SampleOrder, Vec<u8>), String> {
    let read_error = |error: std::io::Error| format!("failed to read from the recorder: {error}");
    let mut start = [0u8; AU_MAGIC.len()];
    samples.read_exact(&mut start).map_err(read_error)?;
    if start != AU_MAGIC {
        return Ok((SampleOrder::LittleEndian, start.to_vec()));
    }
    let mut data_offset = [0u8; AU_HEADER_FIELD_BYTES];
    samples.read_exact(&mut data_offset).map_err(read_error)?;
    let rest_of_header = (u32::from_be_bytes(data_offset) as usize)
        .saturating_sub(AU_MAGIC.len() + AU_HEADER_FIELD_BYTES);
    let mut header = vec![0u8; rest_of_header];
    samples.read_exact(&mut header).map_err(read_error)?;
    Ok((SampleOrder::BigEndian, Vec::new()))
}

fn sample_from_bytes(bytes: [u8; BYTES_PER_SAMPLE], order: SampleOrder) -> f32 {
    let sample = match order {
        SampleOrder::LittleEndian => i16::from_le_bytes(bytes),
        SampleOrder::BigEndian => i16::from_be_bytes(bytes),
    };
    f32::from(sample) / SAMPLE_FULL_SCALE
}

fn open_aac_encoder(source: AudioSource) -> Result<CodecContext, String> {
    let mut context = CodecContext::for_encoder_named("aac")?;
    // SAFETY: the context is allocated and not yet open, so its fields may be set.
    unsafe {
        let codec = &mut *context.0;
        codec.sample_rate = SAMPLE_RATE as c_int;
        codec.sample_fmt = ffmpeg::AVSampleFormat::AV_SAMPLE_FMT_FLTP;
        codec.bit_rate = source.bits_per_second();
        codec.time_base = ffmpeg::AVRational {
            num: 1,
            den: SAMPLE_RATE as c_int,
        };
        codec.flags |= ffmpeg::AV_CODEC_FLAG_GLOBAL_HEADER as c_int;
        ffmpeg::av_channel_layout_default(&mut codec.ch_layout, CHANNEL_COUNT as c_int);
    }
    context.open()?;
    Ok(context)
}

fn new_sample_frame(encoder: &CodecContext) -> Result<Frame, String> {
    let frame = Frame::new()?;
    // SAFETY: the frame is freshly allocated, and the encoder is open, so its
    // frame size and channel layout are final.
    unsafe {
        (*frame.0).format = ffmpeg::AVSampleFormat::AV_SAMPLE_FMT_FLTP as c_int;
        (*frame.0).sample_rate = SAMPLE_RATE as c_int;
        (*frame.0).nb_samples = (*encoder.0).frame_size;
        check(
            ffmpeg::av_channel_layout_copy(&mut (*frame.0).ch_layout, &(*encoder.0).ch_layout),
            "describe the audio channels",
        )?;
        check(
            ffmpeg::av_frame_get_buffer(frame.0, 0),
            "allocate an audio frame",
        )?;
    }
    Ok(frame)
}

// Where a block of samples belongs on the shared clock: straight after the
// previous block, unless it arrived too late for that.
struct StreamPosition {
    samples_written: i64,
    started_at_microseconds: Option<i64>,
}

impl StreamPosition {
    fn of_block_ending(&mut self, now_microseconds: i64, block_samples: i64) -> i64 {
        let block_duration = block_samples * MICROSECONDS_PER_SECOND / SAMPLE_RATE;
        let started_at = *self
            .started_at_microseconds
            .get_or_insert(now_microseconds - block_duration);
        let expected_end = started_at
            + (self.samples_written + block_samples) * MICROSECONDS_PER_SECOND / SAMPLE_RATE;
        let lateness = now_microseconds - expected_end;
        if lateness > TOLERATED_LATENESS_MICROSECONDS {
            self.samples_written += lateness * SAMPLE_RATE / MICROSECONDS_PER_SECOND;
        }
        let position = self.samples_written;
        self.samples_written += block_samples;
        position
    }
}

fn encode_samples(
    mut samples: ChildStdout,
    source: AudioSource,
    stream: usize,
    shared: &Shared,
) -> Result<(), String> {
    libav::quieten_library_log();
    let mut encoder = open_aac_encoder(source)?;
    shared.describe_stream(stream, encoder.stream_parameters()?);
    let frame = new_sample_frame(&encoder)?;
    let mut packet = Packet::new()?;
    // SAFETY: the encoder is open, so its frame size is final.
    let block_samples = unsafe { (*encoder.0).frame_size } as usize;
    let block_length = block_samples * BYTES_PER_SAMPLE_FRAME;

    let (sample_order, mut block) = skip_container_header(&mut samples)?;
    let mut bytes_already_read = block.len();
    block.resize(block_length, 0);
    let mut position = StreamPosition {
        samples_written: 0,
        started_at_microseconds: None,
    };

    while samples.read_exact(&mut block[bytes_already_read..]).is_ok() {
        bytes_already_read = 0;
        let now_microseconds = shared.now_microseconds();
        let block_position = position.of_block_ending(now_microseconds, block_samples as i64);
        let stream_start = position.started_at_microseconds.unwrap_or(now_microseconds);
        // SAFETY: the frame holds one plane of `block_samples` floats per
        // channel, made writable before each block is copied in.
        unsafe {
            check(
                ffmpeg::av_frame_make_writable(frame.0),
                "reuse the audio frame",
            )?;
            for channel in 0..CHANNEL_COUNT {
                let plane = std::slice::from_raw_parts_mut(
                    (*frame.0).data[channel].cast::<f32>(),
                    block_samples,
                );
                for (sample, sample_frame) in plane
                    .iter_mut()
                    .zip(block.chunks_exact(BYTES_PER_SAMPLE_FRAME))
                {
                    let first_byte = channel * BYTES_PER_SAMPLE;
                    *sample = sample_from_bytes(
                        [sample_frame[first_byte], sample_frame[first_byte + 1]],
                        sample_order,
                    );
                }
            }
            (*frame.0).pts = block_position;
        }
        encoder.encode(Some(&frame), &mut packet, stream, |mut packet| {
            packet.presented_at_microseconds += stream_start;
            shared.keep(packet);
        })?;
    }
    Ok(())
}

fn capture_and_encode(
    source: AudioSource,
    stream: usize,
    shared: &Shared,
    recorder_process_id: &AtomicU32,
) -> Result<(), String> {
    let mut recorder = start_recorder(source)?;
    recorder_process_id.store(recorder.id(), Ordering::SeqCst);
    let encoded = match recorder.stdout.take() {
        Some(samples) => encode_samples(samples, source, stream, shared),
        None => Err("the recorder has no output".to_string()),
    };
    let was_stopped_on_purpose =
        recorder_process_id.swap(NO_RECORDER, Ordering::SeqCst) == NO_RECORDER;
    if !was_stopped_on_purpose {
        let _ = recorder.kill();
    }
    let _ = recorder.wait();
    match (encoded, was_stopped_on_purpose) {
        (Ok(()), false) => Err("the recorder stopped".to_string()),
        (Err(encode_error), false) => Err(encode_error),
        (_, true) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOCK_SAMPLES: i64 = 1024;
    const BLOCK_MICROSECONDS: i64 = BLOCK_SAMPLES * MICROSECONDS_PER_SECOND / SAMPLE_RATE;

    #[test]
    fn blocks_that_arrive_on_time_follow_each_other() {
        let mut position = StreamPosition {
            samples_written: 0,
            started_at_microseconds: None,
        };
        let start = 5_000_000;
        assert_eq!(position.of_block_ending(start, BLOCK_SAMPLES), 0);
        assert_eq!(
            position.of_block_ending(start + BLOCK_MICROSECONDS + 3_000, BLOCK_SAMPLES),
            BLOCK_SAMPLES
        );
        assert_eq!(
            position.started_at_microseconds,
            Some(start - BLOCK_MICROSECONDS)
        );
    }

    #[test]
    fn a_stalled_recorder_leaves_a_gap_instead_of_drifting() {
        let mut position = StreamPosition {
            samples_written: 0,
            started_at_microseconds: None,
        };
        let start = 5_000_000;
        position.of_block_ending(start, BLOCK_SAMPLES);
        let half_a_second_late = start + BLOCK_MICROSECONDS + 500_000;
        assert_eq!(
            position.of_block_ending(half_a_second_late, BLOCK_SAMPLES),
            BLOCK_SAMPLES + SAMPLE_RATE / 2
        );
    }

    #[test]
    fn bare_samples_are_little_endian_and_keep_their_first_bytes() {
        let mut samples: &[u8] = &[1, 2, 3, 4, 5, 6];
        let (order, already_read) = skip_container_header(&mut samples).unwrap();
        assert_eq!(order, SampleOrder::LittleEndian);
        assert_eq!(already_read, vec![1, 2, 3, 4]);
        assert_eq!(samples, &[5, 6]);
    }

    #[test]
    fn an_au_header_is_skipped_and_its_samples_are_big_endian() {
        let mut au_file = b".snd".to_vec();
        au_file.extend_from_slice(&28u32.to_be_bytes());
        au_file.extend_from_slice(&[0u8; 20]);
        au_file.extend_from_slice(&[0x40, 0x00]);
        let mut samples: &[u8] = &au_file;
        let (order, already_read) = skip_container_header(&mut samples).unwrap();
        assert_eq!(order, SampleOrder::BigEndian);
        assert!(already_read.is_empty());
        assert_eq!(sample_from_bytes([samples[0], samples[1]], order), 0.5);
    }
}
