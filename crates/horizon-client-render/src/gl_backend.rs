#![allow(unsafe_code)]

use std::ffi::CStr;
use std::ffi::c_void;
use std::mem;

use glow::HasContext;
use glutin::config::ConfigTemplateBuilder;
use glutin::context::{
    ContextApi, ContextAttributesBuilder, GlProfile, NotCurrentGlContext, PossiblyCurrentGlContext,
    Version,
};
use glutin::display::GetGlDisplay;
use glutin::prelude::*;
use glutin::surface::{GlSurface, Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use glutin_winit::{DisplayBuilder, GlWindow};
#[cfg(target_os = "windows")]
use raw_window_handle::HasDisplayHandle;
use raw_window_handle::HasWindowHandle;
use winit::window::Window;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
#[derive(bytemuck::Pod, bytemuck::Zeroable)]
pub struct PackedVertex {
    pub data: [u32; 2],
}

impl PackedVertex {
    pub fn new(
        local_x: u32,
        local_y: u32,
        local_z: u32,
        face: u32,
        uv: (u32, u32),
        texture_index: u32,
        light: u32,
    ) -> Self {
        let word0 = (local_x & 0x1f)
            | ((local_y & 0x1f) << 5)
            | ((local_z & 0x1f) << 10)
            | ((face & 0x7) << 15)
            | ((texture_index & 0x3fff) << 18);
        let word1 = (uv.0 & 0xff)
            | ((uv.1 & 0xff) << 8)
            | ((texture_index & 0xff) << 16)
            | ((light & 0xff) << 24);
        Self {
            data: [word0, word1],
        }
    }

    pub fn with_baked_light(
        local_x: u32,
        local_y: u32,
        local_z: u32,
        face: u32,
        uv: (u32, u32),
        texture_index: u32,
        baked: BakedVertexLight,
    ) -> Self {
        Self::new(
            local_x,
            local_y,
            local_z,
            face,
            uv,
            texture_index,
            baked.pack(),
        )
    }
}

pub fn configure_packed_vertex_attributes(
    gl: &glow::Context,
    vertex_buffer: glow::NativeBuffer,
    word0_location: u32,
    word1_location: u32,
) {
    unsafe {
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vertex_buffer));
        gl.enable_vertex_attrib_array(word0_location);
        gl.enable_vertex_attrib_array(word1_location);
        gl.vertex_attrib_pointer_i32(
            word0_location,
            1,
            glow::UNSIGNED_INT,
            mem::size_of::<PackedVertex>() as i32,
            0,
        );
        gl.vertex_attrib_pointer_i32(
            word1_location,
            1,
            glow::UNSIGNED_INT,
            mem::size_of::<PackedVertex>() as i32,
            mem::size_of::<u32>() as i32,
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BakedVertexLight {
    pub sky: u32,
    pub torch: u32,
    pub ao: u32,
}

impl BakedVertexLight {
    pub fn new(sky: u32, torch: u32, ao: u32) -> Self {
        Self {
            sky: sky & 0xf,
            torch: torch & 0xf,
            ao: ao & 0x3,
        }
    }

    pub fn pack(self) -> u32 {
        ((self.sky >> 1) & 0x7) | (((self.torch >> 1) & 0x7) << 3) | ((self.ao & 0x3) << 6)
    }

    pub fn unpack(packed: u32) -> Self {
        Self::new(
            (packed & 0x7) << 1,
            ((packed >> 3) & 0x7) << 1,
            (packed >> 6) & 0x3,
        )
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PaletteEntry {
    pub texture_index: u16,
    pub material_flags: u16,
    pub light_bias: u8,
}

/// Small CPU palette suitable for state-to-render-data lookup.
/// Entries are POD so a hot palette scan remains cache friendly.
#[derive(Debug, Clone)]
pub struct PaletteTable {
    pub entries: Vec<PaletteEntry>,
}

impl PaletteTable {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: vec![PaletteEntry::default(); capacity],
        }
    }

    pub fn get(&self, block_state: usize) -> PaletteEntry {
        self.entries.get(block_state).copied().unwrap_or_default()
    }

    pub fn set(&mut self, block_state: usize, entry: PaletteEntry) {
        if let Some(slot) = self.entries.get_mut(block_state) {
            *slot = entry;
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CameraUBO {
    pub view_projection: [[f32; 4]; 4],
    pub environment: [f32; 4],
}

#[derive(Debug)]
pub struct UniformBufferObject {
    pub name: glow::NativeBuffer,
}

impl UniformBufferObject {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        let name = unsafe { gl.create_buffer().map_err(|e| e.to_string())? };
        Ok(Self { name })
    }

    pub fn upload(&self, gl: &glow::Context, data: &[u8]) {
        unsafe {
            gl.bind_buffer(glow::UNIFORM_BUFFER, Some(self.name));
            gl.buffer_data_u8_slice(glow::UNIFORM_BUFFER, data, glow::STREAM_DRAW);
        }
    }

    pub fn bind_base(&self, gl: &glow::Context, binding: u32) {
        unsafe { gl.bind_buffer_base(glow::UNIFORM_BUFFER, binding, Some(self.name)) };
    }

    pub fn delete(&self, gl: &glow::Context) {
        unsafe { gl.delete_buffer(self.name) };
    }
}

#[derive(Debug)]
pub struct TextureArray {
    pub name: glow::NativeTexture,
}

impl TextureArray {
    pub fn new(
        gl: &glow::Context,
        width: i32,
        height: i32,
        layers: i32,
        internal_format: i32,
    ) -> Result<Self, String> {
        let name = unsafe { gl.create_texture().map_err(|e| e.to_string())? };
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D_ARRAY, Some(name));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D_ARRAY,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D_ARRAY,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D_ARRAY,
                glow::TEXTURE_WRAP_S,
                glow::REPEAT as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D_ARRAY,
                glow::TEXTURE_WRAP_T,
                glow::REPEAT as i32,
            );
            gl.tex_image_3d(
                glow::TEXTURE_2D_ARRAY,
                0,
                internal_format,
                width,
                height,
                layers,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
        }
        Ok(Self { name })
    }

    pub fn delete(&self, gl: &glow::Context) {
        unsafe { gl.delete_texture(self.name) };
    }
}

#[derive(Debug)]
pub struct ShaderProgram {
    pub name: glow::NativeProgram,
}

impl ShaderProgram {
    pub fn from_sources(
        gl: &glow::Context,
        vertex_source: &str,
        fragment_source: &str,
    ) -> Result<Self, String> {
        let glsl_version = "#version 400 core";
        let vertex_source = format!("{glsl_version}\n{vertex_source}");
        let fragment_source = format!("{glsl_version}\n{fragment_source}");
        unsafe {
            let vertex = gl
                .create_shader(glow::VERTEX_SHADER)
                .map_err(|e| e.to_string())?;
            gl.shader_source(vertex, &vertex_source);
            gl.compile_shader(vertex);
            if !gl.get_shader_compile_status(vertex) {
                let log = gl.get_shader_info_log(vertex);
                gl.delete_shader(vertex);
                return Err(log);
            }

            let fragment = gl
                .create_shader(glow::FRAGMENT_SHADER)
                .map_err(|e| e.to_string())?;
            gl.shader_source(fragment, &fragment_source);
            gl.compile_shader(fragment);
            if !gl.get_shader_compile_status(fragment) {
                let log = gl.get_shader_info_log(fragment);
                gl.delete_shader(vertex);
                gl.delete_shader(fragment);
                return Err(log);
            }

            let program = gl.create_program().map_err(|e| e.to_string())?;
            gl.attach_shader(program, vertex);
            gl.attach_shader(program, fragment);
            gl.link_program(program);
            gl.delete_shader(vertex);
            gl.delete_shader(fragment);
            if !gl.get_program_link_status(program) {
                let log = gl.get_program_info_log(program);
                gl.delete_program(program);
                return Err(log);
            }
            Ok(Self { name: program })
        }
    }

    pub fn bind(&self, gl: &glow::Context) {
        unsafe { gl.use_program(Some(self.name)) };
    }

    pub fn delete(&self, gl: &glow::Context) {
        unsafe { gl.delete_program(self.name) };
    }
}

#[derive(Debug)]
pub struct GlBuffer {
    pub name: glow::NativeBuffer,
}

impl GlBuffer {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        let name = unsafe { gl.create_buffer().map_err(|e| e.to_string())? };
        Ok(Self { name })
    }

    pub fn upload(&self, gl: &glow::Context, target: u32, data: &[u8], usage: u32) {
        unsafe { gl.buffer_data_u8_slice(target, data, usage) };
    }

    pub fn bind(&self, gl: &glow::Context, target: u32) {
        unsafe { gl.bind_buffer(target, Some(self.name)) };
    }

    pub fn delete(&self, gl: &glow::Context) {
        unsafe { gl.delete_buffer(self.name) };
    }
}

#[derive(Debug)]
pub struct GlVertexArray {
    pub name: glow::NativeVertexArray,
}

impl GlVertexArray {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        let name = unsafe { gl.create_vertex_array().map_err(|e| e.to_string())? };
        Ok(Self { name })
    }

    pub fn bind(&self, gl: &glow::Context) {
        unsafe { gl.bind_vertex_array(Some(self.name)) };
    }

    pub fn delete(&self, gl: &glow::Context) {
        unsafe { gl.delete_vertex_array(self.name) };
    }
}

