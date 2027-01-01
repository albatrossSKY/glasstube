use bytemuck::{Pod, Zeroable};
use gt_core::{AudioTelemetry, VisualizerParams};

/// Uniform payload matching `struct Uniforms` in `shader.wgsl` (16-byte aligned throughout).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct GpuUniforms {
    pub res_time: [f32; 4],
    pub p0: [f32; 4],
    pub p1: [f32; 4],
    pub p2: [f32; 4],
    pub p3: [f32; 4],
    pub col0: [f32; 4],
    pub col1: [f32; 4],
    pub col2: [f32; 4],
    pub bands: [[f32; 4]; 16],
    pub wave: [[f32; 4]; 16],
}

impl GpuUniforms {
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        width: u32,
        height: u32,
        time: f32,
        dt: f32,
        shader_mode: u32,
        params: VisualizerParams,
        palette: [[f32; 3]; 3],
        telemetry: &AudioTelemetry,
        frame_index: u32,
    ) -> Self {
        let mut bands = [[0.0f32; 4]; 16];
        for (i, slot) in bands.iter_mut().enumerate() {
            *slot = [
                telemetry.bands_64[i * 4],
                telemetry.bands_64[i * 4 + 1],
                telemetry.bands_64[i * 4 + 2],
                telemetry.bands_64[i * 4 + 3],
            ];
        }
        let mut wave = [[0.0f32; 4]; 16];
        for (i, slot) in wave.iter_mut().enumerate() {
            *slot = [
                telemetry.waveform[i * 4],
                telemetry.waveform[i * 4 + 1],
                telemetry.waveform[i * 4 + 2],
                telemetry.waveform[i * 4 + 3],
            ];
        }
        let rms = (telemetry.rms_left + telemetry.rms_right) * 0.5;
        Self {
            res_time: [width as f32, height as f32, time, dt],
            p0: [
                shader_mode as f32,
                params.feedback_decay,
                params.vortex_taper,
                params.folds,
            ],
            p1: [
                params.waveform_displacement,
                params.spread,
                params.line_width,
                params.halo,
            ],
            p2: [
                params.speed,
                params.beat_reactivity,
                telemetry.bass,
                telemetry.mids,
            ],
            p3: [
                telemetry.treble,
                telemetry.beat_energy,
                rms,
                frame_index as f32,
            ],
            col0: [palette[0][0], palette[0][1], palette[0][2], 1.0],
            col1: [palette[1][0], palette[1][1], palette[1][2], 1.0],
            col2: [palette[2][0], palette[2][1], palette[2][2], 1.0],
            bands,
            wave,
        }
    }
}

struct PingPongTargets {
    width: u32,
    height: u32,
    textures: [wgpu::Texture; 2],
    views: [wgpu::TextureView; 2],
    bind_groups: [wgpu::BindGroup; 2],
    readback_buf: wgpu::Buffer,
    padded_row: u32,
    ping: usize,
}

/// Real `wgpu` WGSL ping-pong feedback GPU renderer for 60fps generative audio visuals.
pub struct GpuVisualizerBackend {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    bgl: wgpu::BindGroupLayout,
    uniform_buf: wgpu::Buffer,
    sampler: wgpu::Sampler,
    targets: Option<PingPongTargets>,
    adapter_label: String,
    frame_rgba: Vec<u8>,
}

impl GpuVisualizerBackend {
    /// Attempts to initialize a headless `wgpu` device & compile `shader.wgsl`.
    /// Tries a hardware GPU adapter first, then a software `wgpu` fallback adapter (WARP /
    /// lavapipe / llvmpipe) before returning `None` gracefully so the engine falls back to CPU.
    pub fn try_new() -> Option<Self> {
        Self::try_new_with_fallback(false).or_else(|| {
            tracing::warn!(
                "gt-visualizer: no hardware GPU adapter available; attempting software wgpu fallback adapter"
            );
            Self::try_new_with_fallback(true)
        })
    }

