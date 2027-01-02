# What a Mac's GPU does with the slope-scaled depth bias, and the cascades' pictures there (#379).
cat > crates/platform-pc/tests/zz_probe.rs <<'R'
//! A plain wgpu depth pass, with and without `slope_scale`.
const SIDE: u32 = 64;

fn depth(device: &wgpu::Device, queue: &wgpu::Queue, plane: [f32; 2], slope: f32, constant: i32) -> Vec<f32> {
    let shader = format!(
        "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {{
            let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;
            return vec4<f32>(p, 0.5 + p.x * {:?} + p.y * {:?}, 1.0);
        }}",
        plane[0], plane[1]
    );
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(shader.into()),
    });
    let format = wgpu::TextureFormat::Depth32Float;
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: None,
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: Default::default(),
            bias: wgpu::DepthBiasState { constant, slope_scale: slope, clamp: 0.0 },
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: SIDE, height: SIDE, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(SIDE * SIDE * 4),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let view = texture.create_view(&Default::default());
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&pipeline);
        pass.draw(0..3, 0..1);
    }
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::DepthOnly,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SIDE * 4), rows_per_image: None },
        },
        texture.size(),
    );
    queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = buffer.slice(..).get_mapped_range();
    data.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

#[test]
fn slope_bias() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    eprintln!("adapter {:?}", adapter.get_info().name);
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    for plane in [[0.0, 0.0], [0.2, 0.0], [0.0, 0.2], [0.2, 0.2], [0.05, -0.3], [0.001, 0.002]] {
        let flat = depth(&device, &queue, plane, 0.0, 0);
        let at = (32 * SIDE + 32) as usize;
        // Depth a texel along each axis.
        let (dx, dy) = (plane[0] * 2.0 / SIDE as f32, plane[1] * 2.0 / SIDE as f32);
        let want = 0.5 + plane[0] * (1.0 / 64.0) - plane[1] * (1.0 / 64.0);
        for (slope, constant) in [(1.5, 0), (4.0, 0), (0.0, 1000)] {
            let b = depth(&device, &queue, plane, slope, constant);
            let d = b[at] - flat[at];
            let m = dx.abs().max(dy.abs());
            eprintln!("plane {plane:?}: depth {:.6} (want {want:.6}), slope {slope} constant {constant}: moved {d:.3e} = {:.3} of the steepest step, {:.3} of the sum",
                flat[at], d / m, d / (dx.abs() + dy.abs()));
        }
    }
}
R
cargo test -p trino-platform-pc --test zz_probe -- --nocapture 2>&1 | grep -E "adapter|plane|panicked|^error|test result" -A3 | grep -v "^--"
export TRINO_SHADOW_SHOTS="$LANE_OUT/shots"
cargo test -p trino-platform-pc --test cascades -- --nocapture --test-threads=1 a_thin_beam the_street_is the_linear_tier 2>&1 | grep -E "cascades|compared|differ|panicked|test result" | cut -c1-500
ls "$LANE_OUT/shots" | head -20; exit 0
