use std::{ffi::c_int, path::Path, ptr, sync::Arc};

use ffmpeg_sys_next as ffmpeg;

use super::{
    libav::{self, MICROSECONDS, Packet, StreamParameters, c_string, check},
    ring::{EncodedPacket, VIDEO_STREAM},
};

const CONTAINER: &str = "mp4";
// Puts the index before the media, so a clip starts playing before it has fully loaded.
const INDEX_AT_THE_FRONT: (&str, &str) = ("movflags", "+faststart");
const VIDEO_TICKS_PER_SECOND: c_int = 90_000;
const UNTAGGED: u32 = 0;
const NO_FLAGS: c_int = 0;

struct OutputFile(*mut ffmpeg::AVFormatContext);

impl Drop for OutputFile {
    fn drop(&mut self) {
        // SAFETY: the context is owned here; closing a file that never opened is a no-op.
        unsafe {
            ffmpeg::avio_closep(&mut (*self.0).pb);
            ffmpeg::avformat_free_context(self.0);
        }
    }
}

struct Options(*mut ffmpeg::AVDictionary);

impl Drop for Options {
    fn drop(&mut self) {
        // SAFETY: the dictionary is owned here; freeing accepts null.
        unsafe { ffmpeg::av_dict_free(&mut self.0) };
    }
}

// Writes the packets of the described streams into an MP4 file, with the
// first packet at time zero. Packets of streams without a description, such
// as audio that never started, are left out.
pub fn write_clip(
    path: &Path,
    streams: &[Option<Arc<StreamParameters>>],
    packets: &[EncodedPacket],
) -> Result<(), String> {
    libav::quieten_library_log();
    let Some(clip_start) = packets
        .iter()
        .map(|packet| packet.presented_at_microseconds)
        .min()
    else {
        return Err("there is nothing in the replay buffer yet".to_string());
    };
    if streams.get(VIDEO_STREAM).is_none_or(Option::is_none) {
        return Err("the video encoder hasn't started".to_string());
    }
    let path_text = c_string(&path.to_string_lossy());

    // SAFETY: every pointer is checked before use, the output file owns the
    // context and its streams, and each packet is unreferenced by the muxer.
    unsafe {
        let mut context = ptr::null_mut();
        check(
            ffmpeg::avformat_alloc_output_context2(
                &mut context,
                ptr::null(),
                c_string(CONTAINER).as_ptr(),
                path_text.as_ptr(),
            ),
            "prepare the clip",
        )?;
        let output = OutputFile(context);

        let mut output_streams: Vec<Option<*mut ffmpeg::AVStream>> = Vec::new();
        for (stream, parameters) in streams.iter().enumerate() {
            let Some(parameters) = parameters else {
                output_streams.push(None);
                continue;
            };
            let output_stream = libav::non_null(
                ffmpeg::avformat_new_stream(output.0, ptr::null()),
                "a stream in the clip",
            )?;
            check(
                ffmpeg::avcodec_parameters_copy((*output_stream).codecpar, parameters.0),
                "describe a stream in the clip",
            )?;
            (*(*output_stream).codecpar).codec_tag = UNTAGGED;
            if stream == VIDEO_STREAM {
                (*output_stream).time_base = ffmpeg::AVRational {
                    num: 1,
                    den: VIDEO_TICKS_PER_SECOND,
                };
            }
            output_streams.push(Some(output_stream));
        }

        check(
            ffmpeg::avio_open(
                &mut (*output.0).pb,
                path_text.as_ptr(),
                ffmpeg::AVIO_FLAG_WRITE,
            ),
            "create the clip file",
        )?;
        let mut options = Options(ptr::null_mut());
        ffmpeg::av_dict_set(
            &mut options.0,
            c_string(INDEX_AT_THE_FRONT.0).as_ptr(),
            c_string(INDEX_AT_THE_FRONT.1).as_ptr(),
            NO_FLAGS,
        );
        check(
            ffmpeg::avformat_write_header(output.0, &mut options.0),
            "start the clip",
        )?;

        let muxed = Packet::new()?;
        for packet in packets {
            let Some(Some(output_stream)) = output_streams.get(packet.stream) else {
                continue;
            };
            check(
                ffmpeg::av_new_packet(muxed.0, packet.data.len() as c_int),
                "allocate a packet",
            )?;
            ptr::copy_nonoverlapping(packet.data.as_ptr(), (*muxed.0).data, packet.data.len());
            let time = packet.presented_at_microseconds - clip_start;
            (*muxed.0).pts = time;
            (*muxed.0).dts = time;
            (*muxed.0).duration = packet.duration_microseconds;
            (*muxed.0).stream_index = (**output_stream).index;
            if packet.is_keyframe {
                (*muxed.0).flags |= ffmpeg::AV_PKT_FLAG_KEY;
            }
            ffmpeg::av_packet_rescale_ts(muxed.0, MICROSECONDS, (**output_stream).time_base);
            check(
                ffmpeg::av_interleaved_write_frame(output.0, muxed.0),
                "write a packet to the clip",
            )?;
        }
        check(ffmpeg::av_write_trailer(output.0), "finish the clip")?;
        check(
            ffmpeg::avio_closep(&mut (*output.0).pb),
            "close the clip file",
        )?;
    }
    Ok(())
}
