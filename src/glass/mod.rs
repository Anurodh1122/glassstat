//! The dock app's engine on a strip: `glass.wgsl`, `blur.wgsl`, `frost.rs` and
//! `live.rs` come from the dock app; this file is its `Gpu`, cut down to one pane.
pub mod d3d;
pub mod frost;
pub mod hlsl;
pub mod live;
pub mod snip;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use winit::window::Window;

/// Screen captured around the window, so the lens has something to pull in.
/// Must match the dock app `MARGIN` (the shader uses it).
pub const MARGIN: i32 = 100;
/// Glass inset from the window edge, logical px.
pub const INSET: f32 = 6.0;
const MAX_SLABS: usize = 96;

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Slab {
    rect: [f32; 4],
    style: [f32; 4],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    size: [f32; 2],
    origin: [f32; 2],
    screen: [f32; 2],
    hover: f32,
    count: f32,
    live: f32,
    scale: f32,
    preset: f32,
    pad: f32,
    look: [[f32; 4]; 5],
    slabs: [Slab; MAX_SLABS],
}

/// The dock app `settings::ITEMS` defaults, in the shader's order.
const LOOK: [f32; 20] = [
    1.2, 15.0, 0.1, 0.08, 0.65, 3.0, 0.75, 0.5, 1.15, 0.035, 0.11, 0.86, 0.14, 0.93, 1.0, 0.08,
    0.08, 3.2, 1.0, 0.85,
];

/// The shader's 20 values, then the body preset: 0 off, 1 dock dark, 2 dock light,
/// 3 clear, 4 regular (see `strip_look`).
pub type Look = [f32; 21];

/// The dock's look: the dock app's defaults, with the values its settings file
/// gives the user, read as the dock app `settings.rs` reads them.
/// `windows_light`: the taskbar's theme, which `apple = on` follows as the dock does.
pub fn look(dock_settings: &str, windows_light: bool) -> Look {
    let mut look: Look = [0.0; 21];
    look[..20].copy_from_slice(&LOOK);
    for line in dock_settings.lines() {
        let line = line.split('#').next().unwrap_or("");
        let Some((name, value)) = line.split_once('=') else { continue };
        if name.trim() == "apple" {
            look[20] = match value.trim() {
                "dark" => 1.0,
                "light" => 2.0,
                "on" => if windows_light { 2.0 } else { 1.0 },
                _ => 0.0,
            };
            continue;
        }
        let (at, min, max) = match name.trim() {
            "refract" => (0, 0.0, 1.5),
            "frost" => (3, 0.0, 1.0),
            "tint" => (12, 0.0, 0.5),
            "radius" => (18, 0.4, 1.0),
            _ => continue,
        };
        if let Ok(v) = value.trim().parse::<f32>()
            && v.is_finite()
        {
            look[at] = v.clamp(min, max);
        }
    }
    look
}

/// The look the strip draws: where the dock is dark, the strip has the measured clear
/// glass, or the regular one (`frosted` in the settings file).
pub fn strip_look(preset: f32, frosted: bool) -> f32 {
    match (preset == 1.0, frosted) {
        (false, _) => preset,
        (true, false) => 3.0,
        (true, true) => 4.0,
    }
}

pub struct Gpu {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    sampler: wgpu::Sampler,
    sharp: wgpu::Texture,
    labels: wgpu::Texture,
    frost: frost::Frost,
    bind: wgpu::BindGroup,
    /// Set while dragged: one picture of the whole screen, as the dock does.
    still: Option<wgpu::BindGroup>,
    /// `sharp` changed and the blur has not been redone: the next draw does it,
    /// in the same submit.
    blur_due: bool,
    /// The device is gone (driver update or reset): nothing may be asked of it.
    lost: Arc<AtomicBool>,
}

