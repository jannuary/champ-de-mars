use smithay::{
    backend::renderer::{
        element::{Element, Id, Kind, RenderElement, UnderlyingStorage},
        gles::{
            GlesError, GlesFrame, GlesRenderer, GlesTexProgram, Uniform, UniformName, UniformType,
            UniformValue,
        },
        utils::{CommitCounter, DamageSet, OpaqueRegions},
    },
    utils::{Buffer, Physical, Rectangle, Scale, Transform},
};

const SHADER: &str = include_str!("foreground.frag");
const FOREGROUND_UNIFORM: &str = "foreground";

pub fn compile_foreground(renderer: &mut GlesRenderer) -> Option<GlesTexProgram> {
    let uniforms = [UniformName::new(FOREGROUND_UNIFORM, UniformType::_3f)];
    renderer
        .compile_custom_texture_shader(SHADER, &uniforms)
        .inspect_err(|compile_error| {
            tracing::warn!(
                "panel pieces keep their own colours: the shader failed: {compile_error}"
            )
        })
        .ok()
}

pub struct ForegroundElement<E> {
    inner: E,
    program: GlesTexProgram,
    rgb: [f32; 3],
}

impl<E> ForegroundElement<E> {
    pub fn new(inner: E, program: GlesTexProgram, rgb: [f32; 3]) -> Self {
        Self {
            inner,
            program,
            rgb,
        }
    }
}

impl<E: Element> Element for ForegroundElement<E> {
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
        self.inner.opaque_regions(scale)
    }

    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }

    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl<E: RenderElement<GlesRenderer>> RenderElement<GlesRenderer> for ForegroundElement<E> {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        let [red, green, blue] = self.rgb;
        frame.override_default_tex_program(
            self.program.clone(),
            vec![Uniform::new(
                FOREGROUND_UNIFORM,
                UniformValue::_3f(red, green, blue),
            )],
        );
        let drawn = self.inner.draw(frame, src, dst, damage, opaque_regions);
        frame.clear_tex_program_override();
        drawn
    }

    fn underlying_storage(&self, _renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        None
    }
}
