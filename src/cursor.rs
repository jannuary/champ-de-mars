use std::{collections::HashMap, fs, time::Duration};

use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    input::pointer::CursorIcon,
    utils::{Logical, Point, Size, Transform},
};
use xcursor::{
    CursorTheme as XcursorTheme,
    parser::{Image, parse_xcursor},
};

use crate::wallpaper::{INTERFACE_SCHEMA, read_gnome_setting};

const THEME_ENVIRONMENT_VARIABLE: &str = "XCURSOR_THEME";
const SIZE_ENVIRONMENT_VARIABLE: &str = "XCURSOR_SIZE";
const THEME_SETTING_KEY: &str = "cursor-theme";
const SIZE_SETTING_KEY: &str = "cursor-size";
const THEME_WITHOUT_SETTINGS: &str = "default";
const SIZE_WITHOUT_SETTINGS: u32 = 24;
const BUFFER_SCALE: i32 = 1;

pub struct CursorFrame {
    pub buffer: MemoryRenderBuffer,
    pub hotspot: Point<i32, Logical>,
    pub logical_size: f64,
    duration: Duration,
}

struct CursorAnimation {
    frames: Vec<CursorFrame>,
    total_duration: Duration,
}

pub struct CursorTheme {
    pub name: String,
    pub size: u32,
    theme: XcursorTheme,
    animations: HashMap<(CursorIcon, i32, u32), Option<CursorAnimation>>,
}

impl CursorAnimation {
    fn from_images(images: &[Image], buffer_scale: i32) -> Option<Self> {
        let frames: Vec<CursorFrame> = images
            .iter()
            .map(|image| cursor_frame_from_image(image, buffer_scale))
            .collect();
        let total_duration = frames.iter().map(|frame| frame.duration).sum();
        (!frames.is_empty()).then_some(Self {
            frames,
            total_duration,
        })
    }

    fn frame_at(&self, elapsed: Duration) -> &CursorFrame {
        let mut remaining_milliseconds =
            elapsed.as_millis() % self.total_duration.as_millis().max(1);
        for frame in &self.frames {
            let frame_milliseconds = frame.duration.as_millis();
            if remaining_milliseconds < frame_milliseconds {
                return frame;
            }
            remaining_milliseconds -= frame_milliseconds;
        }
        &self.frames[0]
    }

    fn is_animated(&self) -> bool {
        self.frames.len() > 1
    }
}

fn cursor_frame_from_image(image: &Image, buffer_scale: i32) -> CursorFrame {
    let buffer_size = Size::from((image.width as i32, image.height as i32));
    CursorFrame {
        buffer: MemoryRenderBuffer::from_slice(
            &image.pixels_rgba,
            Fourcc::Abgr8888,
            buffer_size,
            buffer_scale,
            Transform::Normal,
            None,
        ),
        hotspot: (
            image.xhot as i32 / buffer_scale,
            image.yhot as i32 / buffer_scale,
        )
            .into(),
        logical_size: f64::from(image.size) / f64::from(buffer_scale),
        duration: Duration::from_millis(image.delay as u64),
    }
}

fn images_nearest_to_size(images: Vec<Image>, size: u32) -> Vec<Image> {
    let nearest_size = images
        .iter()
        .map(|image| image.size)
        .min_by_key(|image_size| image_size.abs_diff(size));
    images
        .into_iter()
        .filter(|image| Some(image.size) == nearest_size)
        .collect()
}

fn configured_theme_name() -> String {
    std::env::var(THEME_ENVIRONMENT_VARIABLE)
        .ok()
        .or_else(|| read_gnome_setting(INTERFACE_SCHEMA, THEME_SETTING_KEY).ok())
        .unwrap_or_else(|| THEME_WITHOUT_SETTINGS.to_string())
}

fn configured_size() -> u32 {
    std::env::var(SIZE_ENVIRONMENT_VARIABLE)
        .ok()
        .or_else(|| read_gnome_setting(INTERFACE_SCHEMA, SIZE_SETTING_KEY).ok())
        .and_then(|size| size.parse().ok())
        .unwrap_or(SIZE_WITHOUT_SETTINGS)
}

impl CursorTheme {
    pub fn load_from_settings() -> Self {
        let name = configured_theme_name();
        Self {
            theme: XcursorTheme::load(&name),
            name,
            size: configured_size(),
            animations: HashMap::new(),
        }
    }

    fn images_for_icon(
        &self,
        icon: CursorIcon,
        buffer_scale: i32,
        logical_size: u32,
    ) -> Option<Vec<Image>> {
        let icon_path = std::iter::once(icon.name())
            .chain(icon.alt_names().iter().copied())
            .find_map(|name| self.theme.load_icon(name))?;
        let file_content = fs::read(icon_path).ok()?;
        let images = parse_xcursor(&file_content)?;
        Some(images_nearest_to_size(
            images,
            logical_size * buffer_scale.max(BUFFER_SCALE) as u32,
        ))
    }

    fn animation(
        &mut self,
        icon: CursorIcon,
        buffer_scale: i32,
        logical_size: u32,
    ) -> Option<&CursorAnimation> {
        let key = (icon, buffer_scale, logical_size);
        if !self.animations.contains_key(&key) {
            let animation = self
                .images_for_icon(icon, buffer_scale, logical_size)
                .and_then(|images| CursorAnimation::from_images(&images, buffer_scale));
            self.animations.insert(key, animation);
        }
        self.animations.get(&key)?.as_ref()
    }

    pub fn frame(
        &mut self,
        icon: CursorIcon,
        elapsed: Duration,
        buffer_scale: i32,
        logical_size: u32,
    ) -> Option<&CursorFrame> {
        let icon_with_images = match self.animation(icon, buffer_scale, logical_size) {
            Some(_) => icon,
            None => CursorIcon::Default,
        };
        Some(
            self.animation(icon_with_images, buffer_scale, logical_size)?
                .frame_at(elapsed),
        )
    }

    pub fn is_animated(&mut self, icon: CursorIcon) -> bool {
        self.animation(icon, BUFFER_SCALE, self.size)
            .is_some_and(CursorAnimation::is_animated)
    }

    pub fn default_image(&self) -> Option<Image> {
        self.images_for_icon(CursorIcon::Default, BUFFER_SCALE, self.size)?
            .into_iter()
            .next()
    }
}