fn texture(d: &wgpu::Device, format: wgpu::TextureFormat, w: u32, h: u32) -> wgpu::Texture {
    d.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn write(queue: &wgpu::Queue, tex: &wgpu::Texture, pixels: &[u8]) {
    let size = tex.size();
    if pixels.len() != (size.width * size.height * 4) as usize {
        return;
    }
    let layout = wgpu::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(4 * size.width),
        rows_per_image: None,
    };
    queue.write_texture(tex.as_image_copy(), pixels, layout, size);
}

/// The wanted driver was missing and any other was taken.
pub static ANY_DRIVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl Gpu {
    fn find(window: &Arc<Window>) -> Option<(wgpu::Instance, wgpu::Surface<'static>, wgpu::Adapter)> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::VULKAN);
        let instance = wgpu::Instance::new(desc);
        let surface = instance.create_surface(window.clone()).ok()?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .ok()?;
        Some((instance, surface, adapter))
    }

    /// `on_lost` is told why, once, if the device is lost later.
    pub fn new(window: Arc<Window>, on_lost: impl Fn(String) + Send + 'static) -> Option<Self> {
        let size = window.inner_size();
        let (_instance, surface, adapter) = match Self::find(&window) {
            Some(found) => found,
            None if std::env::var_os("VK_LOADER_DRIVERS_SELECT").is_some() => {
                // the chosen make has no Vulkan driver here (DXGI lists it, Vulkan does not):
                // let the loader use any driver rather than leave no glass
                crate::log::write("no Vulkan adapter with the chosen driver: trying any driver");
                unsafe { std::env::remove_var("VK_LOADER_DRIVERS_SELECT") };
                ANY_DRIVER.store(true, std::sync::atomic::Ordering::SeqCst);
                Self::find(&window)?
            }
            None => return None,
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        }))
        .ok()?;
        let lost = Arc::new(AtomicBool::new(false));
        let flag = lost.clone();
        device.set_device_lost_callback(move |reason, message| {
            // dropping the device on exit is not a loss
            if reason != wgpu::DeviceLostReason::Destroyed {
                flag.store(true, Ordering::SeqCst);
                on_lost(message);
            }
        });
        let mut config =
            surface.get_default_config(&adapter, size.width.max(1), size.height.max(1))?;
        config.format = config.format.remove_srgb_suffix();
        config.desired_maximum_frame_latency = 1;
        config.present_mode = wgpu::PresentMode::AutoNoVsync;
        surface.configure(&device, &config);
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::MirrorRepeat,
            address_mode_v: wgpu::AddressMode::MirrorRepeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let shader = device.create_shader_module(wgpu::include_wgsl!("glass.wgsl"));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(config.format.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let (sharp, labels, frost, bind) =
            Self::sized(&device, &pipeline, &uniforms, &sampler, (config.width, config.height));
        Some(Self {
            surface,
            device,
            queue,
            config,
            pipeline,
            uniforms,
            sampler,
            sharp,
            labels,
            frost,
            bind,
            still: None,
            blur_due: false,
            lost,
        })
    }

    fn sized(
        d: &wgpu::Device,
        pipeline: &wgpu::RenderPipeline,
        uniforms: &wgpu::Buffer,
        sampler: &wgpu::Sampler,
        (w, h): (u32, u32),
    ) -> (wgpu::Texture, wgpu::Texture, frost::Frost, wgpu::BindGroup) {
        let m = 2 * MARGIN as u32;
        // screen captures arrive as BGRA
        let sharp = texture(d, wgpu::TextureFormat::Bgra8Unorm, w + m, h + m);
        let labels = texture(d, wgpu::TextureFormat::Rgba8Unorm, w, h);
        let frost = frost::Frost::new(d, &sharp);
        let bind = Self::bind(d, pipeline, uniforms, sampler, [&sharp, &frost.texture, &labels]);
        (sharp, labels, frost, bind)
    }

    fn bind(
        d: &wgpu::Device,
        pipeline: &wgpu::RenderPipeline,
        uniforms: &wgpu::Buffer,
        sampler: &wgpu::Sampler,
        textures: [&wgpu::Texture; 3],
    ) -> wgpu::BindGroup {
        let [a, b, c] = textures.map(|t| t.create_view(&Default::default()));
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                entry(0, uniforms.as_entire_binding()),
                entry(1, wgpu::BindingResource::TextureView(&a)),
                entry(2, wgpu::BindingResource::TextureView(&b)),
                entry(3, wgpu::BindingResource::TextureView(&c)),
                entry(4, wgpu::BindingResource::Sampler(sampler)),
            ],
        })
    }

    /// Draw over this picture of the whole screen until `thaw` (BGRA).
    pub fn freeze(&mut self, bgra: &[u8], w: u32, h: u32) {
        if self.lost() {
            return;
        }
        let sharp = texture(&self.device, wgpu::TextureFormat::Bgra8Unorm, w, h);
        write(&self.queue, &sharp, bgra);
        let frost = frost::Frost::new(&self.device, &sharp);
        let mut enc = self.device.create_command_encoder(&Default::default());
        frost.run(&mut enc);
        self.queue.submit([enc.finish()]);
        let textures = [&sharp, &frost.texture, &self.labels];
        self.still = Some(Self::bind(
            &self.device,
            &self.pipeline,
            &self.uniforms,
            &self.sampler,
            textures,
        ));
    }

    pub fn thaw(&mut self) {
        self.still = None;
    }

    pub fn frozen(&self) -> bool {
        self.still.is_some()
    }

    /// Size of the drawn frame.
    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        (self.config.width, self.config.height) = (w.max(1), h.max(1));
        if self.lost() {
            return;
        }
        self.blur_due = false; // the new textures are empty, as is their blur
        self.surface.configure(&self.device, &self.config);
        if self.lost() {
            return; // lost just now: a bind group made now would panic
        }
        self.still = None;
        (self.sharp, self.labels, self.frost, self.bind) = Self::sized(
            &self.device,
            &self.pipeline,
            &self.uniforms,
            &self.sampler,
            self.size(),
        );
    }

    /// New pixels from behind the window (BGRA, frame size plus `MARGIN`).
    pub fn backdrop(&mut self, bgra: &[u8]) {
        if self.lost() {
            return;
        }
        let _time = crate::log::stage("backdrop upload");
        write(&self.queue, &self.sharp, bgra);
        self.blur_due = true;
    }

    fn lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }

    /// Text, frame sized RGBA.
    pub fn ink(&self, rgba: &[u8]) {
        if self.lost() {
            return;
        }
        let _time = crate::log::stage("text upload");
        write(&self.queue, &self.labels, rgba);
    }

    /// One pane of glass with the text on it. `origin`: window position.
    pub fn globals(&self, origin: [f32; 2], screen: [f32; 2], scale: f32, look: Look) {
        let g = uniforms(self.size(), self.still.is_some(), origin, screen, scale, look);
        self.queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&g));
    }

    fn encode(&self, enc: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations::default(),
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, self.still.as_ref().unwrap_or(&self.bind), &[]);
        pass.draw(0..3, 0..1);
    }

    pub fn draw(&mut self) {
        if self.lost() {
            return;
        }
        let _time = crate::log::stage("draw+present");
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f)
            | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            _ => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
        };
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.blur(&mut enc);
        self.encode(&mut enc, &frame.texture.create_view(&Default::default()));
        self.queue.submit([enc.finish()]);
        self.queue.present(frame);
        // only when measuring: waiting shows how long the GPU itself takes
        if crate::log::timing() {
            let _gpu = crate::log::stage("wait for GPU");
            self.wait();
        }
    }

    fn blur(&mut self, enc: &mut wgpu::CommandEncoder) {
        if std::mem::take(&mut self.blur_due) {
            self.frost.run(enc);
        }
    }

    /// Until the GPU has done all that was handed to it.
    pub fn wait(&self) {
        // bounded: a stalled GPU must not hold the UI thread for good
        let wait = wgpu::PollType::Wait { submission_index: None, timeout: Some(std::time::Duration::from_secs(1)) };
        if self.device.poll(wait).is_err() {
            crate::log::write("wgpu: GPU did not finish within 1 s");
        }
    }

    /// The frame as a BMP: the window is hidden from screenshots.
    pub fn dump(&mut self, path: &std::path::Path) -> Option<()> {
        if self.lost() {
            return None;
        }
        let (w, h) = self.size();
        let row = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.config.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let out = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * h),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.blur(&mut enc);
        self.encode(&mut enc, &target.create_view(&Default::default()));
        let layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(row),
            rows_per_image: None,
        };
        let to = wgpu::TexelCopyBufferInfo { buffer: &out, layout };
        enc.copy_texture_to_buffer(target.as_image_copy(), to, size);
        self.queue.submit([enc.finish()]);
        out.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        let data = out.slice(..).get_mapped_range().ok()?;
        let bgra = matches!(self.config.format, wgpu::TextureFormat::Bgra8Unorm);
        let mut bmp = bmp_header(w, h);
        for y in 0..h {
            let line = &data[(y * row) as usize..][..(w * 4) as usize];
            for p in line.chunks_exact(4) {
                let p = if bgra { [p[0], p[1], p[2], 255] } else { [p[2], p[1], p[0], 255] };
                bmp.extend_from_slice(&p);
            }
        }
        std::fs::write(path, bmp).ok()
    }
}