#[derive(Debug)]
pub struct GlTexture2D {
    pub name: glow::NativeTexture,
}

impl GlTexture2D {
    pub fn new(
        gl: &glow::Context,
        width: i32,
        height: i32,
        internal_format: i32,
        pixels: Option<&[u8]>,
    ) -> Result<Self, String> {
        let name = unsafe { gl.create_texture().map_err(|e| e.to_string())? };
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(name));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::NEAREST as i32,
            );
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                internal_format,
                width,
                height,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(pixels),
            );
        }
        Ok(Self { name })
    }

    pub fn set_filter(gl: &glow::Context, texture: glow::NativeTexture, linear: bool) {
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            let filter = if linear { glow::LINEAR } else { glow::NEAREST };
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, filter as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, filter as i32);
        }
    }

    pub fn delete(&self, gl: &glow::Context) {
        unsafe { gl.delete_texture(self.name) };
    }
}

#[derive(Debug)]
pub struct ChunkSlot {
    pub vertices: Vec<PackedVertex>,
    pub indices: Vec<u32>,
    pub vertex_buffer: glow::NativeBuffer,
    pub index_buffer: glow::NativeBuffer,
}

#[derive(Debug)]
pub struct ChunkPool {
    pub slots: Vec<ChunkSlot>,
    pub free: Vec<usize>,
}

