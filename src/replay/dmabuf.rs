use std::{
    ffi::{c_int, c_void},
    fs::File,
    os::fd::AsRawFd,
    ptr,
    sync::mpsc::SyncSender,
};

use ffmpeg_sys_next as ffmpeg;
use smithay::{
    backend::allocator::{
        Allocator, Buffer, Fourcc, Modifier,
        dmabuf::{AsDmabuf, Dmabuf},
        gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
    },
    utils::{Physical, Size},
};

use super::libav::{self, BufferReference, Frame, MICROSECONDS, c_string, check};

pub const DEFAULT_RENDER_NODE: &str = "/dev/dri/renderD128";
pub const DMABUF_FORMAT: Fourcc = Fourcc::Abgr8888;
pub const MOST_DMABUFS_IN_FLIGHT: usize = 6;
const NO_FLAGS: c_int = 0;
const SOURCE_PAD: c_int = 0;

// Hands out the buffers the compositor renders into and the encoder reads
// from, reusing the ones the encoder has finished with.
pub struct DmabufSource {
    allocator: Option<GbmAllocator<File>>,
    allocated: usize,
}

impl DmabufSource {
    pub fn new() -> Self {
        Self {
            allocator: None,
            allocated: 0,
        }
    }

    pub fn next(
        &mut self,
        finished_with: Option<Dmabuf>,
        render_node: &str,
        size: Size<i32, Physical>,
    ) -> Result<Option<Dmabuf>, String> {
        if finished_with.is_some() {
            return Ok(finished_with);
        }
        if self.allocated >= MOST_DMABUFS_IN_FLIGHT {
            return Ok(None);
        }
        let allocator = match &mut self.allocator {
            Some(allocator) => allocator,
            empty => empty.insert(open_allocator(render_node)?),
        };
        let buffer = allocator
            .create_buffer(
                size.w as u32,
                size.h as u32,
                DMABUF_FORMAT,
                &[Modifier::Linear],
            )
            .map_err(|error| format!("failed to allocate a frame buffer: {error}"))?;
        let dmabuf = buffer
            .export()
            .map_err(|error| format!("failed to export a frame buffer: {error}"))?;
        self.allocated += 1;
        Ok(Some(dmabuf))
    }
}

fn open_allocator(render_node: &str) -> Result<GbmAllocator<File>, String> {
    let device = File::options()
        .read(true)
        .write(true)
        .open(render_node)
        .map_err(|error| format!("failed to open {render_node}: {error}"))?;
    let device = GbmDevice::new(device)
        .map_err(|error| format!("failed to open {render_node} for buffers: {error}"))?;
    Ok(GbmAllocator::new(device, GbmBufferFlags::RENDERING))
}

struct ReleasedFrame {
    dmabuf: Dmabuf,
    finished: SyncSender<Dmabuf>,
}

unsafe extern "C" fn release_drm_frame(released: *mut c_void, descriptor: *mut u8) {
    // SAFETY: both pointers came from Box::into_raw in drm_frame, and FFmpeg
    // calls this once, when the last reference to the frame goes away.
    let (released, descriptor) = unsafe {
        (
            Box::from_raw(released.cast::<ReleasedFrame>()),
            Box::from_raw(descriptor.cast::<ffmpeg::AVDRMFrameDescriptor>()),
        )
    };
    drop(descriptor);
    // A full or closed channel only means the buffers aren't being reused any more.
    let _ = released.finished.try_send(released.dmabuf);
}

fn drm_descriptor(dmabuf: &Dmabuf) -> ffmpeg::AVDRMFrameDescriptor {
    let format = dmabuf.format();
    let height = dmabuf.size().h as usize;
    // SAFETY: the descriptor is plain integers, for which all zeroes is valid.
    let mut descriptor: ffmpeg::AVDRMFrameDescriptor = unsafe { std::mem::zeroed() };
    descriptor.nb_objects = dmabuf.num_planes() as c_int;
    descriptor.nb_layers = 1;
    descriptor.layers[0].format = format.code as u32;
    descriptor.layers[0].nb_planes = dmabuf.num_planes() as c_int;
    let planes = dmabuf.handles().zip(dmabuf.offsets()).zip(dmabuf.strides());
    for (index, ((handle, offset), stride)) in planes.enumerate() {
        descriptor.objects[index].fd = handle.as_raw_fd();
        descriptor.objects[index].size = offset as usize + stride as usize * height;
        descriptor.objects[index].format_modifier = u64::from(format.modifier);
        descriptor.layers[0].planes[index].object_index = index as c_int;
        descriptor.layers[0].planes[index].offset = offset as isize;
        descriptor.layers[0].planes[index].pitch = stride as isize;
    }
    descriptor
}

