//! The game drawn with wgpu: in its own winit window (the pop-out of ADR-0019, decision
//! 7), or off screen and handed to another process as BGRA frames (the embedded view).
//!
//! ```text
//! yapp-play-spike window    [--sprites 2000] [--seconds 10] [--calls] [--display N]
//!                           [--exit-after-first-frame] [--pulley] [--in-front]
//! yapp-play-spike offscreen (--shm FILE | --pipe) [--sprites 2000] [--seconds 10] [--fps 60]
//! ```
//!
//! `--calls` draws with one host call per sprite instead of one list per frame. With
//! `--pipe` the frames go to stdout, so the results go to stderr.

use std::io::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::{Window, WindowId};

use crate::common::{Json, LoadTimes, Sprite, flag, ms_since, number, stats, text};
use crate::engine::{self, Game};
use crate::{chosen_options, now_ns, since_started};

pub const WIDTH: u32 = 1280;
pub const HEIGHT: u32 = 720;
/// The most sprites one frame may draw: the instance buffer's size.
const MAX_SPRITES: usize = 20_000;
/// Frames drawn after the timed run, each read back to learn the GPU's time for a pass.
const GPU_TIMING_FRAMES: usize = 60;

pub enum Target {
    Window,
    Offscreen,
}

pub fn run(entered: u128, target: Target) -> Result<(), String> {
    match target {
        Target::Window => window(entered),
        Target::Offscreen => offscreen(),
    }
}

const SHADER: &str = r"
struct Instance {
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) colour: vec4<f32>,
}
struct Out {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) colour: vec4<f32>,
}
@group(0) @binding(0) var sprite: texture_2d<f32>;
@group(0) @binding(1) var sprite_sampler: sampler;

@vertex
fn vs(@builtin(vertex_index) index: u32, instance: Instance) -> Out {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0));
    let corner = corners[index];
    let at = instance.pos + corner * instance.size;
    var out: Out;
    // The game's stage is 1280 x 720, y down.
    out.clip = vec4<f32>(at.x / 640.0 - 1.0, 1.0 - at.y / 360.0, 0.0, 1.0);
    out.uv = corner;
    out.colour = instance.colour;
    return out;
}

@fragment
fn fs(in: Out) -> @location(0) vec4<f32> {
    return textureSample(sprite, sprite_sampler, in.uv) * in.colour;
}
";

/// The GPU's own time for a render pass, where the adapter can tell.
struct GpuTiming {
    queries: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    readable: wgpu::Buffer,
    period_ns: f32,
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    instances: wgpu::Buffer,
    timing: Option<GpuTiming>,
    adapter: String,
}

impl Gpu {
    fn new(adapter: &wgpu::Adapter, format: wgpu::TextureFormat) -> Result<Gpu, String> {
        let info = adapter.get_info();
        let timestamps = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("play"),
            required_features: if timestamps {
                wgpu::Features::TIMESTAMP_QUERY
            } else {
                wgpu::Features::empty()
            },
            ..Default::default()
        }))
        .map_err(text)?;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sprites"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let (texture_view, sampler) = sprite_texture(&device, &queue);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sprite"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sprite"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sprites"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let attributes = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Unorm8x4];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sprites"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Sprite>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attributes,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sprites"),
            size: (MAX_SPRITES * size_of::<Sprite>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let timing = timestamps.then(|| {
            let buffer = |label, usage| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: 16,
                    usage,
                    mapped_at_creation: false,
                })
            };
            GpuTiming {
                queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                    label: Some("pass"),
                    ty: wgpu::QueryType::Timestamp,
                    count: 2,
                }),
                resolved: buffer(
                    "resolved",
                    wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                ),
                readable: buffer(
                    "readable",
                    wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                ),
                period_ns: queue.get_timestamp_period(),
            }
        });
        Ok(Gpu {
            device,
            queue,
            pipeline,
            bind_group,
            instances,
            timing,
            adapter: format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type),
        })
    }

    /// Draw `sprites` into `view`. With `timed`, the pass writes its start and end times.
    fn draw(
        &self,
        view: &wgpu::TextureView,
        sprites: &[Sprite],
        timed: bool,
    ) -> wgpu::CommandEncoder {
        let sprites = &sprites[..sprites.len().min(MAX_SPRITES)];
        self.queue
            .write_buffer(&self.instances, 0, bytemuck::cast_slice(sprites));
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        let timing = self.timing.as_ref().filter(|_| timed);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sprites"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.05,
                            g: 0.06,
                            b: 0.08,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: timing.map(|t| wgpu::RenderPassTimestampWrites {
                    query_set: &t.queries,
                    beginning_of_pass_write_index: Some(0),
                    end_of_pass_write_index: Some(1),
                }),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_vertex_buffer(0, self.instances.slice(..));
            pass.draw(0..6, 0..sprites.len() as u32);
        }
        if let Some(t) = timing {
            encoder.resolve_query_set(&t.queries, 0..2, &t.resolved, 0);
            encoder.copy_buffer_to_buffer(&t.resolved, 0, &t.readable, 0, 16);
        }
        encoder
    }

    /// The GPU's time for the pass just submitted with `timed`, in milliseconds. Waits
    /// for the GPU to finish it.
    fn pass_ms(&self) -> Option<f64> {
        let timing = self.timing.as_ref()?;
        let bytes = read_back(&self.device, &timing.readable)?;
        let at = |i: usize| u64::from_le_bytes(bytes[i..i + 8].try_into().expect("8 bytes"));
        let ticks = at(8).checked_sub(at(0))?;
        Some(ticks as f64 * f64::from(timing.period_ns) / 1e6)
    }
}