/// The shader's uniforms for one pane, whichever renderer draws it.
fn uniforms((w, h): (u32, u32), frozen: bool, origin: [f32; 2], screen: [f32; 2], scale: f32, look: Look) -> Globals {
    let (w, h) = (w as f32, h as f32);
    let inset = INSET * scale;
    let mut g = Globals {
        size: [w, h],
        origin,
        screen,
        hover: -1.0,
        count: 1.0,
        // a frozen picture is placed by the window's spot on the screen
        live: if frozen { 0.0 } else { 1.0 },
        scale,
        preset: look[20],
        pad: 0.0,
        look: bytemuck::cast::<[f32; 20], _>(std::array::from_fn(|i| look[i])),
        slabs: [Slab::default(); MAX_SLABS],
    };
    g.slabs[0] = Slab {
        rect: [inset, inset, w - 2.0 * inset, h - 2.0 * inset],
        style: [0.0, 0.0, 1.0, 0.0],
        color: [0.0; 4],
    };
    g
}

/// The glass's renderer: Direct3D 11 (captures stay on the GPU) or wgpu.
pub enum Renderer {
    D3d(d3d::D3d),
    Wgpu(Gpu),
}

macro_rules! both {
    ($self:ident, $g:ident => $e:expr) => {
        match $self {
            Renderer::D3d($g) => $e,
            Renderer::Wgpu($g) => $e,
        }
    };
}