// Turns the compositor's dmabuf into the colour space and surface the
// hardware encoder wants, without the pixels ever reaching the CPU.
pub struct DmabufConverter {
    graph: *mut ffmpeg::AVFilterGraph,
    source: *mut ffmpeg::AVFilterContext,
    sink: *mut ffmpeg::AVFilterContext,
    drm_frames: BufferReference,
    encoder_frames: BufferReference,
    converted: Frame,
    finished: SyncSender<Dmabuf>,
}

// SAFETY: the converter is built and used on the encoder thread only.
unsafe impl Send for DmabufConverter {}

impl DmabufConverter {
    pub fn new(
        render_node: &str,
        source_size: Size<i32, Physical>,
        encoded_size: Size<i32, Physical>,
        finished: SyncSender<Dmabuf>,
    ) -> Result<Self, String> {
        // SAFETY: the graph is freed on drop, which also covers the early returns.
        let graph = libav::non_null(unsafe { ffmpeg::avfilter_graph_alloc() }, "a filter graph")?;
        let mut converter = Self {
            graph,
            source: ptr::null_mut(),
            sink: ptr::null_mut(),
            drm_frames: BufferReference(ptr::null_mut()),
            encoder_frames: BufferReference(ptr::null_mut()),
            converted: Frame::new()?,
            finished,
        };
        converter.open_drm_frames(render_node, source_size)?;
        converter.link_filters(source_size, encoded_size)?;
        Ok(converter)
    }

    pub fn encoder_frames(&self) -> *mut ffmpeg::AVBufferRef {
        self.encoder_frames.0
    }

    fn open_drm_frames(
        &mut self,
        render_node: &str,
        size: Size<i32, Physical>,
    ) -> Result<(), String> {
        let render_node = c_string(render_node);
        // SAFETY: every reference made here is owned by a BufferReference, and the
        // frames context is filled in before it is initialised, as libavutil asks.
        unsafe {
            let mut device = BufferReference(ptr::null_mut());
            check(
                ffmpeg::av_hwdevice_ctx_create(
                    &mut device.0,
                    ffmpeg::AVHWDeviceType::AV_HWDEVICE_TYPE_DRM,
                    render_node.as_ptr(),
                    ptr::null_mut(),
                    NO_FLAGS,
                ),
                "open the DRM device",
            )?;
            self.drm_frames = BufferReference(libav::non_null(
                ffmpeg::av_hwframe_ctx_alloc(device.0),
                "DRM frames",
            )?);
            let description = (*self.drm_frames.0)
                .data
                .cast::<ffmpeg::AVHWFramesContext>();
            (*description).format = ffmpeg::AVPixelFormat::AV_PIX_FMT_DRM_PRIME;
            (*description).sw_format = ffmpeg::AVPixelFormat::AV_PIX_FMT_RGBA;
            (*description).width = size.w;
            (*description).height = size.h;
            check(
                ffmpeg::av_hwframe_ctx_init(self.drm_frames.0),
                "prepare DRM frames",
            )?;
        }
        Ok(())
    }

    fn link_filters(
        &mut self,
        source_size: Size<i32, Physical>,
        encoded_size: Size<i32, Physical>,
    ) -> Result<(), String> {
        let steps = format!(
            "hwmap=derive_device=vaapi,scale_vaapi=w={}:h={}:format=nv12:out_color_matrix=bt709:out_range=tv",
            encoded_size.w, encoded_size.h
        );
        let steps = c_string(&steps);
        // SAFETY: the filter contexts belong to the graph, which outlives every use of
        // them, and the open-ended links are freed once the filters are parsed.
        unsafe {
            self.source = libav::non_null(
                ffmpeg::avfilter_graph_alloc_filter(
                    self.graph,
                    ffmpeg::avfilter_get_by_name(c_string("buffer").as_ptr()),
                    c_string("in").as_ptr(),
                ),
                "the frame source",
            )?;
            let parameters = libav::non_null(
                ffmpeg::av_buffersrc_parameters_alloc(),
                "the frame source parameters",
            )?;
            (*parameters).format = ffmpeg::AVPixelFormat::AV_PIX_FMT_DRM_PRIME as c_int;
            (*parameters).width = source_size.w;
            (*parameters).height = source_size.h;
            (*parameters).time_base = MICROSECONDS;
            (*parameters).hw_frames_ctx = self.drm_frames.0;
            let set = ffmpeg::av_buffersrc_parameters_set(self.source, parameters);
            ffmpeg::av_free(parameters.cast());
            check(set, "describe the frame source")?;
            check(
                ffmpeg::avfilter_init_dict(self.source, ptr::null_mut()),
                "start the frame source",
            )?;
            check(
                ffmpeg::avfilter_graph_create_filter(
                    &mut self.sink,
                    ffmpeg::avfilter_get_by_name(c_string("buffersink").as_ptr()),
                    c_string("out").as_ptr(),
                    ptr::null(),
                    ptr::null_mut(),
                    self.graph,
                ),
                "create the frame sink",
            )?;
            let mut source_end = open_end("in", self.source)?;
            let mut sink_end = open_end("out", self.sink)?;
            let parsed = ffmpeg::avfilter_graph_parse_ptr(
                self.graph,
                steps.as_ptr(),
                &mut sink_end,
                &mut source_end,
                ptr::null_mut(),
            );
            ffmpeg::avfilter_inout_free(&mut sink_end);
            ffmpeg::avfilter_inout_free(&mut source_end);
            check(parsed, "link the colour conversion")?;
            check(
                ffmpeg::avfilter_graph_config(self.graph, ptr::null_mut()),
                "configure the colour conversion",
            )?;
            self.encoder_frames = BufferReference(libav::non_null(
                ffmpeg::av_buffer_ref(ffmpeg::av_buffersink_get_hw_frames_ctx(self.sink)),
                "a reference to the converted frames",
            )?);
        }
        Ok(())
    }

