use std::{
    ffi::c_int,
    ptr,
    sync::{
        Arc,
        mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel},
    },
};

use ffmpeg_sys_next as ffmpeg;

use super::{
    Shared,
    libav::{self, BufferReference, CodecContext, Frame, MICROSECONDS, Packet, c_string, check},
    ring::VIDEO_STREAM,
};

const HARDWARE_ENCODERS: [&str; 2] = ["h264_vaapi", "h264_nvenc"];
const SOFTWARE_ENCODERS: [&str; 2] = ["libx264", "libopenh264"];
const VAAPI_ENCODER: &str = "h264_vaapi";
const KEYFRAME_INTERVAL_MICROSECONDS: i64 = 2_000_000;
const KEYFRAME_INTERVAL_SECONDS: u32 = 2;
const H264_HIGH_PROFILE: c_int = 100;
const NO_B_FRAMES: c_int = 0;
const BYTES_PER_PIXEL: usize = 4;
const FRAME_BUFFER_ALIGNMENT: c_int = 32;
const FRAMES_WAITING_FOR_THE_ENCODER: usize = 2;
const SPARE_PIXEL_BUFFERS: usize = 4;
const FULL_RANGE: c_int = 1;
const LIMITED_RANGE: c_int = 0;
const UNCHANGED_BRIGHTNESS: c_int = 0;
const UNCHANGED_CONTRAST_OR_SATURATION: c_int = 1 << 16;
const NO_FLAGS: c_int = 0;

pub struct VideoSettings {
    pub width: u32,
    pub height: u32,
    pub frames_per_second: u32,
    pub bits_per_second: i64,
    pub preferred_encoder: Option<String>,
    pub vaapi_device: Option<String>,
}

pub struct CapturedFrame {
    pub rgba_pixels: Vec<u8>,
    pub captured_at_microseconds: i64,
}

// The compositor's side of the encoder thread. Frames are dropped rather
// than queued when the encoder falls behind, so rendering never waits for it.
pub struct VideoEncoder {
    frames: SyncSender<CapturedFrame>,
    used_pixel_buffers: Receiver<Vec<u8>>,
    pixel_buffer_length: usize,
}

impl VideoEncoder {
    pub fn start(settings: VideoSettings, shared: Arc<Shared>) -> Self {
        let (frames, frames_to_encode) = sync_channel(FRAMES_WAITING_FOR_THE_ENCODER);
        let (pixel_buffers_done, used_pixel_buffers) = sync_channel(SPARE_PIXEL_BUFFERS);
        let pixel_buffer_length =
            settings.width as usize * settings.height as usize * BYTES_PER_PIXEL;
        std::thread::spawn(move || {
            if let Err(encode_error) =
                encode_frames(&settings, &shared, frames_to_encode, pixel_buffers_done)
            {
                tracing::warn!("the replay buffer stopped recording video: {encode_error}");
                shared.note_failure();
            }
        });
        Self {
            frames,
            used_pixel_buffers,
            pixel_buffer_length,
        }
    }

    pub fn pixel_buffer(&self) -> Vec<u8> {
        match self.used_pixel_buffers.try_recv() {
            Ok(mut buffer) => {
                buffer.resize(self.pixel_buffer_length, 0);
                buffer
            }
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => {
                vec![0; self.pixel_buffer_length]
            }
        }
    }

    // Tests feed frames faster than any screen would, so they wait instead of dropping.
    #[cfg(test)]
    pub fn submit_when_there_is_room(&self, frame: CapturedFrame) {
        self.frames
            .send(frame)
            .expect("the encoder thread is running");
    }