impl Renderer {
    pub fn name(&self) -> &'static str {
        if matches!(self, Renderer::D3d(_)) { "d3d11" } else { "wgpu" }
    }
    /// Captures may be handed over as textures (`backdrop_texture`).
    pub fn takes_textures(&self) -> bool {
        matches!(self, Renderer::D3d(g) if g.takes_textures())
    }
    pub fn freeze(&mut self, bgra: &[u8], w: u32, h: u32) {
        both!(self, g => g.freeze(bgra, w, h))
    }
    pub fn freeze_texture(&mut self, t: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D) -> bool {
        match self {
            Renderer::D3d(g) => g.freeze_texture(t),
            Renderer::Wgpu(_) => false,
        }
    }
    pub fn thaw(&mut self) {
        both!(self, g => g.thaw())
    }
    pub fn frozen(&self) -> bool {
        both!(self, g => g.frozen())
    }
    pub fn size(&self) -> (u32, u32) {
        both!(self, g => g.size())
    }
    pub fn resize(&mut self, w: u32, h: u32) {
        both!(self, g => g.resize(w, h))
    }
    pub fn backdrop(&mut self, bgra: &[u8]) {
        both!(self, g => g.backdrop(bgra))
    }
    pub fn backdrop_texture(&mut self, t: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D) -> bool {
        match self {
            Renderer::D3d(g) => g.backdrop_texture(t),
            Renderer::Wgpu(_) => false,
        }
    }
    pub fn ink(&self, rgba: &[u8]) {
        both!(self, g => g.ink(rgba))
    }
    pub fn globals(&self, origin: [f32; 2], screen: [f32; 2], scale: f32, look: Look) {
        both!(self, g => g.globals(origin, screen, scale, look))
    }
    pub fn draw(&mut self) {
        both!(self, g => g.draw())
    }
    pub fn wait(&mut self) {
        both!(self, g => g.wait())
    }
    pub fn dump(&mut self, path: &std::path::Path) -> Option<()> {
        both!(self, g => g.dump(path))
    }
}