impl ChunkPool {
    pub fn new(
        gl: &glow::Context,
        capacity: usize,
        vertices_per_chunk: usize,
    ) -> Result<Self, String> {
        let mut slots = Vec::with_capacity(capacity);
        let mut free = Vec::with_capacity(capacity);
        for slot in 0..capacity {
            let vertex_buffer = unsafe { gl.create_buffer().map_err(|e| e.to_string())? };
            let index_buffer = unsafe { gl.create_buffer().map_err(|e| e.to_string())? };
            slots.push(ChunkSlot {
                vertices: Vec::with_capacity(vertices_per_chunk),
                indices: Vec::with_capacity(vertices_per_chunk * 6 / 4),
                vertex_buffer,
                index_buffer,
            });
            free.push(slot);
        }
        Ok(Self { slots, free })
    }

    pub fn acquire(&mut self) -> Option<usize> {
        self.free.pop()
    }

    pub fn release(&mut self, slot: usize) {
        if slot < self.slots.len() {
            self.slots[slot].vertices.clear();
            self.slots[slot].indices.clear();
            self.free.push(slot);
        }
    }

    pub fn upload(&self, gl: &glow::Context, slot: usize) -> Result<(), String> {
        let slot = self
            .slots
            .get(slot)
            .ok_or_else(|| "chunk slot out of range".to_string())?;
        unsafe {
            let vertex_bytes = mem::size_of_val(slot.vertices.as_slice());
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(slot.vertex_buffer));
            gl.buffer_data_size(glow::ARRAY_BUFFER, vertex_bytes as i32, glow::DYNAMIC_DRAW);
            gl.buffer_sub_data_u8_slice(
                glow::ARRAY_BUFFER,
                0,
                bytemuck::cast_slice(slot.vertices.as_slice()),
            );

            let index_bytes = mem::size_of_val(slot.indices.as_slice());
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(slot.index_buffer));
            gl.buffer_data_size(
                glow::ELEMENT_ARRAY_BUFFER,
                index_bytes as i32,
                glow::DYNAMIC_DRAW,
            );
            gl.buffer_sub_data_u8_slice(
                glow::ELEMENT_ARRAY_BUFFER,
                0,
                bytemuck::cast_slice(slot.indices.as_slice()),
            );
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct MegaChunkSlot {
    pub vertices: Vec<PackedVertex>,
    pub indices: Vec<u32>,
    pub vertex_offset: i32,
    pub index_offset: i32,
}

#[derive(Debug)]
pub struct MegaChunkPool {
    pub slots: Vec<MegaChunkSlot>,
    pub free: Vec<usize>,
    pub mega_vbo: glow::NativeBuffer,
    pub mega_ebo: glow::NativeBuffer,
}

impl MegaChunkPool {
    pub fn new(
        gl: &glow::Context,
        capacity: usize,
        vertices_per_chunk: usize,
        indices_per_chunk: usize,
    ) -> Result<Self, String> {
        let mega_vbo = unsafe { gl.create_buffer().map_err(|e| e.to_string())? };
        let mega_ebo = unsafe { gl.create_buffer().map_err(|e| e.to_string())? };
        let vertex_stride = mem::size_of::<PackedVertex>() as i32;
        let index_stride = mem::size_of::<u32>() as i32;

        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(mega_vbo));
            gl.buffer_data_size(
                glow::ARRAY_BUFFER,
                vertex_stride * vertices_per_chunk as i32 * capacity as i32,
                glow::DYNAMIC_DRAW,
            );
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(mega_ebo));
            gl.buffer_data_size(
                glow::ELEMENT_ARRAY_BUFFER,
                index_stride * indices_per_chunk as i32 * capacity as i32,
                glow::DYNAMIC_DRAW,
            );
        }

        let mut slots = Vec::with_capacity(capacity);
        let mut free = Vec::with_capacity(capacity);
        for slot in 0..capacity {
            slots.push(MegaChunkSlot {
                vertices: Vec::with_capacity(vertices_per_chunk),
                indices: Vec::with_capacity(indices_per_chunk),
                vertex_offset: vertex_stride * vertices_per_chunk as i32 * slot as i32,
                index_offset: index_stride * indices_per_chunk as i32 * slot as i32,
            });
            free.push(slot);
        }
        Ok(Self {
            slots,
            free,
            mega_vbo,
            mega_ebo,
        })
    }

    pub fn acquire(&mut self) -> Option<usize> {
        self.free.pop()
    }

    pub fn release(&mut self, slot: usize) {
        if let Some(chunk) = self.slots.get_mut(slot) {
            chunk.vertices.clear();
            chunk.indices.clear();
            self.free.push(slot);
        }
    }

    pub fn upload(&self, gl: &glow::Context, slot: usize) -> Result<(), String> {
        let slot = self
            .slots
            .get(slot)
            .ok_or_else(|| "mega chunk slot out of range".to_string())?;
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.mega_vbo));
            gl.buffer_sub_data_u8_slice(
                glow::ARRAY_BUFFER,
                slot.vertex_offset,
                bytemuck::cast_slice(slot.vertices.as_slice()),
            );
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.mega_ebo));
            gl.buffer_sub_data_u8_slice(
                glow::ELEMENT_ARRAY_BUFFER,
                slot.index_offset,
                bytemuck::cast_slice(slot.indices.as_slice()),
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ChunkAabb {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

#[derive(Debug, Clone)]
pub struct FrustumPlanes {
    pub planes: [[f32; 4]; 6],
}

impl FrustumPlanes {
    pub fn intersects(&self, bounds: ChunkAabb) -> bool {
        for plane in self.planes {
            let px = if plane[0] >= 0.0 {
                bounds.max[0]
            } else {
                bounds.min[0]
            };
            let py = if plane[1] >= 0.0 {
                bounds.max[1]
            } else {
                bounds.min[1]
            };
            let pz = if plane[2] >= 0.0 {
                bounds.max[2]
            } else {
                bounds.min[2]
            };
            if plane[0] * px + plane[1] * py + plane[2] * pz + plane[3] < 0.0 {
                return false;
            }
        }
        true
    }
}

pub fn cave_enclosed(opaque_neighbors: &[bool; 26]) -> bool {
    opaque_neighbors.iter().all(|opaque| *opaque)
}

#[derive(Debug)]
pub struct ChunkOriginBuffer {
    pub name: glow::NativeBuffer,
}

impl ChunkOriginBuffer {
    pub fn new(gl: &glow::Context, origins: &[[i32; 3]]) -> Result<Self, String> {
        let name = unsafe { gl.create_buffer().map_err(|e| e.to_string())? };
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(name));
            gl.buffer_data_u8_slice(
                glow::ARRAY_BUFFER,
                bytemuck::cast_slice(origins),
                glow::STATIC_DRAW,
            );
        }
        Ok(Self { name })
    }

    pub fn bind_at(&self, gl: &glow::Context, location: u32) {
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.name));
            gl.enable_vertex_attrib_array(location);
            gl.vertex_attrib_pointer_i32(location, 3, glow::INT, 12, 0);
            gl.vertex_attrib_divisor(location, 1);
        }
    }

    pub fn delete(&self, gl: &glow::Context) {
        unsafe { gl.delete_buffer(self.name) };
    }
}