    pub fn submit(&self, frame: CapturedFrame) {
        if let Err(TrySendError::Full(_)) = self.frames.try_send(frame) {
            tracing::debug!("the replay encoder is behind, so a frame was dropped");
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum RateControl {
    Constant,
    EncoderDefault,
}

struct HardwareFrames {
    frames_context: BufferReference,
    uploaded: Frame,
}

struct OpenEncoder {
    name: &'static str,
    context: CodecContext,
    hardware_frames: Option<HardwareFrames>,
    software_format: ffmpeg::AVPixelFormat,
}

fn encoder_candidates(settings: &VideoSettings) -> Vec<&'static str> {
    let every_encoder = HARDWARE_ENCODERS.into_iter().chain(SOFTWARE_ENCODERS);
    match &settings.preferred_encoder {
        Some(preferred) => every_encoder.filter(|name| name == preferred).collect(),
        None => every_encoder.collect(),
    }
}

fn open_first_working_encoder(settings: &VideoSettings) -> Result<OpenEncoder, String> {
    let mut reasons = Vec::new();
    for name in encoder_candidates(settings) {
        // Some VA-API drivers have no constant bitrate mode; their default is still hardware.
        for rate_control in [RateControl::Constant, RateControl::EncoderDefault] {
            match open_encoder(name, settings, rate_control) {
                Ok(encoder) => return Ok(encoder),
                Err(reason) => reasons.push(format!("{name}: {reason}")),
            }
        }
    }
    Err(format!(
        "no H.264 encoder could be opened ({})",
        reasons.join("; ")
    ))
}

fn vaapi_frames(
    settings: &VideoSettings,
    width: c_int,
    height: c_int,
) -> Result<HardwareFrames, String> {
    let device_path = settings.vaapi_device.as_deref().map(c_string);
    let device_path_pointer = device_path
        .as_ref()
        .map_or(ptr::null(), |path| path.as_ptr());
    // SAFETY: every reference made here is owned by a BufferReference, and the
    // frames context is filled in before it is initialised, as libavutil asks.
    unsafe {
        let mut device = BufferReference(ptr::null_mut());
        check(
            ffmpeg::av_hwdevice_ctx_create(
                &mut device.0,
                ffmpeg::AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI,
                device_path_pointer,
                ptr::null_mut(),
                NO_FLAGS,
            ),
            "open the VA-API device",
        )?;
        let frames_context = BufferReference(libav::non_null(
            ffmpeg::av_hwframe_ctx_alloc(device.0),
            "VA-API frames",
        )?);
        let description = (*frames_context.0).data.cast::<ffmpeg::AVHWFramesContext>();
        (*description).format = ffmpeg::AVPixelFormat::AV_PIX_FMT_VAAPI;
        (*description).sw_format = ffmpeg::AVPixelFormat::AV_PIX_FMT_NV12;
        (*description).width = width;
        (*description).height = height;
        check(
            ffmpeg::av_hwframe_ctx_init(frames_context.0),
            "prepare VA-API frames",
        )?;
        Ok(HardwareFrames {
            frames_context,
            uploaded: Frame::new()?,
        })
    }
}

fn open_encoder(
    name: &'static str,
    settings: &VideoSettings,
    rate_control: RateControl,
) -> Result<OpenEncoder, String> {
    let mut context = CodecContext::for_encoder_named(name)?;
    let width = settings.width as c_int;
    let height = settings.height as c_int;
    let uses_planar_chroma = SOFTWARE_ENCODERS.contains(&name);
    let software_format = match uses_planar_chroma {
        true => ffmpeg::AVPixelFormat::AV_PIX_FMT_YUV420P,
        false => ffmpeg::AVPixelFormat::AV_PIX_FMT_NV12,
    };
    let hardware_frames = match name == VAAPI_ENCODER {
        true => Some(vaapi_frames(settings, width, height)?),
        false => None,
    };
    // SAFETY: the context is allocated and not yet open, so its fields may be set.
    unsafe {
        let codec = &mut *context.0;
        codec.width = width;
        codec.height = height;
        codec.time_base = MICROSECONDS;
        codec.framerate = ffmpeg::AVRational {
            num: settings.frames_per_second as c_int,
            den: 1,
        };
        codec.gop_size = (settings.frames_per_second * KEYFRAME_INTERVAL_SECONDS) as c_int;
        codec.max_b_frames = NO_B_FRAMES;
        codec.bit_rate = settings.bits_per_second;
        codec.rc_max_rate = settings.bits_per_second;
        codec.rc_buffer_size = settings.bits_per_second as c_int;
        codec.profile = H264_HIGH_PROFILE;
        codec.colorspace = ffmpeg::AVColorSpace::AVCOL_SPC_BT709;
        codec.color_range = ffmpeg::AVColorRange::AVCOL_RANGE_MPEG;
        codec.flags |= ffmpeg::AV_CODEC_FLAG_GLOBAL_HEADER as c_int;
        codec.pix_fmt = software_format;
        if let Some(hardware_frames) = &hardware_frames {
            codec.pix_fmt = ffmpeg::AVPixelFormat::AV_PIX_FMT_VAAPI;
            codec.hw_frames_ctx = libav::non_null(
                ffmpeg::av_buffer_ref(hardware_frames.frames_context.0),
                "a reference to the VA-API frames",
            )?;
        }
    }
    if rate_control == RateControl::Constant {
        context.set_private_option("rc_mode", "CBR");
        context.set_private_option("rc", "cbr");
    }
    context.set_private_option("preset", "veryfast");
    context.set_private_option("tune", "zerolatency");
    context.set_private_option("forced-idr", "1");
    context.open()?;
    Ok(OpenEncoder {
        name,
        context,
        hardware_frames,
        software_format,
    })
}

struct ColorConverter(*mut ffmpeg::SwsContext);

impl ColorConverter {
    fn new(width: c_int, height: c_int, target: ffmpeg::AVPixelFormat) -> Result<Self, String> {
        // SAFETY: the context is freed on drop, and the coefficient tables are static.
        unsafe {
            let converter = Self(libav::non_null(
                ffmpeg::sws_getContext(
                    width,
                    height,
                    ffmpeg::AVPixelFormat::AV_PIX_FMT_RGBA,
                    width,
                    height,
                    target,
                    ffmpeg::SWS_FAST_BILINEAR,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null(),
                ),
                "a colour converter",
            )?);
            let bt709 = ffmpeg::sws_getCoefficients(ffmpeg::SWS_CS_ITU709);
            ffmpeg::sws_setColorspaceDetails(
                converter.0,
                bt709,
                FULL_RANGE,
                bt709,
                LIMITED_RANGE,
                UNCHANGED_BRIGHTNESS,
                UNCHANGED_CONTRAST_OR_SATURATION,
                UNCHANGED_CONTRAST_OR_SATURATION,
            );
            Ok(converter)
        }
    }
}

impl Drop for ColorConverter {
    fn drop(&mut self) {
        // SAFETY: the context came from sws_getContext and isn't used afterwards.
        unsafe { ffmpeg::sws_freeContext(self.0) };
    }
}

fn new_software_frame(
    width: c_int,
    height: c_int,
    format: ffmpeg::AVPixelFormat,
) -> Result<Frame, String> {
    let frame = Frame::new()?;
    // SAFETY: the frame is freshly allocated, and its buffers are freed with it.
    unsafe {
        (*frame.0).format = format as c_int;
        (*frame.0).width = width;
        (*frame.0).height = height;
        check(
            ffmpeg::av_frame_get_buffer(frame.0, FRAME_BUFFER_ALIGNMENT),
            "allocate a video frame",
        )?;
    }
    Ok(frame)
}

fn encode_frames(
    settings: &VideoSettings,
    shared: &Shared,
    frames_to_encode: Receiver<CapturedFrame>,
    pixel_buffers_done: SyncSender<Vec<u8>>,
) -> Result<(), String> {
    libav::quieten_library_log();
    let mut encoder = open_first_working_encoder(settings)?;
    tracing::info!(
        "the replay buffer records {}x{} video with {} at {} kbit/s",
        settings.width,
        settings.height,
        encoder.name,
        settings.bits_per_second / 1000
    );
    shared.describe_stream(VIDEO_STREAM, encoder.context.stream_parameters()?);

    let width = settings.width as c_int;
    let height = settings.height as c_int;
    let converter = ColorConverter::new(width, height, encoder.software_format)?;
    let converted = new_software_frame(width, height, encoder.software_format)?;
    let mut packet = Packet::new()?;
    let source_row_length = [width * BYTES_PER_PIXEL as c_int];
    let mut last_keyframe_at: Option<i64> = None;

    for captured in frames_to_encode {
        let starts_new_section = last_keyframe_at.is_none_or(|last_keyframe_at| {
            captured.captured_at_microseconds - last_keyframe_at >= KEYFRAME_INTERVAL_MICROSECONDS
        });
        if starts_new_section {
            last_keyframe_at = Some(captured.captured_at_microseconds);
        }
        let picture_type = match starts_new_section {
            true => ffmpeg::AVPictureType::AV_PICTURE_TYPE_I,
            false => ffmpeg::AVPictureType::AV_PICTURE_TYPE_NONE,
        };
        // SAFETY: the pixel buffer holds width x height RGBA pixels, the
        // converted frame was allocated for the same size, and both frames
        // stay alive until the encoder has taken its own reference.
        unsafe {
            check(
                ffmpeg::av_frame_make_writable(converted.0),
                "reuse the video frame",
            )?;
            let source_planes = [captured.rgba_pixels.as_ptr()];
            ffmpeg::sws_scale(
                converter.0,
                source_planes.as_ptr(),
                source_row_length.as_ptr(),
                0,
                height,
                (*converted.0).data.as_ptr(),
                (*converted.0).linesize.as_ptr(),
            );
            (*converted.0).pts = captured.captured_at_microseconds;
            (*converted.0).pict_type = picture_type;
        }
        let _ = pixel_buffers_done.try_send(captured.rgba_pixels);

        let frame_for_encoder = match &encoder.hardware_frames {
            None => &converted,
            Some(hardware_frames) => {
                // SAFETY: the uploaded frame is emptied before it gets a new
                // surface from the pool, then filled from the converted frame.
                unsafe {
                    let uploaded = hardware_frames.uploaded.0;
                    ffmpeg::av_frame_unref(uploaded);
                    check(
                        ffmpeg::av_hwframe_get_buffer(
                            hardware_frames.frames_context.0,
                            uploaded,
                            NO_FLAGS,
                        ),
                        "get a VA-API surface",
                    )?;
                    check(
                        ffmpeg::av_hwframe_transfer_data(uploaded, converted.0, NO_FLAGS),
                        "upload a frame to the GPU",
                    )?;
                    (*uploaded).pts = (*converted.0).pts;
                    (*uploaded).pict_type = picture_type;
                }
                &hardware_frames.uploaded
            }
        };
        encoder.context.encode(
            Some(frame_for_encoder),
            &mut packet,
            VIDEO_STREAM,
            |packet| shared.keep(packet),
        )?;
    }
    Ok(())
}
