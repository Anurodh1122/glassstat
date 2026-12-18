//! Renders the blurred copy of a backdrop texture (see blur.wgsl).

pub struct Frost {
    passes: Vec<(wgpu::RenderPipeline, wgpu::BindGroup, wgpu::TextureView)>,
    pub texture: wgpu::Texture,
}

impl Frost {
    pub fn new(device: &wgpu::Device, sharp: &wgpu::Texture) -> Self {
        let size = wgpu::Extent3d {
            width: (sharp.width() / 4).max(1),
            height: (sharp.height() / 4).max(1),
            depth_or_array_layers: 1,
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let make = || {
            device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let (first, second) = (make(), make());
        let shader = device.create_shader_module(wgpu::include_wgsl!("blur.wgsl"));
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let view = |t: &wgpu::Texture| t.create_view(&Default::default());
        // sharp -> first (shrink) -> second (across) -> first (along)
        let steps = [("down", view(sharp), view(&first)), ("across", view(&first), view(&second)), ("along", view(&second), view(&first))];
        let passes = steps
            .into_iter()
            .map(|(entry, from, to)| {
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
                        entry_point: Some(entry),
                        compilation_options: Default::default(),
                        targets: &[Some(format.into())],
                    }),
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    multiview_mask: None,
                    cache: None,
                });
                // "down" never touches anything the others do not
                let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &pipeline.get_bind_group_layout(0),
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&from) },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
                    ],
                });
                (pipeline, bind, to)
            })
            .collect();
        Self { passes, texture: first }
    }

    /// Redo the blur after the sharp texture changed.
    /// The passes go into the caller's encoder, to be submitted with its own.
    pub fn run(&self, enc: &mut wgpu::CommandEncoder) {
        for (pipeline, bind, target) in &self.passes {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations::default(),
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}