/// The GPU to draw with: the system's choice, or a software one where there is no other
/// (a CI runner).
fn adapter(
    instance: &wgpu::Instance,
    surface: Option<&wgpu::Surface<'_>>,
) -> Result<wgpu::Adapter, String> {
    let request = |force_fallback_adapter| {
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: surface,
            force_fallback_adapter,
            ..Default::default()
        }))
    };
    request(false).or_else(|_| request(true)).map_err(text)
}

/// Map `buffer`, wait for the GPU, and copy its bytes out.
fn read_back(device: &wgpu::Device, buffer: &wgpu::Buffer) -> Option<Vec<u8>> {
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
    let bytes = slice.get_mapped_range().ok()?.to_vec();
    buffer.unmap();
    Some(bytes)
}

/// A 32 x 32 white disc with a soft edge: every sprite samples and blends it.
fn sprite_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> (wgpu::TextureView, wgpu::Sampler) {
    const SIZE: u32 = 32;
    let mut pixels = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (dx, dy) = (x as f32 - 15.5, y as f32 - 15.5);
            let alpha = ((15.5 - (dx * dx + dy * dy).sqrt()) / 1.5).clamp(0.0, 1.0);
            pixels.extend([255, 255, 255, (alpha * 255.0) as u8]);
        }
    }
    let extent = wgpu::Extent3d {
        width: SIZE,
        height: SIZE,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sprite"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        texture.as_image_copy(),
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(SIZE * 4),
            rows_per_image: None,
        },
        extent,
    );
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("sprite"),
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    (
        texture.create_view(&wgpu::TextureViewDescriptor::default()),
        sampler,
    )
}

/// What a run measured, frame by frame.
#[derive(Default)]
struct Frames {
    /// Milliseconds between one frame handed over and the next.
    intervals_ms: Vec<f64>,
    /// The game's own `frame` call, in microseconds.
    guest_us: Vec<f64>,
    /// Everything this process did for a frame on the CPU, in microseconds: the game,
    /// then encoding, submitting and presenting, without the wait for the display.
    cpu_us: Vec<f64>,
    gpu_pass_ms: Vec<f64>,
    skipped: u64,
}

impl Frames {
    fn report(&self, line: Json, seconds: f64) -> Json {
        let line = line
            .int("frames", self.cpu_us.len() as u64)
            .num("frames_per_second", self.cpu_us.len() as f64 / seconds)
            .int("frames_skipped", self.skipped)
            .stats("interval_ms", &stats(&self.intervals_ms))
            .stats("guest_us", &stats(&self.guest_us))
            .stats("cpu_us", &stats(&self.cpu_us));
        if self.gpu_pass_ms.is_empty() {
            line.str("gpu_pass_ms", "the adapter has no timestamp queries")
        } else {
            line.stats("gpu_pass_ms", &stats(&self.gpu_pass_ms))
        }
    }
}

// ---------------------------------------------------------------------------------------
// The pop-out window.

struct Settings {
    entered: u128,
    sprites: u32,
    mode: u32,
    seconds: f64,
    display: Option<usize>,
    exit_after_first_frame: bool,
}

struct Running {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    gpu: Gpu,
    game: Game,
    frames: Frames,
    first_frame: Option<Instant>,
    last_frame: Instant,
    refresh_millihertz: Option<u32>,
}

struct App {
    settings: Settings,
    running: Option<Running>,
    outcome: Result<(), String>,
}

