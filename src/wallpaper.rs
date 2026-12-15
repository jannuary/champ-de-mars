use std::{
    error::Error,
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use percent_encoding::percent_decode_str;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                Kind,
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
            },
            gles::{GlesError, GlesRenderer},
        },
    },
    reexports::calloop::{
        LoopHandle,
        channel::{self, Event as ChannelEvent, Sender},
    },
    utils::{Buffer, Logical, Rectangle, Size, Transform},
};

use crate::{gsettings::send_whenever_schema_changes, state::Desktop};

pub const INTERFACE_SCHEMA: &str = "org.gnome.desktop.interface";
const BACKGROUND_SCHEMA: &str = "org.gnome.desktop.background";
const WATCHED_SCHEMAS: [&str; 2] = [INTERFACE_SCHEMA, BACKGROUND_SCHEMA];
const COLOR_SCHEME_KEY: &str = "color-scheme";
const DARK_COLOR_SCHEME: &str = "prefer-dark";
const LIGHT_PICTURE_KEY: &str = "picture-uri";
const DARK_PICTURE_KEY: &str = "picture-uri-dark";
const FILE_URI_PREFIX: &str = "file://";
const GVARIANT_STRING_QUOTES: [char; 2] = ['\'', '"'];
const BUFFER_SCALE: i32 = 1;
const OUTPUT_ORIGIN: (f64, f64) = (0.0, 0.0);
const WALLPAPER_FADE_DURATION: Duration = Duration::from_millis(500);
const RGBA_BYTES_PER_PIXEL: usize = 4;
const GLYCIN_DECODER: &str = r#"
const Gly = imports.gi.Gly;
const Gio = imports.gi.Gio;
const loader = Gly.Loader.new(Gio.File.new_for_path(ARGV[0]));
loader.set_accepted_memory_formats(Gly.MemoryFormatSelection.R8G8B8A8);
const frame = loader.load().next_frame();
Gio.File.new_for_path(ARGV[1]).replace_contents(
    frame.get_buf_bytes().toArray(), null, false, Gio.FileCreateFlags.REPLACE_DESTINATION, null);
print(frame.get_width(), frame.get_height(), frame.get_stride());
"#;

pub struct Wallpaper {
    buffer: MemoryRenderBuffer,
    size: Size<i32, Logical>,
}

pub struct WallpaperFade {
    previous: Wallpaper,
    started_at: Instant,
}

enum WallpaperEvent {
    PicturePathRead(Option<PathBuf>),
    Loaded {
        picture_path: PathBuf,
        wallpaper: Wallpaper,
    },
}

pub fn watch_wallpaper(loop_handle: &LoopHandle<'static, Desktop>) {
    let (wallpaper_sender, wallpaper_receiver) = channel::channel();
    let loader = wallpaper_sender.clone();
    let inserted = loop_handle.insert_source(wallpaper_receiver, move |event, _, desktop| {
        let ChannelEvent::Msg(event) = event else {
            return;
        };
        match event {
            WallpaperEvent::PicturePathRead(picture_path) => {
                if let Some(picture_path) = picture_path {
                    desktop.start_loading_wallpaper(picture_path, loader.clone());
                }
            }
            WallpaperEvent::Loaded {
                picture_path,
                wallpaper,
            } => desktop.show_wallpaper(picture_path, wallpaper),
        }
    });
    if let Err(insert_error) = inserted {
        tracing::warn!("no wallpaper: {insert_error}");
        return;
    }
    for schema in WATCHED_SCHEMAS {
        let wallpaper_sender = wallpaper_sender.clone();
        std::thread::spawn(move || {
            send_whenever_schema_changes(schema, read_picture_path, wallpaper_sender)
        });
    }
}

fn read_picture_path() -> WallpaperEvent {
    WallpaperEvent::PicturePathRead(current_picture_path().ok())
}

impl Desktop {
    fn start_loading_wallpaper(&mut self, picture_path: PathBuf, loader: Sender<WallpaperEvent>) {
        if self.wallpaper_picture_path.as_ref() == Some(&picture_path) {
            return;
        }
        self.wallpaper_picture_path = Some(picture_path.clone());
        std::thread::spawn(move || match read_wallpaper(&picture_path) {
            Ok(wallpaper) => {
                let _ = loader.send(WallpaperEvent::Loaded {
                    picture_path,
                    wallpaper,
                });
            }
            Err(load_error) => tracing::warn!("no wallpaper: {load_error}"),
        });
    }

    fn show_wallpaper(&mut self, picture_path: PathBuf, wallpaper: Wallpaper) {
        if self.wallpaper_picture_path.as_ref() != Some(&picture_path) {
            return;
        }
        self.wallpaper_fade = self.wallpaper.take().map(WallpaperFade::new);
        self.wallpaper = Some(wallpaper);
        self.redraw_requested = true;
    }
}

impl Wallpaper {
    pub fn render_element(
        &self,
        renderer: &mut GlesRenderer,
        output_size: Size<i32, Logical>,
        alpha: f32,
    ) -> Result<MemoryRenderBufferRenderElement<GlesRenderer>, GlesError> {
        MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            OUTPUT_ORIGIN,
            &self.buffer,
            Some(alpha),
            Some(centered_crop_filling_output(self.size, output_size)),
            Some(output_size),
            Kind::Unspecified,
        )
    }
}