    /// Initializes a headless `wgpu` backend explicitly selecting either a hardware adapter
    /// (`force_fallback = false`) or software fallback adapter (`force_fallback = true`).
    pub fn try_new_with_fallback(force_fallback: bool) -> Option<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: force_fallback,
            ..Default::default()
        }))
        .ok()?;

        let info = adapter.get_info();
        let adapter_label = if force_fallback || info.device_type == wgpu::DeviceType::Cpu {
            format!("Software GPU · {} ({:?})", info.name, info.backend)
        } else {
            format!("GPU · {} ({:?})", info.name, info.backend)
        };

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("gt-visualizer-device"),
            required_features: wgpu::Features::empty(),
            required_limits:
                wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .ok()?;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gt-visualizer-wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gt-visualizer-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("gt-visualizer-pl"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("gt-visualizer-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gt-visualizer-uniforms"),
            size: std::mem::size_of::<GpuUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("gt-visualizer-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        tracing::info!("gt-visualizer initialized WGSL backend: {adapter_label}");

        Some(Self {
            device,
            queue,
            pipeline,
            bgl,
            uniform_buf,
            sampler,
            targets: None,
            adapter_label,
            frame_rgba: Vec::new(),
        })
    }

    pub fn backend_label(&self) -> &str {
        &self.adapter_label
    }

    /// Clears the ping-pong history textures cleanly when switching presets.
    pub fn clear_feedback(&mut self) {
        self.targets = None;
    }

    fn ensure_targets(&mut self, width: u32, height: u32) {
        let needs_rebuild = self
            .targets
            .as_ref()
            .is_none_or(|t| t.width != width || t.height != height);
        if !needs_rebuild {
            return;
        }

        let make_tex = |label: &'static str| {
            self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
        };

        let tex0 = make_tex("gt-viz-ping-0");
        let tex1 = make_tex("gt-viz-ping-1");
        let view0 = tex0.create_view(&Default::default());
        let view1 = tex1.create_view(&Default::default());

        let make_bg = |label: &'static str, sampled_view: &wgpu::TextureView| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.uniform_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(sampled_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            })
        };

        // bind_groups[0] reads from view1 (so we render into view0); bind_groups[1] reads from view0.
        let bg0 = make_bg("gt-viz-bg-0", &view1);
        let bg1 = make_bg("gt-viz-bg-1", &view0);

        let padded_row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let readback_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gt-viz-readback"),
            size: (padded_row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        self.targets = Some(PingPongTargets {
            width,
            height,
            textures: [tex0, tex1],
            views: [view0, view1],
            bind_groups: [bg0, bg1],
            readback_buf,
            padded_row,
            ping: 0,
        });
        self.frame_rgba.resize((width * height * 4) as usize, 0);
    }

    pub fn render(&mut self, width: u32, height: u32, uniforms: &GpuUniforms) -> &[u8] {
        let w = width.max(16);
        let h = height.max(16);
        self.ensure_targets(w, h);
        self.queue
            .write_buffer(&self.uniform_buf, 0, bytemuck::bytes_of(uniforms));

        let targets = self.targets.as_mut().expect("targets initialized");
        let dst_idx = targets.ping;
        targets.ping = 1 - targets.ping;

        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("gt-visualizer-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.views[dst_idx],
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &targets.bind_groups[dst_idx], &[]);
            pass.draw(0..3, 0..1);
        }

        encoder.copy_texture_to_buffer(
            targets.textures[dst_idx].as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &targets.readback_buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(targets.padded_row),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );

        self.queue.submit([encoder.finish()]);
        let slice = targets.readback_buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());

        let row_bytes = (w * 4) as usize;
        if let Ok(mapped) = slice.get_mapped_range() {
            for y in 0..h as usize {
                let src_start = y * targets.padded_row as usize;
                let dst_start = y * row_bytes;
                self.frame_rgba[dst_start..dst_start + row_bytes]
                    .copy_from_slice(&mapped[src_start..src_start + row_bytes]);
            }
        }
        targets.readback_buf.unmap();
        &self.frame_rgba
    }
}