fn window(entered: u128) -> Result<(), String> {
    let settings = Settings {
        entered,
        sprites: number("--sprites", 2_000),
        mode: if flag("--calls") { 0 } else { 1 },
        seconds: number("--seconds", 10.0),
        display: crate::common::arg("--display").and_then(|d| d.parse().ok()),
        exit_after_first_frame: flag("--exit-after-first-frame"),
    };
    let event_loop = EventLoop::new().map_err(text)?;
    let mut app = App {
        settings,
        running: None,
        outcome: Ok(()),
    };
    event_loop.run_app(&mut app).map_err(text)?;
    app.outcome
}

impl App {
    fn start(&mut self, event_loop: &ActiveEventLoop) -> Result<Running, String> {
        let settings = &self.settings;
        let options = chosen_options();
        let begun = Instant::now();
        let (mut game, load) = Game::load(&options)?;
        game.init(settings.sprites)?;
        let game_ready_ms = ms_since(begun);

        let mut attributes = Window::default_attributes()
            .with_title("YAPP Play spike")
            .with_inner_size(PhysicalSize::new(WIDTH, HEIGHT))
            // A measurement, not something to type into: never take the keyboard.
            .with_active(false)
            // Behind everyone's windows unless asked. macOS doesn't draw a covered
            // window, so a run that counts needs `--in-front` (it floats, still without
            // the keyboard); `frames_skipped` says how often there was nothing to draw to.
            .with_window_level(if flag("--in-front") {
                winit::window::WindowLevel::AlwaysOnTop
            } else {
                winit::window::WindowLevel::AlwaysOnBottom
            });
        let monitor = settings
            .display
            .and_then(|n| event_loop.available_monitors().nth(n));
        if let Some(monitor) = &monitor {
            let at = monitor.position();
            attributes = attributes.with_position(PhysicalPosition::new(at.x + 80, at.y + 80));
        }
        let window = Arc::new(event_loop.create_window(attributes).map_err(text)?);
        let window_ms = ms_since(begun);

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(event_loop.owned_display_handle()),
        ));
        let surface = instance.create_surface(window.clone()).map_err(text)?;
        let adapter = adapter(&instance, Some(&surface))?;
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("the adapter can't draw to this window")?;
        config.present_mode = wgpu::PresentMode::AutoVsync;
        let gpu = Gpu::new(&adapter, config.format)?;
        surface.configure(&gpu.device, &config);
        let gpu_ms = ms_since(begun);

        let refresh_millihertz = window
            .current_monitor()
            .or(monitor)
            .and_then(|monitor| monitor.refresh_rate_millihertz());
        let line = Json::new("window-start")
            .str("config", &options.name(engine::ENGINE))
            .str("adapter", &gpu.adapter)
            .int("width", size.width.into())
            .int("height", size.height.into());
        start_times(line, &load)
            .num("game_ready_ms", game_ready_ms)
            .num("window_ms", window_ms)
            .num("gpu_ms", gpu_ms)
            .print();
        window.request_redraw();
        Ok(Running {
            window,
            surface,
            config,
            gpu,
            game,
            frames: Frames::default(),
            first_frame: None,
            last_frame: Instant::now(),
            refresh_millihertz,
        })
    }

    /// One frame. `Ok(true)` once the run is over.
    fn frame(&mut self) -> Result<bool, String> {
        let settings = &self.settings;
        let Some(run) = self.running.as_mut() else {
            return Ok(false);
        };
        let timed_run_over = run
            .first_frame
            .is_some_and(|first| first.elapsed().as_secs_f64() >= settings.seconds);
        let begun = Instant::now();
        run.game.frame(1.0 / 60.0, settings.mode)?;
        let guest_us = ms_since(begun) * 1000.0;

        // Waiting for the display's next frame is not work; it is timed apart.
        let waited = Instant::now();
        let texture = match run.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture)
            | wgpu::CurrentSurfaceTexture::Suboptimal(texture) => texture,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                run.surface.configure(&run.gpu.device, &run.config);
                run.window.request_redraw();
                return Ok(false);
            }
            // Covered or off screen: nothing to draw into this time.
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                run.frames.skipped += 1;
                std::thread::sleep(Duration::from_millis(4));
                run.window.request_redraw();
                return Ok(false);
            }
            other => return Err(format!("no frame to draw into: {other:?}")),
        };
        let wait_us = ms_since(waited) * 1000.0;
        let view = texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let encoder = run
            .gpu
            .draw(&view, &run.game.draws().sprites, timed_run_over);
        run.gpu.queue.submit([encoder.finish()]);
        run.window.pre_present_notify();
        run.gpu.queue.present(texture);
        let now = Instant::now();

        if run.first_frame.is_none() {
            run.first_frame = Some(now);
            let entered = since_started(settings.entered);
            let in_process_ms = (now_ns().saturating_sub(settings.entered)) as f64 / 1e6;
            let mut line = Json::new("first-frame")
                .str("config", &chosen_options().name(engine::ENGINE))
                .bool("window", true)
                .num("main_to_first_frame_ms", in_process_ms);
            if let Some(spawn_ms) = entered {
                line = line
                    .num("spawn_to_main_ms", spawn_ms)
                    .num("total_ms", spawn_ms + in_process_ms);
            }
            line.print();
            if settings.exit_after_first_frame {
                return Ok(true);
            }
        } else if timed_run_over {
            // After the run: frames whose GPU time is read back, which stalls each one.
            if let Some(ms) = run.gpu.pass_ms() {
                run.frames.gpu_pass_ms.push(ms);
            }
            // Each read-back can take long on a busy GPU: three seconds of them at most.
            let long_enough = run
                .first_frame
                .is_some_and(|first| first.elapsed().as_secs_f64() >= settings.seconds + 3.0);
            if run.gpu.timing.is_none()
                || run.frames.gpu_pass_ms.len() >= GPU_TIMING_FRAMES
                || long_enough
            {
                let mut line = Json::new("popout")
                    .str("config", &chosen_options().name(engine::ENGINE))
                    .str("adapter", &run.gpu.adapter)
                    .int("sprites", settings.sprites.into())
                    .str(
                        "draw",
                        if settings.mode == 0 {
                            "one call per sprite"
                        } else {
                            "one list"
                        },
                    );
                if let Some(refresh) = run.refresh_millihertz {
                    line = line.num("display_hz", f64::from(refresh) / 1000.0);
                }
                run.frames.report(line, settings.seconds).print();
                return Ok(true);
            }
        } else {
            run.frames
                .intervals_ms
                .push(now.duration_since(run.last_frame).as_secs_f64() * 1000.0);
            run.frames.guest_us.push(guest_us);
            run.frames.cpu_us.push(ms_since(begun) * 1000.0 - wait_us);
        }
        run.last_frame = now;
        run.window.request_redraw();
        Ok(false)
    }

    fn finish(&mut self, event_loop: &ActiveEventLoop, outcome: Result<(), String>) {
        self.outcome = outcome;
        self.running = None;
        event_loop.exit();
    }
}

