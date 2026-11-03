use smithay::{
    backend::renderer::{
        element::{
            Element, Id, Kind, RenderElement, UnderlyingStorage,
            surface::WaylandSurfaceRenderElement,
        },
        gles::{
            GlesError, GlesFrame, GlesRenderer, GlesTexProgram, Uniform, UniformName, UniformType,
            UniformValue,
        },
        utils::{CommitCounter, DamageSet, OpaqueRegions},
    },
    utils::{Buffer, Physical, Rectangle, Scale, Size, Transform},
};

pub const CORNER_RADIUS: f64 = 12.0;
const SHADER: &str = include_str!("rounded_corners.frag");
const UNSCALED: f64 = 1.0;

pub fn compile_rounded_corners(renderer: &mut GlesRenderer) -> Option<GlesTexProgram> {
    let uniforms = [
        UniformName::new("texture_to_pixels", UniformType::_4f),
        UniformName::new("window_rectangle", UniformType::_4f),
        UniformName::new("corner_radius", UniformType::_1f),
    ];
    renderer
        .compile_custom_texture_shader(SHADER, &uniforms)
        .inspect_err(|compile_error| {
            tracing::warn!("windows get square corners: the shader failed: {compile_error}")
        })
        .ok()
}

pub struct Rounding {
    pub program: GlesTexProgram,
    pub window_rectangle: Rectangle<f64, Physical>,
    pub corner_radius: f64,
}

pub struct RoundedElement<E> {
    inner: E,
    rounding: Option<Rounding>,
    texture_size: Size<f64, Buffer>,
}

pub fn texture_size(
    surface: &WaylandSurfaceRenderElement<GlesRenderer>,
) -> Option<Size<f64, Buffer>> {
    if surface.transform() != Transform::Normal {
        return None;
    }
    let view_width = surface.view().src.size.w;
    if view_width <= 0.0 {
        return None;
    }
    let buffer_scale = surface.src().size.w / view_width;
    let logical_size = surface.buffer_size();
    Some(Size::from((
        logical_size.w as f64 * buffer_scale,
        logical_size.h as f64 * buffer_scale,
    )))
}

impl<E: Element> RoundedElement<E> {
    pub fn new(
        inner: E,
        texture_size: Option<Size<f64, Buffer>>,
        rounding: Option<Rounding>,
    ) -> Self {
        Self {
            inner,
            rounding: rounding.filter(|_| texture_size.is_some()),
            texture_size: texture_size.unwrap_or_default(),
        }
    }

    fn corner_squares(
        &self,
        rounding: &Rounding,
        scale: Scale<f64>,
    ) -> [Rectangle<i32, Physical>; 4] {
        let origin = self.inner.geometry(scale).loc;
        let window = rounding.window_rectangle;
        let side = rounding.corner_radius.ceil() as i32 + 1;
        let left = window.loc.x.floor() as i32 - origin.x;
        let top = window.loc.y.floor() as i32 - origin.y;
        let right = (window.loc.x + window.size.w).ceil() as i32 - origin.x - side;
        let bottom = (window.loc.y + window.size.h).ceil() as i32 - origin.y - side;
        [(left, top), (right, top), (left, bottom), (right, bottom)]
            .map(|corner| Rectangle::new(corner.into(), (side, side).into()))
    }
}

impl<E: Element> Element for RoundedElement<E> {
    fn id(&self) -> &Id {
        self.inner.id()
    }

    fn current_commit(&self) -> CommitCounter {
        self.inner.current_commit()
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        self.inner.src()
    }

    fn transform(&self) -> Transform {
        self.inner.transform()
    }

    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.inner.geometry(scale)
    }

    fn damage_since(
        &self,
        scale: Scale<f64>,
        commit: Option<CommitCounter>,
    ) -> DamageSet<i32, Physical> {
        self.inner.damage_since(scale, commit)
    }

    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        let inner_regions = self.inner.opaque_regions(scale);
        let Some(rounding) = &self.rounding else {
            return inner_regions;
        };
        let corners = self.corner_squares(rounding, scale);
        inner_regions
            .into_iter()
            .flat_map(|region| region.subtract_rects(corners))
            .collect()
    }

    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }

    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl<E: RenderElement<GlesRenderer>> RenderElement<GlesRenderer> for RoundedElement<E> {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        let Some(rounding) = &self.rounding else {
            return self.inner.draw(frame, src, dst, damage, opaque_regions);
        };
        if src.size.w <= 0.0 || src.size.h <= 0.0 {
            return self.inner.draw(frame, src, dst, damage, opaque_regions);
        }

        let pixels_per_texel_x = dst.size.w as f64 / src.size.w;
        let pixels_per_texel_y = dst.size.h as f64 / src.size.h;
        let element_source = self.inner.src();
        let texture_to_pixels = UniformValue::_4f(
            (self.texture_size.w * pixels_per_texel_x) as f32,
            (self.texture_size.h * pixels_per_texel_y) as f32,
            (-element_source.loc.x * pixels_per_texel_x) as f32,
            (-element_source.loc.y * pixels_per_texel_y) as f32,
        );
        let origin = self.inner.geometry(Scale::from(UNSCALED)).loc.to_f64();
        let window = rounding.window_rectangle;
        let window_rectangle = UniformValue::_4f(
            (window.loc.x - origin.x) as f32,
            (window.loc.y - origin.y) as f32,
            window.size.w as f32,
            window.size.h as f32,
        );

        frame.override_default_tex_program(
            rounding.program.clone(),
            vec![
                Uniform::new("texture_to_pixels", texture_to_pixels),
                Uniform::new("window_rectangle", window_rectangle),
                Uniform::new("corner_radius", rounding.corner_radius as f32),
            ],
        );
        let drawn = self.inner.draw(frame, src, dst, damage, opaque_regions);
        frame.clear_tex_program_override();
        drawn
    }

    fn underlying_storage(&self, renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        if self.rounding.is_some() {
            return None;
        }
        self.inner.underlying_storage(renderer)
    }
}
