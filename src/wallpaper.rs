use std::{error::Error, ffi::OsStr, os::unix::ffi::OsStrExt, path::PathBuf, process::Command};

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
    utils::{Buffer, Logical, Rectangle, Size, Transform},
};

pub const INTERFACE_SCHEMA: &str = "org.gnome.desktop.interface";
const BACKGROUND_SCHEMA: &str = "org.gnome.desktop.background";
const COLOR_SCHEME_KEY: &str = "color-scheme";
const DARK_COLOR_SCHEME: &str = "prefer-dark";
const LIGHT_PICTURE_KEY: &str = "picture-uri";
const DARK_PICTURE_KEY: &str = "picture-uri-dark";
const FILE_URI_PREFIX: &str = "file://";
const GVARIANT_STRING_QUOTES: [char; 2] = ['\'', '"'];
const BUFFER_SCALE: i32 = 1;
const OUTPUT_ORIGIN: (f64, f64) = (0.0, 0.0);
const FULLY_OPAQUE: f32 = 1.0;

pub struct Wallpaper {
    buffer: MemoryRenderBuffer,
    size: Size<i32, Logical>,
}

impl Wallpaper {
    pub fn load_from_gnome_settings() -> Option<Self> {
        read_gnome_wallpaper()
            .inspect_err(|load_error| tracing::warn!("no wallpaper: {load_error}"))
            .ok()
    }

    pub fn render_element(
        &self,
        renderer: &mut GlesRenderer,
        output_size: Size<i32, Logical>,
    ) -> Result<MemoryRenderBufferRenderElement<GlesRenderer>, GlesError> {
        MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            OUTPUT_ORIGIN,
            &self.buffer,
            Some(FULLY_OPAQUE),
            Some(centered_crop_filling_output(self.size, output_size)),
            Some(output_size),
            Kind::Unspecified,
        )
    }
}

fn read_gnome_wallpaper() -> Result<Wallpaper, Box<dyn Error>> {
    let picture_path = current_picture_path()?;
    let image = image::open(&picture_path)
        .map_err(|decode_error| format!("{}: {decode_error}", picture_path.display()))?
        .into_rgba8();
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