impl WallpaperFade {
    fn new(previous: Wallpaper) -> Self {
        Self {
            previous,
            started_at: Instant::now(),
        }
    }

    pub fn previous(&self) -> &Wallpaper {
        &self.previous
    }

    pub fn is_finished(&self) -> bool {
        self.started_at.elapsed() >= WALLPAPER_FADE_DURATION
    }

    pub fn progress(&self) -> f32 {
        let elapsed_fraction = (self.started_at.elapsed().as_secs_f32()
            / WALLPAPER_FADE_DURATION.as_secs_f32())
        .clamp(0.0, 1.0);
        elapsed_fraction * elapsed_fraction * (3.0 - 2.0 * elapsed_fraction)
    }
}

fn read_wallpaper(picture_path: &Path) -> Result<Wallpaper, Box<dyn Error>> {
    let image = match image::open(picture_path) {
        Ok(image) => image.into_rgba8(),
        Err(decode_error) => decode_with_glycin(picture_path).ok_or_else(|| {
            format!(
                "{}: {decode_error}, and glycin couldn't decode it either",
                picture_path.display()
            )
        })?,
    };
    let buffer_size = Size::<i32, Buffer>::from((image.width() as i32, image.height() as i32));
    let whole_image_is_opaque = vec![Rectangle::from_size(buffer_size)];

    Ok(Wallpaper {
        buffer: MemoryRenderBuffer::from_slice(
            &image,
            Fourcc::Abgr8888,
            buffer_size,
            BUFFER_SCALE,
            Transform::Normal,
            Some(whole_image_is_opaque),
        ),
        size: buffer_size.to_logical(BUFFER_SCALE, Transform::Normal),
    })
}

fn decode_with_glycin(picture_path: &Path) -> Option<image::RgbaImage> {
    let private_directory = crate::logging::runtime_directory();
    let pixels_path = private_directory.join(format!(
        "champ-de-mars-wallpaper-{}.rgba",
        std::process::id()
    ));
    let decoder = Command::new("gjs")
        .args(["-c", GLYCIN_DECODER])
        .arg(picture_path)
        .arg(&pixels_path)
        .output();
    let pixels = std::fs::read(&pixels_path);
    let _ = std::fs::remove_file(&pixels_path);
    let decoder = decoder.ok().filter(|decoder| decoder.status.success())?;
    let mut dimensions = std::str::from_utf8(&decoder.stdout)
        .ok()?
        .split_whitespace()
        .map(str::parse::<usize>);
    let width = dimensions.next()?.ok()?;
    let height = dimensions.next()?.ok()?;
    let stride = dimensions.next()?.ok()?;
    let row_length = width * RGBA_BYTES_PER_PIXEL;
    let pixels = pixels.ok()?;
    let mut rgba = Vec::with_capacity(row_length * height);
    for row in 0..height {
        let row_start = row * stride;
        rgba.extend_from_slice(pixels.get(row_start..row_start + row_length)?);
    }
    image::RgbaImage::from_raw(width as u32, height as u32, rgba)
}

fn current_picture_path() -> Result<PathBuf, Box<dyn Error>> {
    let color_scheme = read_gnome_setting(INTERFACE_SCHEMA, COLOR_SCHEME_KEY)?;
    let picture_key = match color_scheme.as_str() {
        DARK_COLOR_SCHEME => DARK_PICTURE_KEY,
        _ => LIGHT_PICTURE_KEY,
    };
    let picture_uri = read_gnome_setting(BACKGROUND_SCHEMA, picture_key)?;
    let encoded_path = picture_uri
        .strip_prefix(FILE_URI_PREFIX)
        .ok_or_else(|| format!("{picture_key} is not a local file: {picture_uri:?}"))?;
    let decoded_path: Vec<u8> = percent_decode_str(encoded_path).collect();
    Ok(PathBuf::from(OsStr::from_bytes(&decoded_path)))
}

pub fn read_gnome_setting(schema: &str, key: &str) -> Result<String, Box<dyn Error>> {
    let output = Command::new("gsettings")
        .args(["get", schema, key])
        .output()?;
    if !output.status.success() {
        return Err(format!(
            "failed to read {schema} {key}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(without_gvariant_quotes(String::from_utf8(output.stdout)?.trim()).to_string())
}

fn without_gvariant_quotes(value: &str) -> &str {
    GVARIANT_STRING_QUOTES
        .iter()
        .find_map(|quote| value.strip_prefix(*quote)?.strip_suffix(*quote))
        .unwrap_or(value)
}

fn centered_crop_filling_output(
    image_size: Size<i32, Logical>,
    output_size: Size<i32, Logical>,
) -> Rectangle<f64, Logical> {
    let image_size = image_size.to_f64();
    let output_size = output_size.to_f64();
    let zoom = f64::max(output_size.w / image_size.w, output_size.h / image_size.h);
    let visible_size = Size::<f64, Logical>::from((output_size.w / zoom, output_size.h / zoom));
    let visible_origin = (
        (image_size.w - visible_size.w) / 2.0,
        (image_size.h - visible_size.h) / 2.0,
    );
    Rectangle::new(visible_origin.into(), visible_size)
}