    fn drm_frame(
        &self,
        dmabuf: Dmabuf,
        presented_at_microseconds: i64,
        picture_type: ffmpeg::AVPictureType,
    ) -> Result<Frame, String> {
        let size = dmabuf.size();
        let descriptor = Box::into_raw(Box::new(drm_descriptor(&dmabuf)));
        let released = Box::into_raw(Box::new(ReleasedFrame {
            dmabuf,
            finished: self.finished.clone(),
        }));
        let frame = Frame::new()?;
        // SAFETY: the buffer takes over both boxes and frees them in release_drm_frame,
        // and the frame owns the buffer from here on.
        unsafe {
            let buffer = ffmpeg::av_buffer_create(
                descriptor.cast(),
                size_of::<ffmpeg::AVDRMFrameDescriptor>(),
                Some(release_drm_frame),
                released.cast(),
                NO_FLAGS,
            );
            if buffer.is_null() {
                release_drm_frame(released.cast(), descriptor.cast());
                return Err("failed to allocate a frame reference".to_string());
            }
            let raw = &mut *frame.0;
            raw.buf[0] = buffer;
            raw.data[0] = descriptor.cast();
            raw.format = ffmpeg::AVPixelFormat::AV_PIX_FMT_DRM_PRIME as c_int;
            raw.width = size.w;
            raw.height = size.h;
            raw.pts = presented_at_microseconds;
            raw.pict_type = picture_type;
            raw.hw_frames_ctx = libav::non_null(
                ffmpeg::av_buffer_ref(self.drm_frames.0),
                "a reference to the DRM frames",
            )?;
        }
        Ok(frame)
    }

    // Converts one frame and hands each result to `encode`.
    pub fn convert(
        &self,
        dmabuf: Dmabuf,
        presented_at_microseconds: i64,
        picture_type: ffmpeg::AVPictureType,
        mut encode: impl FnMut(&Frame) -> Result<(), String>,
    ) -> Result<(), String> {
        let frame = self.drm_frame(dmabuf, presented_at_microseconds, picture_type)?;
        // SAFETY: the graph is configured, and the source takes its own reference to the frame.
        unsafe {
            check(
                ffmpeg::av_buffersrc_add_frame_flags(self.source, frame.0, NO_FLAGS),
                "convert a frame",
            )?;
            loop {
                let code = ffmpeg::av_buffersink_get_frame(self.sink, self.converted.0);
                if code == ffmpeg::AVERROR(libc::EAGAIN) || code == ffmpeg::AVERROR_EOF {
                    return Ok(());
                }
                check(code, "receive a converted frame")?;
                let encoded = encode(&self.converted);
                ffmpeg::av_frame_unref(self.converted.0);
                encoded?;
            }
        }
    }
}

impl Drop for DmabufConverter {
    fn drop(&mut self) {
        // SAFETY: the graph came from avfilter_graph_alloc and isn't used afterwards.
        unsafe { ffmpeg::avfilter_graph_free(&mut self.graph) };
    }
}

fn open_end(
    name: &str,
    filter: *mut ffmpeg::AVFilterContext,
) -> Result<*mut ffmpeg::AVFilterInOut, String> {
    // SAFETY: the name is copied into FFmpeg's allocator, which frees it with the link.
    unsafe {
        let end = libav::non_null(ffmpeg::avfilter_inout_alloc(), "a filter link")?;
        (*end).name = ffmpeg::av_strdup(c_string(name).as_ptr());
        (*end).filter_ctx = filter;
        (*end).pad_idx = SOURCE_PAD;
        (*end).next = ptr::null_mut();
        Ok(end)
    }
}
