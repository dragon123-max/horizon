//! Standalone OpenGL 4.0 renderer for the glow-n2830 fast path.
//!
//! This backend intentionally does not enter `gfx::Gfx` or construct WGPU
//! devices/surfaces. Callers opt in through [`BackendSelection`] before
//! starting the WGPU renderer.

#![allow(unsafe_code)]

use std::sync::Arc;

use glow::HasContext;
use winit::window::Window;

use crate::binary_greedy::BinaryGreedyWorker;
use crate::gl_backend::{
    GlBackend, MegaChunkPool, ShaderProgram, TextureArray, UniformBufferObject,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Glow,
    Wgpu,
}

#[derive(Debug, Clone, Copy)]
pub struct BackendSelection {
    pub backend: Backend,
}

impl BackendSelection {
    pub fn from_environment() -> Self {
        let backend = match std::env::var("HORIZON_BACKEND")
            .ok()
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("wgpu") => Backend::Wgpu,
            Some("glow") | None => Backend::Glow,
            Some(_) => Backend::Glow,
        };
        Self { backend }
    }

    pub fn is_glow(&self) -> bool {
        self.backend == Backend::Glow
    }
}

const TERRAIN_VERTEX: &str = r#"
layout(location = 0) in uint packed0;
layout(location = 1) in uint packed1;
void main() {
    vec3 p = vec3(float(packed0 & 31u),
                  float((packed0 >> 5u) & 31u),
                  float((packed0 >> 10u) & 31u));
    gl_Position = vec4(p / 16.0 - 1.0, 1.0);
}
"#;

const TERRAIN_FRAGMENT: &str = r#"
out vec4 frag_color;
void main() {
    frag_color = vec4(1.0);
}
"#;

#[derive(Debug, Clone, Copy)]
pub enum GlowPass {
    Terrain,
    Fluid,
    Entity,
    SkyCloud,
    Ui2d,
}

impl GlowPass {
    pub fn name(self) -> &'static str {
        match self {
            Self::Terrain => "terrain",
            Self::Fluid => "fluid",
            Self::Entity => "entity",
            Self::SkyCloud => "sky/cloud",
            Self::Ui2d => "ui2d",
        }
    }
}

pub struct GlowEngine {
    backend: GlBackend,
    terrain: ShaderProgram,
    other_passes: Vec<(GlowPass, ShaderProgram)>,
    _vao: glow::NativeVertexArray,
    _mega_chunks: MegaChunkPool,
    _textures: TextureArray,
    _ubo: UniformBufferObject,
    _meshing: BinaryGreedyWorker,
}

impl GlowEngine {
    pub fn from_existing_window(window: &Arc<Window>) -> Result<Self, String> {
        let backend = GlBackend::from_existing_window(window).map_err(|error| error.to_string())?;
        Self::from_backend(backend)
    }

    pub fn create(
        event_loop: &winit::event_loop::ActiveEventLoop,
        window_attributes: winit::window::WindowAttributes,
    ) -> Result<Self, String> {
        let backend =
            GlBackend::create(event_loop, window_attributes).map_err(|error| error.to_string())?;
        Self::from_backend(backend)
    }

    fn from_backend(backend: GlBackend) -> Result<Self, String> {
        backend
            .make_current()
            .map_err(|error| format!("make OpenGL context current: {error}"))?;
        let gl = &backend.gl;
        unsafe {
            gl.enable(glow::DEPTH_TEST);
            gl.enable(glow::CULL_FACE);
            gl.cull_face(glow::BACK);
        }

        let terrain = ShaderProgram::from_sources(gl, TERRAIN_VERTEX, TERRAIN_FRAGMENT)
            .map_err(|error| format!("terrain shader: {error}"))?;
        let other_passes = [
            (GlowPass::Fluid, TERRAIN_VERTEX, TERRAIN_FRAGMENT),
            (GlowPass::Entity, TERRAIN_VERTEX, TERRAIN_FRAGMENT),
            (GlowPass::SkyCloud, TERRAIN_VERTEX, TERRAIN_FRAGMENT),
            (GlowPass::Ui2d, TERRAIN_VERTEX, TERRAIN_FRAGMENT),
        ]
        .into_iter()
        .map(|(pass, vertex, fragment)| {
            ShaderProgram::from_sources(gl, vertex, fragment)
                .map(|program| (pass, program))
                .map_err(|error| format!("{} shader: {error}", pass.name()))
        })
        .collect::<Result<Vec<_>, _>>()?;

        let vao = unsafe {
            gl.create_vertex_array()
                .map_err(|error| error.to_string())?
        };
        let mega_chunks =
            MegaChunkPool::new(gl, 64, 65_536, 98_304).map_err(|error| error.to_string())?;
        let textures = TextureArray::new(gl, 16, 16, 4096, glow::RGBA8 as i32)
            .map_err(|error| error.to_string())?;
        let ubo = UniformBufferObject::new(gl).map_err(|error| error.to_string())?;
        let meshing = BinaryGreedyWorker::spawn().map_err(|error| error.to_string())?;
        Ok(Self {
            backend,
            terrain,
            other_passes,
            _vao: vao,
            _mega_chunks: mega_chunks,
            _textures: textures,
            _ubo: ubo,
            _meshing: meshing,
        })
    }

    pub fn backend(&self) -> &GlBackend {
        &self.backend
    }

    pub fn render_frame(&mut self) -> Result<(), String> {
        self.backend
            .make_current()
            .map_err(|error| format!("make OpenGL context current: {error}"))?;
        unsafe {
            self.backend.gl.clear_color(0.0, 0.0, 0.0, 1.0);
            self.backend
                .gl
                .clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
        }
        self.backend.present().map_err(|error| error.to_string())
    }

    pub fn frame(&mut self) -> Result<(), String> {
        self.render_frame()
    }

    pub fn window(&self) -> &Window {
        &self.backend.window
    }

    pub fn is_glow_default() -> bool {
        BackendSelection::from_environment().is_glow()
    }
}