type MultiDrawElementsBaseVertexFn =
    unsafe extern "system" fn(u32, *const i32, u32, *const *const c_void, i32, *const i32);

pub struct GlBackend {
    pub gl: glow::Context,
    pub window: std::sync::Arc<Window>,
    pub surface: Surface<WindowSurface>,
    pub context: glutin::context::PossiblyCurrentContext,
    multi_draw_elements_base_vertex: Option<MultiDrawElementsBaseVertexFn>,
}

unsafe impl Send for GlBackend {}

impl GlBackend {
    pub fn make_current(&self) -> Result<(), glutin::error::Error> {
        self.context.make_current(&self.surface)
    }

    #[cfg(target_os = "windows")]
    pub fn from_existing_window(
        window: &std::sync::Arc<Window>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        use glutin::display::{Display, DisplayApiPreference};

        let raw_display = window.display_handle()?.as_raw();
        let raw_window = window.window_handle()?.as_raw();
        let display =
            unsafe { Display::new(raw_display, DisplayApiPreference::Wgl(Some(raw_window)))? };
        let template = ConfigTemplateBuilder::new()
            .with_alpha_size(8)
            .with_depth_size(24)
            .with_api(glutin::config::Api::OPENGL)
            .compatible_with_native_window(raw_window)
            .build();
        let config = unsafe { display.find_configs(template)? }
            .next()
            .ok_or("no matching OpenGL configuration")?;
        let context_attributes = ContextAttributesBuilder::new()
            .with_context_api(ContextApi::OpenGl(Some(Version::new(4, 0))))
            .with_profile(GlProfile::Core)
            .build(Some(raw_window));
        let not_current = unsafe { display.create_context(&config, &context_attributes)? };
        let surface_attributes =
            window.build_surface_attributes(SurfaceAttributesBuilder::<WindowSurface>::new())?;
        let surface = unsafe { display.create_window_surface(&config, &surface_attributes)? };
        let context = not_current.make_current(&surface)?;
        surface.set_swap_interval(&context, SwapInterval::DontWait)?;

        let loader_display = display.clone();
        let gl = unsafe {
            glow::Context::from_loader_function_cstr(move |symbol| {
                loader_display.get_proc_address(symbol)
            })
        };
        let address = display.get_proc_address(
            CStr::from_bytes_with_nul(b"glMultiDrawElementsBaseVertex\0").expect("C string"),
        );
        let multi_draw_elements_base_vertex = if address.is_null() {
            None
        } else {
            Some(unsafe {
                std::mem::transmute::<*const c_void, MultiDrawElementsBaseVertexFn>(address)
            })
        };
        Ok(Self {
            gl,
            window: window.clone(),
            surface,
            context,
            multi_draw_elements_base_vertex,
        })
    }