/// Header of a 32-bit top-down BMP.
fn bmp_header(w: u32, h: u32) -> Vec<u8> {
    let mut b = Vec::with_capacity(54 + (w * h * 4) as usize);
    b.extend_from_slice(b"BM");
    for v in [54 + w * h * 4, 0, 54, 40, w, (h as i32).wrapping_neg() as u32] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.extend_from_slice(&[1, 0, 32, 0]);
    b.resize(54, 0);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_look_is_the_docks_own() {
        // no file: the dock app's defaults, with nothing added for the strip
        assert_eq!((&look("", false)[..20], look("", false)[20]), (&LOOK[..], 0.0));
        let l = look("refract = 0.3 # note\nfrost = 0.08\ntint = 9\nradius=abc\nsize = 0.6\n", false);
        assert_eq!((l[0], l[3], l[4], l[12], l[13], l[18]), (0.3, 0.08, 0.65, 0.5, 0.93, 1.0));
    }

    #[test]
    fn the_strip_follows_the_docks_preset() {
        assert_eq!((look("apple = on\n", false)[20], look("apple = on\n", true)[20]), (1.0, 2.0));
        assert_eq!((look("apple = light\n", false)[20], look("apple = dark\n", true)[20]), (2.0, 1.0));
        assert_eq!(look("apple = on # dark\napple = off\n", true)[20], 0.0);
        let shader = include_str!("glass.wgsl");
        assert!(shader.contains("dockLight(p, d.x, d.yz)") && shader.contains("dockDark(p, d.x, d.yz)"));
    }

    #[test]
    fn both_dock_presets_have_the_edge_bleed() {
        assert_eq!(include_str!("glass.wgsl").matches("far / 9.0 - behind").count(), 2);
    }

    #[test]
    fn the_strip_has_the_measured_glass_only_where_the_dock_is_dark() {
        assert_eq!((strip_look(1.0, false), strip_look(1.0, true)), (3.0, 4.0));
        for preset in [0.0, 2.0] {
            assert_eq!((strip_look(preset, true), strip_look(preset, false)), (preset, preset));
        }
    }

    /// The grey the shader draws in the middle of a `w` x `h` pt shape over flat grey.
    fn middle_of(preset: f32, shape: (u32, u32), grey: u8) -> u8 {
        drawn(preset, shape, grey, shape.1 / 2 + 6)
    }

    /// The same down the middle column, at window row `y` (the glass starts at 6).
    fn drawn(preset: f32, (w, h): (u32, u32), grey: u8, y: u32) -> u8 {
        // one at a time: several instances made at once sometimes find no adapter
        static GPU: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = GPU.lock().unwrap_or_else(|e| e.into_inner());
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::VULKAN;
        let adapter = pollster::block_on(
            wgpu::Instance::new(desc).request_adapter(&Default::default()),
        )
        .unwrap();
        let (d, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
        let size = (w + 12, h + 12);
        let shader = d.create_shader_module(wgpu::include_wgsl!("glass.wgsl"));
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let pipeline = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let wall = texture(&d, format, size.0 + 200, size.1 + 200);
        let pixels = [grey, grey, grey, 255].repeat(((size.0 + 200) * (size.1 + 200)) as usize);
        write(&queue, &wall, &pixels);
        let labels = texture(&d, wgpu::TextureFormat::Rgba8Unorm, size.0, size.1);
        let uniforms = d.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut g = Globals {
            size: [size.0 as f32, size.1 as f32],
            origin: [0.0; 2],
            screen: [1920.0, 1080.0],
            hover: -1.0,
            count: 1.0,
            live: 1.0,
            scale: 1.0,
            preset,
            pad: 0.0,
            look: bytemuck::cast(LOOK),
            slabs: [Slab::default(); MAX_SLABS],
        };
        g.slabs[0] = Slab { rect: [6.0, 6.0, w as f32, h as f32], style: [0.0, 0.0, 1.0, 0.0], color: [0.0; 4] };
        queue.write_buffer(&uniforms, 0, bytemuck::bytes_of(&g));
        let sampler = d.create_sampler(&Default::default());
        let bind = Gpu::bind(&d, &pipeline, &uniforms, &sampler, [&wall, &wall, &labels]);
        let target = d.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let row = (size.0 * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let out = d.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * size.1),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = d.create_command_encoder(&Default::default());
        {
            let view = target.create_view(&Default::default());
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations::default(),
                })],
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None };
        enc.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &out, layout },
            target.size(),
        );
        queue.submit([enc.finish()]);
        out.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        d.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = out.slice(..).get_mapped_range().unwrap();
        data[(y * row + size.0 / 2 * 4) as usize]
    }

    /// The reference greys. Needs a GPU.
    #[test]
    fn the_measured_glass_gives_the_reference_greys() {
        let near = |got: u8, want: u8, what: &str| assert!(got.abs_diff(want) <= 2, "{what}: {got}, reference {want}");
        near(middle_of(4.0, (200, 170), 255), 146, "regular, large, on white");
        near(middle_of(4.0, (300, 56), 255), 185, "regular, small, on white");
        near(middle_of(4.0, (300, 56), 0), 32, "regular on black");
        near(middle_of(3.0, (300, 56), 0), 32, "clear on black");
        near(middle_of(3.0, (300, 56), 128), 154, "clear on mid grey");
    }

    /// The rim light is thinner than a pixel below 3x: each pixel takes its
    /// share of it, not one reading, which stepped along the corners.
    #[test]
    fn the_rim_light_is_averaged_over_the_pixel() {
        let rows = [6, 7].map(|y| drawn(3.0, (300, 56), 128, y));
        // one reading a pixel gave 227 on the outer row
        assert!(rows[0].abs_diff(247) <= 3 && rows[1].abs_diff(173) <= 3, "{rows:?}");
    }

    #[test]
    fn uniforms_match_the_shader_layout() {
        assert_eq!(size_of::<Globals>(), 128 + MAX_SLABS * 48);
    }

    #[test]
    fn both_renderers_get_the_same_uniforms() {
        let g = uniforms((300, 100), false, [5.0, 6.0], [1920.0, 1080.0], 2.0, look("", false));
        assert_eq!((g.size, g.origin, g.live, g.count, g.hover), ([300.0, 100.0], [5.0, 6.0], 1.0, 1.0, -1.0));
        // the glass is inset 6 logical px; a frozen picture is placed by the screen
        assert_eq!(g.slabs[0].rect, [12.0, 12.0, 276.0, 76.0]);
        assert_eq!(uniforms((300, 100), true, [0.0; 2], [0.0; 2], 1.0, look("", false)).live, 0.0);
    }

    #[test]
    fn bmp_header_is_54_bytes_top_down() {
        let h = bmp_header(3, 2);
        assert_eq!(h.len(), 54);
        assert_eq!(i32::from_le_bytes(h[22..26].try_into().unwrap()), -2);
    }
}