fn start_times(line: Json, load: &LoadTimes) -> Json {
    line.num("engine_ms", load.engine_ms)
        .num("compile_ms", load.compile_ms)
        .num("instantiate_ms", load.instantiate_ms)
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        match self.start(event_loop) {
            Ok(running) => self.running = Some(running),
            Err(error) => self.finish(event_loop, Err(error)),
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => self.finish(event_loop, Ok(())),
            WindowEvent::Resized(size) => {
                if let Some(run) = self.running.as_mut() {
                    run.config.width = size.width.max(1);
                    run.config.height = size.height.max(1);
                    run.surface.configure(&run.gpu.device, &run.config);
                }
            }
            WindowEvent::RedrawRequested => match self.frame() {
                Ok(false) => {}
                Ok(true) => self.finish(event_loop, Ok(())),
                Err(error) => self.finish(event_loop, Err(error)),
            },
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------------------
// Off screen, for the embedded view: BGRA frames to shared memory or a pipe.

/// The shared file's header: a sequence number (odd while a frame is being written), when
/// the frame was produced (nanoseconds since 1970), and its size. See `embed-host`.
pub const HEADER: usize = 64;
pub const FRAME_BYTES: usize = (WIDTH * HEIGHT * 4) as usize;

enum Transport {
    Shared(memmap2::MmapMut),
    Pipe(std::io::Stdout),
}

fn offscreen() -> Result<(), String> {
    let sprites: u32 = number("--sprites", 2_000);
    let seconds: f64 = number("--seconds", 10.0);
    let fps: f64 = number("--fps", 60.0);
    let mode = if flag("--calls") { 0 } else { 1 };
    let pipe = flag("--pipe");
    let mut transport = match crate::common::arg("--shm") {
        Some(path) => {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                // Never a file that was already there: it is ours alone.
                .create_new(true)
                .open(&path)
                .map_err(text)?;
            file.set_len((HEADER + FRAME_BYTES) as u64).map_err(text)?;
            // SAFETY: the file is this spike's own, made for this run; the only other
            // process that maps it is the spike's embed-host, which only reads.
            Transport::Shared(unsafe { memmap2::MmapMut::map_mut(&file) }.map_err(text)?)
        }
        None if pipe => Transport::Pipe(std::io::stdout()),
        None => return Err("offscreen: --shm FILE or --pipe".into()),
    };

    let options = chosen_options();
    let (mut game, _) = Game::load(&options)?;
    game.init(sprites)?;

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = adapter(&instance, None)?;
    // BGRA, as GPUI's images are (apps/desktop-gpui/src/share_video.rs).
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let gpu = Gpu::new(&adapter, format)?;
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("frame"),
        size: wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let readable = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("frame"),
        size: FRAME_BYTES as u64,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    let mut frames = Frames::default();
    let (mut render_ms, mut hand_over_ms) = (Vec::new(), Vec::new());
    let tick = Duration::from_secs_f64(1.0 / fps);
    let begun = Instant::now();
    let mut last = begun;
    let mut sequence: u64 = 0;
    while begun.elapsed().as_secs_f64() < seconds {
        let frame_begun = Instant::now();
        let produced_ns = now_ns() as u64;
        game.frame(1.0 / 60.0, mode)?;
        let guest_us = ms_since(frame_begun) * 1000.0;

        // Draw, copy the picture into a buffer the CPU can read, and wait for it.
        let render_begun = Instant::now();
        let mut encoder = gpu.draw(&view, &game.draws().sprites, false);
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readable,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(WIDTH * 4),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
        );
        gpu.queue.submit([encoder.finish()]);
        let slice = readable.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(text)?;
        let pixels = slice.get_mapped_range().map_err(text)?;
        render_ms.push(ms_since(render_begun));

        // Hand the frame over.
        let hand_over_begun = Instant::now();
        sequence += 2;
        match &mut transport {
            Transport::Shared(shared) => {
                // A sequence lock: odd while the pixels change, so a reader knows to look
                // again, and each store ordered against the bytes around it.
                let lock = shared.as_ptr().cast::<AtomicU64>();
                // SAFETY: the mapping starts on a page boundary and is longer than eight
                // bytes; the reader in another process uses the same word atomically.
                unsafe { (*lock).store(sequence - 1, Ordering::Release) };
                shared[8..16].copy_from_slice(&produced_ns.to_le_bytes());
                shared[16..20].copy_from_slice(&WIDTH.to_le_bytes());
                shared[20..24].copy_from_slice(&HEIGHT.to_le_bytes());
                shared[HEADER..HEADER + FRAME_BYTES].copy_from_slice(&pixels);
                // SAFETY: as above.
                unsafe { (*lock).store(sequence, Ordering::Release) };
            }
            Transport::Pipe(out) => {
                let mut header = [0u8; HEADER];
                header[0..8].copy_from_slice(&sequence.to_le_bytes());
                header[8..16].copy_from_slice(&produced_ns.to_le_bytes());
                header[16..20].copy_from_slice(&WIDTH.to_le_bytes());
                header[20..24].copy_from_slice(&HEIGHT.to_le_bytes());
                let mut out = out.lock();
                // The reader going away ends the run, as a closed pipe ends a game.
                if out
                    .write_all(&header)
                    .and_then(|()| out.write_all(&pixels))
                    .and_then(|()| out.flush())
                    .is_err()
                {
                    break;
                }
            }
        }
        hand_over_ms.push(ms_since(hand_over_begun));
        drop(pixels);
        readable.unmap();

        let now = Instant::now();
        frames
            .intervals_ms
            .push(now.duration_since(last).as_secs_f64() * 1000.0);
        frames.guest_us.push(guest_us);
        frames.cpu_us.push(ms_since(frame_begun) * 1000.0);
        last = now;
        // Keep to the frame rate: sleep most of the wait, spin the last millisecond.
        let next = begun + tick.mul_f64((frames.cpu_us.len()) as f64);
        if let Some(wait) = next.checked_duration_since(Instant::now()) {
            if wait > Duration::from_millis(2) {
                std::thread::sleep(wait - Duration::from_millis(1));
            }
            while Instant::now() < next {
                std::hint::spin_loop();
            }
        }
    }

    let line = Json::new("offscreen")
        .str("config", &options.name(engine::ENGINE))
        .str("adapter", &gpu.adapter)
        .str("transport", if pipe { "pipe" } else { "shared memory" })
        .int("sprites", sprites.into())
        .int("frame_bytes", FRAME_BYTES as u64)
        .stats("render_and_read_back_ms", &stats(&render_ms))
        .stats("hand_over_ms", &stats(&hand_over_ms));
    let line = frames.report(line, begun.elapsed().as_secs_f64());
    if pipe {
        // Stdout carries the frames.
        eprintln!("{}", line.into_string());
    } else {
        line.print();
    }
    Ok(())
}