    #[cfg(not(target_os = "windows"))]
    pub fn from_existing_window(
        _window: &std::sync::Arc<Window>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Err("GlowEngine existing-window WGL attach is supported only on Windows".into())
    }

    pub fn create(
        event_loop: &winit::event_loop::ActiveEventLoop,
        window_attributes: winit::window::WindowAttributes,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let template = ConfigTemplateBuilder::new()
            .with_alpha_size(8)
            .with_depth_size(24)
            .with_api(glutin::config::Api::OPENGL);
        let (window, config) = DisplayBuilder::new()
            .with_window_attributes(Some(window_attributes))
            .build(event_loop, template, |mut configs| {
                configs.next().expect("no matching OpenGL configuration")
            })?;
        let window = window.ok_or("glutin did not create the window")?;

        let raw_window = window.window_handle()?.as_raw();
        let display = config.display();
        let context_attributes = |version| {
            ContextAttributesBuilder::new()
                .with_context_api(ContextApi::OpenGl(Some(version)))
                .with_profile(GlProfile::Core)
                .build(Some(raw_window))
        };

        let not_current =
            unsafe { display.create_context(&config, &context_attributes(Version::new(4, 0))) };
        let not_current = match not_current {
            Ok(context) => context,
            Err(_) => unsafe {
                display.create_context(&config, &context_attributes(Version::new(3, 3)))?
            },
        };

        let surface_attributes =
            window.build_surface_attributes(SurfaceAttributesBuilder::<WindowSurface>::new())?;
        let surface = unsafe { display.create_window_surface(&config, &surface_attributes)? };
        let context = not_current.make_current(&surface)?;
        surface.set_swap_interval(&context, SwapInterval::DontWait)?;

        let loader_display = display.clone();
        let gl = unsafe {
            glow::Context::from_loader_function_cstr(move |symbol| {
                loader_display.get_proc_address(symbol)
            })
        };
        let address = display.get_proc_address(
            CStr::from_bytes_with_nul(b"glMultiDrawElementsBaseVertex\0").expect("C string"),
        );
        let multi_draw_elements_base_vertex = if address.is_null() {
            None
        } else {
            Some(unsafe {
                std::mem::transmute::<*const c_void, MultiDrawElementsBaseVertexFn>(address)
            })
        };
        Ok(Self {
            gl,
            window: std::sync::Arc::new(window),
            surface,
            context,
            multi_draw_elements_base_vertex,
        })
    }

    pub unsafe fn multi_draw_elements_base_vertex(
        &self,
        counts: &[i32],
        indices: &[*const c_void],
        base_vertices: &[i32],
    ) -> bool {
        let Some(draw) = self.multi_draw_elements_base_vertex else {
            return false;
        };
        if counts.len() != indices.len() || counts.len() != base_vertices.len() || counts.is_empty()
        {
            return false;
        }
        draw(
            glow::TRIANGLES,
            counts.as_ptr(),
            glow::UNSIGNED_INT,
            indices.as_ptr(),
            counts.len() as i32,
            base_vertices.as_ptr(),
        );
        true
    }

    pub fn info(&self) -> (String, String) {
        unsafe {
            (
                self.gl.get_parameter_string(glow::VERSION),
                self.gl.get_parameter_string(glow::RENDERER),
            )
        }
    }

    pub fn present(&self) -> Result<(), glutin::error::Error> {
        self.surface.swap_buffers(&self.context)
    }
}
