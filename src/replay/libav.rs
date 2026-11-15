use std::{
    ffi::{CStr, CString, c_int},
    ptr,
    sync::{Arc, Once},
};

use ffmpeg_sys_next as ffmpeg;

use super::ring::EncodedPacket;

pub const MICROSECONDS: ffmpeg::AVRational = ffmpeg::AVRational {
    num: 1,
    den: 1_000_000,
};
const ERROR_TEXT_CAPACITY: usize = 256;
const NO_FLAGS: c_int = 0;

pub fn quieten_library_log() {
    static QUIETEN: Once = Once::new();
    // SAFETY: setting the log level is a plain global write, done once.
    QUIETEN.call_once(|| unsafe { ffmpeg::av_log_set_level(ffmpeg::AV_LOG_ERROR) });
}

pub fn describe_error(code: c_int) -> String {
    let mut text = [0 as libc::c_char; ERROR_TEXT_CAPACITY];
    // SAFETY: av_strerror writes a terminated string of at most the given capacity.
    unsafe {
        ffmpeg::av_strerror(code, text.as_mut_ptr(), ERROR_TEXT_CAPACITY);
        CStr::from_ptr(text.as_ptr()).to_string_lossy().into_owned()
    }
}

pub fn check(code: c_int, action: &str) -> Result<c_int, String> {
    match code < 0 {
        true => Err(format!("failed to {action}: {}", describe_error(code))),
        false => Ok(code),
    }
}

pub fn non_null<Pointee>(pointer: *mut Pointee, what: &str) -> Result<*mut Pointee, String> {
    match pointer.is_null() {
        true => Err(format!("failed to allocate {what}")),
        false => Ok(pointer),
    }
}

pub fn c_string(text: &str) -> CString {
    CString::new(text).unwrap_or_default()
}

pub struct CodecContext(pub *mut ffmpeg::AVCodecContext);

impl CodecContext {
    pub fn for_encoder_named(name: &str) -> Result<Self, String> {
        // SAFETY: the name is a terminated string, and the context is freed on drop.
        unsafe {
            let codec = ffmpeg::avcodec_find_encoder_by_name(c_string(name).as_ptr());
            if codec.is_null() {
                return Err(format!("this FFmpeg has no {name} encoder"));
            }
            non_null(ffmpeg::avcodec_alloc_context3(codec), "an encoder").map(Self)
        }
    }

    // Unknown options are skipped: each encoder understands its own set.
    pub fn set_private_option(&mut self, name: &str, value: &str) {
        // SAFETY: priv_data is the encoder's option object once the context is allocated.
        unsafe {
            ffmpeg::av_opt_set(
                (*self.0).priv_data,
                c_string(name).as_ptr(),
                c_string(value).as_ptr(),
                NO_FLAGS,
            );
        }
    }

    pub fn open(&mut self) -> Result<(), String> {
        // SAFETY: the context was allocated for its codec, so no codec or options are passed.
        let code = unsafe { ffmpeg::avcodec_open2(self.0, ptr::null(), ptr::null_mut()) };
        check(code, "open the encoder").map(|_| ())
    }

    pub fn stream_parameters(&self) -> Result<StreamParameters, String> {
        // SAFETY: both pointers are valid, and the parameters are freed on drop.
        unsafe {
            let parameters = non_null(ffmpeg::avcodec_parameters_alloc(), "stream parameters")?;
            let stream_parameters = StreamParameters(parameters);
            check(
                ffmpeg::avcodec_parameters_from_context(parameters, self.0),
                "describe the encoded stream",
            )?;
            Ok(stream_parameters)
        }
    }

    // Sends one frame, or the end of the stream for None, and hands over
    // every packet the encoder has ready.
    pub fn encode(
        &mut self,
        frame: Option<&Frame>,
        packet: &mut Packet,
        stream: usize,
        mut take_packet: impl FnMut(EncodedPacket),
    ) -> Result<(), String> {
        let frame_pointer = frame.map_or(ptr::null(), |frame| frame.0.cast_const());
        // SAFETY: the context is open, and the frame and packet outlive these calls.
        unsafe {
            check(
                ffmpeg::avcodec_send_frame(self.0, frame_pointer),
                "send a frame to the encoder",
            )?;
            let time_base = (*self.0).time_base;
            loop {
                let code = ffmpeg::avcodec_receive_packet(self.0, packet.0);
                if code == ffmpeg::AVERROR(libc::EAGAIN) || code == ffmpeg::AVERROR_EOF {
                    return Ok(());
                }
                check(code, "receive an encoded packet")?;
                let encoded = &*packet.0;
                let data = std::slice::from_raw_parts(encoded.data, encoded.size as usize);
                take_packet(EncodedPacket {
                    stream,
                    presented_at_microseconds: ffmpeg::av_rescale_q(
                        encoded.pts,
                        time_base,
                        MICROSECONDS,
                    ),
                    duration_microseconds: ffmpeg::av_rescale_q(
                        encoded.duration,
                        time_base,
                        MICROSECONDS,
                    ),
                    is_keyframe: encoded.flags & ffmpeg::AV_PKT_FLAG_KEY != 0,
                    data: Arc::from(data),
                });
                ffmpeg::av_packet_unref(packet.0);
            }
        }
    }
}

impl Drop for CodecContext {
    fn drop(&mut self) {
        // SAFETY: the context came from avcodec_alloc_context3 and isn't used afterwards.
        unsafe { ffmpeg::avcodec_free_context(&mut self.0) };
    }
}

pub struct Frame(pub *mut ffmpeg::AVFrame);

impl Frame {
    pub fn new() -> Result<Self, String> {
        // SAFETY: plain allocation, freed on drop.
        non_null(unsafe { ffmpeg::av_frame_alloc() }, "a frame").map(Self)
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: the frame came from av_frame_alloc and isn't used afterwards.
        unsafe { ffmpeg::av_frame_free(&mut self.0) };
    }
}

pub struct Packet(pub *mut ffmpeg::AVPacket);

impl Packet {
    pub fn new() -> Result<Self, String> {
        // SAFETY: plain allocation, freed on drop.
        non_null(unsafe { ffmpeg::av_packet_alloc() }, "a packet").map(Self)
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        // SAFETY: the packet came from av_packet_alloc and isn't used afterwards.
        unsafe { ffmpeg::av_packet_free(&mut self.0) };
    }
}

pub struct BufferReference(pub *mut ffmpeg::AVBufferRef);

impl Drop for BufferReference {
    fn drop(&mut self) {
        // SAFETY: the reference is owned here; unref accepts null.
        unsafe { ffmpeg::av_buffer_unref(&mut self.0) };
    }
}

// What a muxer needs to know about a stream: codec, size or sample rate, and
// the headers the encoder produced when it opened.
pub struct StreamParameters(pub *mut ffmpeg::AVCodecParameters);

// SAFETY: the parameters are written once before being shared and only read afterwards.
unsafe impl Send for StreamParameters {}
unsafe impl Sync for StreamParameters {}

impl Drop for StreamParameters {
    fn drop(&mut self) {
        // SAFETY: the parameters came from avcodec_parameters_alloc and aren't used afterwards.
        unsafe { ffmpeg::avcodec_parameters_free(&mut self.0) };
    }
}
