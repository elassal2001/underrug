use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DIB_RGB_COLORS, DT_CENTER, DT_RTLREADING,
    DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, HBITMAP, HDC, SelectObject,
    SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};

use crate::cloth::{ClothSim, ClothVertex, DustVertex, MAX_DUST};

pub const NUM_RUGS: usize = 4;

pub const RUG_MARBLE_BYTES: &[u8] = include_bytes!("../../assets/rugs/rug_marble.jpg");
pub const RUG_MINIMAL_BYTES: &[u8] = include_bytes!("../../assets/rugs/rug_minimal.jpg");
pub const RUG_PERSIAN_BYTES: &[u8] = include_bytes!("../../assets/rugs/rug_persian.jpg");
pub const RUG_PERSIAN_CLASSIC_BYTES: &[u8] =
    include_bytes!("../../assets/rugs/rug_persian_classic.jpg");

pub const RUG_TEXTURES: [&[u8]; NUM_RUGS] = [
    RUG_MARBLE_BYTES,
    RUG_MINIMAL_BYTES,
    RUG_PERSIAN_BYTES,
    RUG_PERSIAN_CLASSIC_BYTES,
];

pub fn accent_for_rug(active_rug: usize) -> [u8; 3] {
    match active_rug {
        0 => [148, 178, 214], // Cool marble slate-blue
        1 => [218, 182, 136], // Warm sand gold
        2 => [174, 188, 208], // Crisp architectural silver
        _ => [222, 118, 98],  // Warm Persian terracotta-coral
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct FloorUniforms {
    screen_size: [f32; 2],
    tile_px: f32,
    is_ceramic: f32,
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct Uniforms {
    screen_size: [f32; 2],
    rug_center: [f32; 2],
    rug_rect: [f32; 4],
    fold_anchor: [f32; 2],
    fold_dir: [f32; 2],
    fold_info: [f32; 4],
    opacity: f32,
    rotation: f32,
    is_paid: f32,
    active_rug: f32,
    emb_dark: [f32; 4],
    emb_light: [f32; 4],
    carry_info: [f32; 4],
    anim_info: [f32; 4],
}

struct PendingFrame {
    submission: wgpu::SubmissionIndex,
    alternate: bool,
    origin: (i32, i32),
    band: (u32, u32),
}

pub struct RugRenderer {
    hwnd: HWND,
    width: u32,
    height: u32,
    padded_bytes_per_row: u32,

    device: wgpu::Device,
    queue: wgpu::Queue,

    color_texture: wgpu::Texture,
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    readback_buffer: wgpu::Buffer,
    readback_alt: wgpu::Buffer,
    write_alt: bool,
    pending: Option<PendingFrame>,

    shadow_w: u32,
    shadow_h: u32,
    shadow_tex_a_view: wgpu::TextureView,
    shadow_tex_b_view: wgpu::TextureView,
    shadow_tex_a_bg: wgpu::BindGroup,
    shadow_tex_b_bg: wgpu::BindGroup,
    shadow_sampler: wgpu::Sampler,

    shadow_pipeline: wgpu::RenderPipeline,
    shadow_mesh_pipeline: wgpu::RenderPipeline,
    shadow_fringe_pipeline: wgpu::RenderPipeline,
    shadow_blur_h_pipeline: wgpu::RenderPipeline,
    shadow_composite_pipeline: wgpu::RenderPipeline,
    cloth_pipeline: wgpu::RenderPipeline,
    fringe_pipeline: wgpu::RenderPipeline,
    dust_pipeline: wgpu::RenderPipeline,
    floor_pipeline: wgpu::RenderPipeline,
    floor_uniform_bgl: wgpu::BindGroupLayout,
    floor_tex_bgl: wgpu::BindGroupLayout,
    floor_sampler: wgpu::Sampler,

    uniform_buffer: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,

    texture_bind_groups: Vec<wgpu::BindGroup>,
    unpaid_bind_groups: Vec<wgpu::BindGroup>,
    pub active_rug: usize,
    pub opacity: f32,
    pub rotation: u8,
    pub is_paid: bool,

    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    uploaded_mode_xpbd: Option<bool>,
    fringe_vertex_buffer: wgpu::Buffer,
    fringe_index_buffer: wgpu::Buffer,
    fringe_index_count: u32,
    dust_vertex_buffer: wgpu::Buffer,

    mem_dc: HDC,
    dib_bitmap: HBITMAP,
    dib_bits: *mut u8,
    prev_dirty_y0: u32,
    prev_dirty_y1: u32,
}

impl RugRenderer {
    pub fn new(hwnd: HWND, width: u32, height: u32, cloth: &ClothSim) -> Self {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12 | wgpu::Backends::VULKAN,
            ..Default::default()
        });

        // Prefer fastest GPU adapter during active dragging (0% GPU/0 frames rendered when idle!),
        // falling back seamlessly to integrated GPU or Windows WARP CPU software renderer.
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))
        .or_else(|| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: false,
            }))
        })
        .or_else(|| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: true,
            }))
        })
        .expect("Failed to find any GPU or CPU WARP adapter");

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("RugGPU"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_defaults(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
            },
            None,
        ))
        .expect("Failed to create GPU device");

        // Use Bgra8Unorm (1:1 sRGB pass-through) so blacks stay deep velvety black
        // and colors match the original rug photos with zero double-gamma washout!
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let tex_size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };

        let color_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("OffscreenRugColor"),
            size: tex_size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let color_view = color_texture.create_view(&Default::default());

        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("DepthTex"),
            size: tex_size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth_tex.create_view(&Default::default());

        let unpadded_bpr = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = (unpadded_bpr + align - 1) / align * align;

        let readback_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ReadbackBuffer"),
            size: (padded_bytes_per_row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let readback_alt = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ReadbackBufferAlt"),
            size: (padded_bytes_per_row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let (shadow_w, shadow_h, shadow_tex_a_view, shadow_tex_b_view) =
            Self::create_shadow_targets(&device, width, height);

        let (active, ax, ay, dx, dy, crease_pos, radius, lift) = cloth.fold_params();
        let (cx, cy) = cloth.active_center();
        let uniforms = Uniforms {
            screen_size: [width as f32, height as f32],
            rug_center: [cx, cy],
            rug_rect: [cloth.left, cloth.top, cloth.width, cloth.height],
            fold_anchor: [ax, ay],
            fold_dir: [dx, dy],
            fold_info: [if active { 1.0 } else { 0.0 }, crease_pos, radius, lift],
            opacity: 1.0,
            rotation: 0.0,
            is_paid: 0.0,
            active_rug: 0.0,
            emb_dark: [0.08, 0.09, 0.11, 0.42],
            emb_light: [0.94, 0.95, 0.97, cloth.visual_angle()],
            carry_info: cloth.carry_info(),
            anim_info: [
                if cloth.is_xpbd() { 1.0 } else { 0.0 },
                shadow_w as f32,
                shadow_h as f32,
                0.0,
            ],
        };
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("UniformBuffer"),
            contents: bytemuck::cast_slice(&[uniforms]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("UniformBGL"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("UniformBG"),
            layout: &uniform_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("TexBGL"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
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

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let texture_bind_groups = RUG_TEXTURES
            .iter()
            .map(|bytes| Self::load_texture(&device, &queue, &tex_bgl, &sampler, bytes, true))
            .collect();

        let emb_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let shadow_tex_a_bg = Self::create_tex_bg(&device, &tex_bgl, &shadow_tex_a_view, &shadow_sampler);
        let shadow_tex_b_bg = Self::create_tex_bg(&device, &tex_bgl, &shadow_tex_b_view, &shadow_sampler);
        let unpaid_bind_groups = (0..NUM_RUGS)
            .map(|idx| {
                Self::create_unpaid_mask_bind_group(&device, &queue, &tex_bgl, &emb_sampler, idx)
            })
            .collect();

        let floor_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let floor_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("FloorWallpaperShader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("wallpaper_shader.wgsl").into()),
        });
        let floor_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("FloorPipelineLayout"),
                bind_group_layouts: &[&uniform_bgl, &tex_bgl],
                push_constant_ranges: &[],
            });
        let floor_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("FloorPipeline"),
            layout: Some(&floor_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &floor_shader,
                entry_point: Some("vs_floor"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &floor_shader,
                entry_point: Some("fs_floor"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("RugShader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<ClothVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 24,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 32,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32,
                },
                wgpu::VertexAttribute {
                    offset: 36,
                    shader_location: 4,
                    format: wgpu::VertexFormat::Float32,
                },
            ],
        };

        let shadow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ShadowPipelineLayout"),
            bind_group_layouts: &[&uniform_bgl],
            push_constant_ranges: &[],
        });

        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ShadowPipeline"),
            layout: Some(&shadow_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_shadow"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_shadow"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let max_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Max,
            },
            alpha: wgpu::BlendComponent::OVER,
        };
        let shadow_mesh_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ShadowMeshPipeline"),
            layout: Some(&shadow_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_shadow_mesh"),
                buffers: &[vertex_layout.clone()],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_shadow_mesh"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R8Unorm,
                    blend: Some(max_blend),
                    write_mask: wgpu::ColorWrites::RED,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let shadow_fringe_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ShadowFringePipeline"),
            layout: Some(&shadow_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_shadow_mesh"),
                buffers: &[vertex_layout.clone()],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_shadow_fringe"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R8Unorm,
                    blend: Some(max_blend),
                    write_mask: wgpu::ColorWrites::RED,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let blur_h_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("BlurHLayout"),
            bind_group_layouts: &[&uniform_bgl, &tex_bgl],
            push_constant_ranges: &[],
        });
        let shadow_blur_h_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ShadowBlurHPipeline"),
            layout: Some(&blur_h_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_shadow"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_shadow_blur_h"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::R8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::RED,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let cloth_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ClothPipelineLayout"),
            bind_group_layouts: &[&uniform_bgl, &tex_bgl, &tex_bgl],
            push_constant_ranges: &[],
        });

        let shadow_composite_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ShadowCompositePipeline"),
            layout: Some(&cloth_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_shadow"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_shadow_composite"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let cloth_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ClothPipeline"),
            layout: Some(&cloth_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_cloth"),
                buffers: &[vertex_layout.clone()],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_cloth"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let fringe_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("FringePipeline"),
            layout: Some(&shadow_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_cloth"),
                buffers: &[vertex_layout],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_fringe"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        // Dust particle pass
        let dust_vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<DustVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 8,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 16,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32,
                },
                wgpu::VertexAttribute {
                    offset: 20,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32,
                },
            ],
        };

        let dust_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("DustPipeline"),
            layout: Some(&shadow_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_dust"),
                buffers: &[dust_vertex_layout],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_dust"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::Always,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let max_verts = (crate::cloth::COLS * crate::cloth::ROWS).max(crate::cloth_xpbd::XPBD_COUNT);
        let max_indices = ((crate::cloth::COLS - 1) * (crate::cloth::ROWS - 1) * 6)
            .max((crate::cloth_xpbd::XPBD_COLS - 1) * (crate::cloth_xpbd::XPBD_ROWS - 1) * 6);
        let mut vb_init = vec![
            ClothVertex {
                pos: [0.0; 3],
                normal: [0.0, 0.0, 1.0],
                uv: [0.0; 2],
                shade_ao: 0.0,
                front_ao: 0.0,
            };
            max_verts
        ];
        let vcopy = cloth.vertices.len().min(max_verts);
        vb_init[..vcopy].copy_from_slice(&cloth.vertices[..vcopy]);
        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ClothVB"),
            contents: bytemuck::cast_slice(&vb_init),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });

        let mut ib_init = vec![0u32; max_indices];
        let icopy = cloth.indices.len().min(max_indices);
        ib_init[..icopy].copy_from_slice(&cloth.indices[..icopy]);
        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ClothIB"),
            contents: bytemuck::cast_slice(&ib_init),
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
        });

        let fringe_vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("FringeVB"),
            contents: bytemuck::cast_slice(&cloth.fringe_vertices),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });

        let fringe_index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("FringeIB"),
            contents: bytemuck::cast_slice(&cloth.fringe_indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        let dust_vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("DustVB"),
            size: (MAX_DUST * 6 * std::mem::size_of::<DustVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let (mem_dc, dib_bitmap, dib_bits) = unsafe {
            let dc = CreateCompatibleDC(HDC::default());
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
                .expect("CreateDIBSection failed");
            SelectObject(dc, bmp);
            (dc, bmp, bits as *mut u8)
        };

        Self {
            hwnd,
            width,
            height,
            padded_bytes_per_row,
            device,
            queue,
            color_texture,
            color_view,
            depth_view,
            readback_buffer,
            readback_alt,
            write_alt: false,
            pending: None,
            shadow_w,
            shadow_h,
            shadow_tex_a_view,
            shadow_tex_b_view,
            shadow_tex_a_bg,
            shadow_tex_b_bg,
            shadow_sampler,
            shadow_pipeline,
            shadow_mesh_pipeline,
            shadow_fringe_pipeline,
            shadow_blur_h_pipeline,
            shadow_composite_pipeline,
            cloth_pipeline,
            fringe_pipeline,
            dust_pipeline,
            floor_pipeline,
            floor_uniform_bgl: uniform_bgl,
            floor_tex_bgl: tex_bgl,
            floor_sampler,
            uniform_buffer,
            uniform_bind_group,
            texture_bind_groups,
            unpaid_bind_groups,
            active_rug: 0,
            opacity: 1.0,
            rotation: 0,
            is_paid: false,
            vertex_buffer,
            index_buffer,
            uploaded_mode_xpbd: Some(cloth.is_xpbd()),
            fringe_vertex_buffer,
            fringe_index_buffer,
            fringe_index_count: cloth.fringe_indices.len() as u32,
            dust_vertex_buffer,
            mem_dc,
            dib_bitmap,
            dib_bits,
            prev_dirty_y0: 0,
            prev_dirty_y1: height,
        }
    }

    fn create_shadow_targets(
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> (u32, u32, wgpu::TextureView, wgpu::TextureView) {
        let sw = (width / 2).max(64);
        let sh = (height / 2).max(64);
        let size = wgpu::Extent3d {
            width: sw,
            height: sh,
            depth_or_array_layers: 1,
        };
        let tex_a = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ShadowTexA"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let tex_b = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ShadowTexB"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        (
            sw,
            sh,
            tex_a.create_view(&Default::default()),
            tex_b.create_view(&Default::default()),
        )
    }

    fn create_tex_bg(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        view: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ShadowTexBG"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    fn load_texture(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        bytes: &[u8],
        rotate_90: bool,
    ) -> wgpu::BindGroup {
        let mut img = image::load_from_memory(bytes).expect("Failed to decode embedded texture");
        if rotate_90 {
            img = img.rotate90();
        }
        let mut curr = img.to_rgba8();
        let (w, h) = curr.dimensions();
        let mip_level_count = (w.max(h) as f32).log2().floor() as u32 + 1;

        let size = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        // Rgba8Unorm matches Bgra8Unorm render target 1:1 (rich true blacks, zero gamma washout!)
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("RugTex"),
            size,
            mip_level_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let mut mw = w;
        let mut mh = h;
        for level in 0..mip_level_count {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &curr,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * mw),
                    rows_per_image: Some(mh),
                },
                wgpu::Extent3d {
                    width: mw,
                    height: mh,
                    depth_or_array_layers: 1,
                },
            );
            if level + 1 < mip_level_count {
                mw = (mw / 2).max(1);
                mh = (mh / 2).max(1);
                curr = image::imageops::resize(
                    &curr,
                    mw,
                    mh,
                    image::imageops::FilterType::CatmullRom,
                );
            }
        }

        let view = texture.create_view(&Default::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("RugTexBG"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    /// Generates a high-res (1280x960) 3-channel satin embroidery mask tailored to each rug's empty space:
    /// R = smooth calligraphic glyph coverage
    /// G = 3D rounded satin-stitch dome height
    /// B = recessed needle-tuck shadow halo in the surrounding rug pile
    fn rasterize_unpaid_woven_mask(rug_index: usize) -> (i32, i32, Vec<u8>) {
        const MASK_W: i32 = 1280;
        const MASK_H: i32 = 960;

        let (band_x0, band_x1, band_y0, band_y1, font_h, line_step, lines): (
            usize,
            usize,
            usize,
            usize,
            i32,
            i32,
            &[&str],
        ) = match rug_index {
            // Marble: 2 compact calligraphic lines in open upper marble space
            0 => (
                200,
                1080,
                148,
                252,
                -50,
                44,
                &["دي سجــــادة لــــســــه", "متدفعــــش تمنهــــا"],
            ),
            // Minimal Beige: 3 hourglass-shaped lines inside the center cream pocket between arches
            1 => (
                396,
                884,
                368,
                592,
                -64,
                62,
                &["دي سجــــادة", "لــــســــه", "متدفعــــش تمنهــــا"],
            ),
            // Geometric Modern: 2 large calligraphic lines in lower geometric band
            2 => (
                280,
                1000,
                656,
                836,
                -66,
                66,
                &["دي سجــــادة لــــســــه", "متدفعــــش تمنهــــا"],
            ),
            // Persian Classic: 2 compact calligraphic lines in open terracotta crescent above medallion
            _ => (
                370,
                910,
                248,
                342,
                -46,
                42,
                &["دي سجــــادة لــــســــه", "متدفعــــش تمنهــــا"],
            ),
        };
        let band_w = band_x1 - band_x0;
        let band_h = band_y1 - band_y0;

        let mut cov_band = vec![0.0f32; band_w * band_h];
        unsafe {
            let dc = CreateCompatibleDC(HDC::default());
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: MASK_W,
                    biHeight: -MASK_H,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
                .expect("Unpaid mask DIB failed");
            let old_bmp = SelectObject(dc, bmp);

            let raw_slice = std::slice::from_raw_parts_mut(
                bits as *mut u8,
                (MASK_W * MASK_H * 4) as usize,
            );
            raw_slice.fill(0);

            // Traditional Arabic Bold with ANTIALIASED_QUALITY (4) gives smooth calligraphic embroidery curves
            let face: Vec<u16> = "Traditional Arabic\0".encode_utf16().collect();
            let font = CreateFontW(
                font_h,
                0,
                0,
                0,
                700,
                0,
                0,
                0,
                1,
                0,
                0,
                4,
                0,
                windows::core::PCWSTR(face.as_ptr()),
            );
            let old_font = SelectObject(dc, font);
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, COLORREF(0x00FFFFFF));

            let center_y = ((band_y0 + band_y1) / 2) as i32;
            let n_lines = lines.len() as i32;
            let first_cy = center_y - ((n_lines - 1) * line_step) / 2;
            for (li, line) in lines.iter().enumerate() {
                let mut wide: Vec<u16> = line.encode_utf16().chain(std::iter::once(0)).collect();
                let wlen = wide.len() - 1;
                let cy = first_cy + (li as i32) * line_step;
                let mut rect = RECT {
                    left: band_x0 as i32,
                    top: cy - 56,
                    right: band_x1 as i32,
                    bottom: cy + 56,
                };
                let _ = DrawTextW(
                    dc,
                    &mut wide[..wlen],
                    &mut rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_RTLREADING,
                );
            }

            for ly in 0..band_h {
                let gy = band_y0 + ly;
                for lx in 0..band_w {
                    let gx = band_x0 + lx;
                    let i = (gy * MASK_W as usize + gx) * 4;
                    let lum = (raw_slice[i] as f32 + raw_slice[i + 1] as f32 + raw_slice[i + 2] as f32)
                        / (3.0 * 255.0);
                    cov_band[ly * band_w + lx] = lum;
                }
            }

            SelectObject(dc, old_font);
            let _ = DeleteObject(font);
            SelectObject(dc, old_bmp);
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(dc);
        }

        // Fast 2-pass Chamfer 3-4 distance transform on the text band for inside & outside distances
        let inf = 1_000_000.0f32;
        let mut dist_in = vec![inf; band_w * band_h];
        let mut dist_out = vec![inf; band_w * band_h];

        for i in 0..(band_w * band_h) {
            if cov_band[i] >= 0.45 {
                dist_out[i] = 0.0;
            } else {
                dist_in[i] = 0.0;
            }
        }

        let sweep = |d: &mut [f32]| {
            for y in 1..(band_h - 1) {
                for x in 1..(band_w - 1) {
                    let idx = y * band_w + x;
                    let v = d[idx]
                        .min(d[idx - 1] + 1.0)
                        .min(d[idx - band_w] + 1.0)
                        .min(d[idx - band_w - 1] + 1.414)
                        .min(d[idx - band_w + 1] + 1.414);
                    d[idx] = v;
                }
            }
            for y in (1..(band_h - 1)).rev() {
                for x in (1..(band_w - 1)).rev() {
                    let idx = y * band_w + x;
                    let v = d[idx]
                        .min(d[idx + 1] + 1.0)
                        .min(d[idx + band_w] + 1.0)
                        .min(d[idx + band_w - 1] + 1.414)
                        .min(d[idx + band_w + 1] + 1.414);
                    d[idx] = v;
                }
            }
        };
        sweep(&mut dist_in);
        sweep(&mut dist_out);

        let mut rgba_mask = vec![0u8; (MASK_W * MASK_H * 4) as usize];
        for ly in 0..band_h {
            let gy = band_y0 + ly;
            for lx in 0..band_w {
                let gx = band_x0 + lx;
                let bi = ly * band_w + lx;
                // Mild +1px satin-thread plumpness so Arabic dots and thin curves read crisply
                let expand = (1.0 - (dist_out[bi] - 0.35).clamp(0.0, 1.15) / 1.15).clamp(0.0, 1.0);
                let cov = cov_band[bi].max(expand).clamp(0.0, 1.0);
                let pillow = if cov > 0.01 {
                    ((dist_in[bi] + 0.65) / 4.8).clamp(0.0, 1.0).sqrt() * cov
                } else {
                    0.0
                };

                // Tight directional needle-tuck groove hugging the bottom-right stitch edge (+1, +2)
                let sx = lx.saturating_sub(1);
                let sy = ly.saturating_sub(2);
                let d_sh = (dist_out[sy * band_w + sx] - 0.8).max(0.0);
                let tuck = (-d_sh / 2.1).exp() * (1.0 - cov * 0.85);

                let oi = (gy * MASK_W as usize + gx) * 4;
                rgba_mask[oi] = (cov * 255.0).round() as u8;
                rgba_mask[oi + 1] = (pillow * 255.0).round() as u8;
                rgba_mask[oi + 2] = (tuck * 255.0).round() as u8;
                rgba_mask[oi + 3] = 255;
            }
        }
        (MASK_W, MASK_H, rgba_mask)
    }

    /// Uploads the 3-channel satin embroidery mask for a given rug layout.
    fn create_unpaid_mask_bind_group(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        rug_index: usize,
    ) -> wgpu::BindGroup {
        let (mask_w, mask_h, rgba_mask) = Self::rasterize_unpaid_woven_mask(rug_index);

        let size = wgpu::Extent3d {
            width: mask_w as u32,
            height: mask_h as u32,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("UnpaidWovenMaskTex"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &rgba_mask,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * mask_w as u32),
                rows_per_image: Some(mask_h as u32),
            },
            size,
        );

        let view = texture.create_view(&Default::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("UnpaidMaskBG"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if self.width == width && self.height == height {
            return;
        }
        self.width = width.max(64);
        self.height = height.max(64);

        let format = wgpu::TextureFormat::Bgra8Unorm;
        let tex_size = wgpu::Extent3d {
            width: self.width,
            height: self.height,
            depth_or_array_layers: 1,
        };

        self.color_texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("OffscreenRugColor"),
            size: tex_size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        self.color_view = self.color_texture.create_view(&Default::default());

        let depth_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("DepthTex"),
            size: tex_size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        self.depth_view = depth_tex.create_view(&Default::default());

        let unpadded_bpr = self.width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        self.padded_bytes_per_row = (unpadded_bpr + align - 1) / align * align;

        let readback_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ReadbackBuffer"),
            size: (self.padded_bytes_per_row * self.height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let readback_alt = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ReadbackBufferAlt"),
            size: (self.padded_bytes_per_row * self.height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let (sw, sh, view_a, view_b) = Self::create_shadow_targets(&self.device, self.width, self.height);
        self.shadow_w = sw;
        self.shadow_h = sh;
        self.shadow_tex_a_bg = Self::create_tex_bg(&self.device, &self.floor_tex_bgl, &view_a, &self.shadow_sampler);
        self.shadow_tex_b_bg = Self::create_tex_bg(&self.device, &self.floor_tex_bgl, &view_b, &self.shadow_sampler);
        self.shadow_tex_a_view = view_a;
        self.shadow_tex_b_view = view_b;
        self.readback_buffer = readback_buffer;
        self.readback_alt = readback_alt;
        self.write_alt = false;
        self.pending = None;

        unsafe {
            let _ = DeleteObject(self.dib_bitmap);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: self.width as i32,
                    biHeight: -(self.height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(self.mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
                .expect("CreateDIBSection resize failed");
            SelectObject(self.mem_dc, bmp);
            self.dib_bitmap = bmp;
            self.dib_bits = bits as *mut u8;
        }
        self.prev_dirty_y0 = 0;
        self.prev_dirty_y1 = self.height;
    }

    fn encode_frame(
        &mut self,
        cloth: &ClothSim,
        include_dust: bool,
        copy_y0: u32,
        copy_y1: u32,
        dst_alt: bool,
    ) -> wgpu::SubmissionIndex {
        let (active, ax, ay, dx, dy, crease_pos, radius, lift) = cloth.fold_params();
        let (emb_dark, mut emb_light) = match self.active_rug {
            0 => ([0.04, 0.05, 0.07, 0.48], [0.98, 0.99, 1.00, 0.0]),
            1 => ([0.08, 0.04, 0.02, 0.42], [0.98, 0.96, 0.90, 0.0]),
            2 => ([0.04, 0.05, 0.07, 0.60], [0.98, 0.99, 1.00, 0.0]),
            _ => ([0.05, 0.07, 0.14, 0.46], [0.98, 0.94, 0.84, 0.0]),
        };
        emb_light[3] = cloth.visual_angle();
        let (cx, cy) = cloth.active_center();
        let is_xpbd = cloth.is_xpbd();

        let uniforms = Uniforms {
            screen_size: [self.width as f32, self.height as f32],
            rug_center: [cx, cy],
            rug_rect: [cloth.left, cloth.top, cloth.width, cloth.height],
            fold_anchor: [ax, ay],
            fold_dir: [dx, dy],
            fold_info: [if active { 1.0 } else { 0.0 }, crease_pos, radius, lift],
            opacity: self.opacity,
            rotation: (self.rotation % 4) as f32,
            is_paid: if self.is_paid { 1.0 } else { 0.0 },
            active_rug: self.active_rug as f32,
            emb_dark,
            emb_light,
            carry_info: cloth.carry_info(),
            anim_info: [
                if is_xpbd { 1.0 } else { 0.0 },
                self.shadow_w as f32,
                self.shadow_h as f32,
                0.0,
            ],
        };
        self.queue
            .write_buffer(&self.uniform_buffer, 0, bytemuck::cast_slice(&[uniforms]));

        let rug_idx = self.active_rug.min(NUM_RUGS - 1);
        self.queue
            .write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(&cloth.vertices));
        if self.uploaded_mode_xpbd != Some(is_xpbd) {
            self.queue
                .write_buffer(&self.index_buffer, 0, bytemuck::cast_slice(&cloth.indices));
            self.uploaded_mode_xpbd = Some(is_xpbd);
        }
        let active_index_count = cloth.indices.len() as u32;

        if rug_idx == 3 {
            self.queue.write_buffer(
                &self.fringe_vertex_buffer,
                0,
                bytemuck::cast_slice(&cloth.fringe_vertices),
            );
        }

        let dust_count = if include_dust {
            cloth.dust_vertices.len() as u32
        } else {
            0
        };
        if dust_count > 0 {
            self.queue.write_buffer(
                &self.dust_vertex_buffer,
                0,
                bytemuck::cast_slice(&cloth.dust_vertices),
            );
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("RugEncoder"),
            });

        if is_xpbd {
            // Pass 0a: Rasterize deformed cloth silhouette into half-res R8 shadow buffer
            {
                let mut spass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("ShadowMeshPass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.shadow_tex_a_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                spass.set_pipeline(&self.shadow_mesh_pipeline);
                spass.set_bind_group(0, &self.uniform_bind_group, &[]);
                spass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
                spass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                spass.draw_indexed(0..active_index_count, 0, 0..1);

                if rug_idx == 3 {
                    spass.set_pipeline(&self.shadow_fringe_pipeline);
                    spass.set_bind_group(0, &self.uniform_bind_group, &[]);
                    spass.set_vertex_buffer(0, self.fringe_vertex_buffer.slice(..));
                    spass.set_index_buffer(self.fringe_index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    spass.draw_indexed(0..self.fringe_index_count, 0, 0..1);
                }
            }
            // Pass 0b: Horizontal Gaussian blur pass
            {
                let mut bpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("ShadowBlurHPass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.shadow_tex_b_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                bpass.set_pipeline(&self.shadow_blur_h_pipeline);
                bpass.set_bind_group(0, &self.uniform_bind_group, &[]);
                bpass.set_bind_group(1, &self.shadow_tex_a_bg, &[]);
                bpass.draw(0..6, 0..1);
            }
        }

        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("RugPass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.color_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            rpass.set_scissor_rect(0, copy_y0, self.width, copy_y1 - copy_y0);
            if is_xpbd {
                // Pass 1: Vertical blur + crisp contact AO composite
                rpass.set_pipeline(&self.shadow_composite_pipeline);
                rpass.set_bind_group(0, &self.uniform_bind_group, &[]);
                rpass.set_bind_group(1, &self.shadow_tex_b_bg, &[]);
                rpass.set_bind_group(2, &self.shadow_tex_a_bg, &[]);
                rpass.draw(0..6, 0..1);
            } else {
                // Pass 1: Pixel-perfect analytical soft desktop shadow (Classic)
                rpass.set_pipeline(&self.shadow_pipeline);
                rpass.set_bind_group(0, &self.uniform_bind_group, &[]);
                rpass.draw(0..6, 0..1);
            }

            // Pass 2: Heavy woven 3D rug
            rpass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
            rpass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
            rpass.set_pipeline(&self.cloth_pipeline);
            rpass.set_bind_group(0, &self.uniform_bind_group, &[]);
            rpass.set_bind_group(1, &self.texture_bind_groups[rug_idx], &[]);
            rpass.set_bind_group(2, &self.unpaid_bind_groups[rug_idx], &[]);
            rpass.draw_indexed(0..active_index_count, 0, 0..1);

            // Pass 2b: Authentic 3D multi-strand cotton fringes (Persian Classic rug)
            if rug_idx == 3 {
                rpass.set_pipeline(&self.fringe_pipeline);
                rpass.set_bind_group(0, &self.uniform_bind_group, &[]);
                rpass.set_vertex_buffer(0, self.fringe_vertex_buffer.slice(..));
                rpass.set_index_buffer(self.fringe_index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                rpass.draw_indexed(0..self.fringe_index_count, 0, 0..1);
            }

            // Pass 3: Sunlit floating dust motes puffing from under the rug
            if dust_count > 0 {
                rpass.set_pipeline(&self.dust_pipeline);
                rpass.set_bind_group(0, &self.uniform_bind_group, &[]);
                rpass.set_vertex_buffer(0, self.dust_vertex_buffer.slice(..));
                rpass.draw(0..dust_count, 0..1);
            }
        }

        let y0 = copy_y0.min(self.height.saturating_sub(1));
        let y1 = copy_y1.clamp(y0 + 1, self.height);
        let copy_rows = y1 - y0;

        let dst_buf = if dst_alt {
            &self.readback_alt
        } else {
            &self.readback_buffer
        };

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.color_texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 0, y: y0, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: dst_buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded_bytes_per_row),
                    rows_per_image: Some(copy_rows),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: copy_rows,
                depth_or_array_layers: 1,
            },
        );

        self.queue.submit(std::iter::once(encoder.finish()))
    }

    pub fn render(&mut self, cloth: &ClothSim, win_x: i32, win_y: i32) {
        // The two readback buffers may contain different rows. Keep each
        // range with its submission, including across window recentering.
        let band = cloth.active_render_y_band(self.height);
        let alternate = self.write_alt;
        let submission = self.encode_frame(cloth, true, band.0, band.1, alternate);
        self.write_alt = !alternate;
        let current = PendingFrame { submission, alternate, origin: (win_x, win_y), band };
        let moved = self.pending.as_ref().is_some_and(|p| p.origin != current.origin);
        let frame = if cloth.is_idle() || moved {
            self.pending = None;
            current
        } else if let Some(previous) = self.pending.replace(current) {
            previous
        } else {
            return;
        };
        let (pwx, pwy) = frame.origin;
        let (y0, y1) = frame.band;
        let rows = y1 - y0;
        let buf = if frame.alternate { &self.readback_alt } else { &self.readback_buffer };
        let map_bytes = (rows as u64) * (self.padded_bytes_per_row as u64);
        let slice = buf.slice(0..map_bytes);
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        self.device.poll(wgpu::Maintain::WaitForSubmissionIndex(frame.submission));
        let result = receiver.try_recv().or_else(|_| {
            self.device.poll(wgpu::Maintain::Wait);
            receiver.try_recv()
        });
        if !matches!(result, Ok(Ok(()))) {
            return;
        }

        {
            let mapped = slice.get_mapped_range();
            let row_bytes = (self.width * 4) as usize;
            let padded = self.padded_bytes_per_row as usize;
            unsafe {
                // Clear only rows vacated since the last presented frame.
                // All band bounds are clamped to the DIB height.
                for (start, end) in [
                    (self.prev_dirty_y0, self.prev_dirty_y1.min(y0)),
                    (self.prev_dirty_y0.max(y1), self.prev_dirty_y1),
                ] {
                    if start < end {
                        std::ptr::write_bytes(
                            self.dib_bits.add(start as usize * row_bytes),
                            0,
                            (end - start) as usize * row_bytes,
                        );
                    }
                }
                self.prev_dirty_y0 = y0;
                self.prev_dirty_y1 = y1;
                for r in 0..(rows as usize) {
                    let src = mapped.as_ptr().add(r * padded);
                    let dst = self.dib_bits.add((y0 as usize + r) * row_bytes);
                    std::ptr::copy_nonoverlapping(src, dst, row_bytes);
                }
            }
        }
        buf.unmap();

        unsafe {
            let dst_pt = POINT { x: pwx, y: pwy };
            let src_pt = POINT { x: 0, y: 0 };
            let win_size = SIZE {
                cx: self.width as i32,
                cy: self.height as i32,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                self.hwnd,
                HDC::default(),
                Some(&dst_pt),
                Some(&win_size),
                self.mem_dc,
                Some(&src_pt),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }
    pub fn render_floor_wallpaper(
        &self,
        floor_idx: usize,
        width: u32,
        height: u32,
    ) -> Vec<u8> {
        let idx = floor_idx.min(crate::wallpaper::NUM_FLOORS - 1);
        let bytes = crate::wallpaper::FLOOR_TEXTURES[idx];
        let floor_bg = Self::load_texture(
            &self.device,
            &self.queue,
            &self.floor_tex_bgl,
            &self.floor_sampler,
            bytes,
            false,
        );

        let w = width.clamp(640, 3840);
        let h = height.clamp(480, 2160);
        let tile_px = (h as f32 * crate::wallpaper::FLOOR_TILE_HEIGHT_RATIO[idx]).clamp(300.0, 1400.0);
        let fu = FloorUniforms {
            screen_size: [w as f32, h as f32],
            tile_px,
            is_ceramic: if idx >= 5 { 1.0 } else { 0.0 },
        };
        let fu_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("FloorUniformBuf"),
                contents: bytemuck::cast_slice(&[fu]),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let fu_bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("FloorUniformBG"),
            layout: &self.floor_uniform_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: fu_buf.as_entire_binding(),
            }],
        });

        let target_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("FloorWallpaperTex"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let target_view = target_tex.create_view(&Default::default());

        let unpadded_bpr = w * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = (unpadded_bpr + align - 1) / align * align;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("FloorReadback"),
            size: (padded_bpr * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("FloorWallpaperEncoder"),
            });
        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FloorWallpaperPass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            rpass.set_pipeline(&self.floor_pipeline);
            rpass.set_bind_group(0, &fu_bg, &[]);
            rpass.set_bind_group(1, &floor_bg, &[]);
            rpass.draw(0..6, 0..1);
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(std::iter::once(encoder.finish()));

        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::Maintain::Wait);

        let mut out = vec![0u8; (w * h * 4) as usize];
        {
            let mapped = slice.get_mapped_range();
            let row_bytes = (w * 4) as usize;
            let padded = padded_bpr as usize;
            for y in 0..(h as usize) {
                let src = &mapped[y * padded..y * padded + row_bytes];
                let dst = &mut out[y * row_bytes..(y + 1) * row_bytes];
                dst.copy_from_slice(src);
            }
        }
        readback.unmap();
        out
    }

    #[cfg(test)]
    pub fn render_offscreen_rgba_for_test(&mut self, cloth: &ClothSim) -> Vec<u8> {
        self.encode_frame(cloth, false, 0, self.height, false);
        let slice = self.readback_buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::Maintain::Wait);
        let mut rgba = vec![0u8; (self.width * self.height * 4) as usize];
        {
            let mapped = slice.get_mapped_range();
            let padded = self.padded_bytes_per_row as usize;
            for y in 0..(self.height as usize) {
                for x in 0..(self.width as usize) {
                    let s = y * padded + x * 4;
                    let d = (y * self.width as usize + x) * 4;
                    // BGRA -> RGBA
                    rgba[d] = mapped[s + 2];
                    rgba[d + 1] = mapped[s + 1];
                    rgba[d + 2] = mapped[s];
                    rgba[d + 3] = mapped[s + 3];
                }
            }
        }
        self.readback_buffer.unmap();
        rgba
    }
}

impl Drop for RugRenderer {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.dib_bitmap);
            let _ = DeleteDC(self.mem_dc);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn wgsl_shader_compiles_without_errors() {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12 | wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: true,
        }))
        .expect("fallback adapter");
        let (device, _) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("ShaderTest"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_defaults(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
            },
            None,
        ))
        .expect("device");

        let _shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("RugShaderTest"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let _floor_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("FloorShaderTest"),
            source: wgpu::ShaderSource::Wgsl(include_str!("wallpaper_shader.wgsl").into()),
        });
    }

    #[test]
    fn unpaid_woven_mask_renders_egyptian_text() {
        for (idx, y_range) in [
            (0usize, 148..252),
            (1usize, 368..592),
            (2usize, 656..836),
            (3usize, 248..342),
        ] {
            let (w, _h, buf) = super::RugRenderer::rasterize_unpaid_woven_mask(idx);
            let mut glyph_pixels = 0usize;
            let mut pillow_pixels = 0usize;
            for y in y_range {
                for x in 180..(w - 180) {
                    let i = ((y * w + x) * 4) as usize;
                    if buf[i] > 180 {
                        glyph_pixels += 1;
                    }
                    if buf[i + 1] > 120 {
                        pillow_pixels += 1;
                    }
                }
            }
            assert!(glyph_pixels > 1500, "rug {}: expected Arabic pixels, got {}", idx, glyph_pixels);
            assert!(pillow_pixels > 400, "rug {}: expected 3D pillow pixels, got {}", idx, pillow_pixels);
        }
    }

    #[test]
    fn persian_rug_and_fringes_render_cleanly() {
        let mut renderer = super::RugRenderer::new(
            windows::Win32::Foundation::HWND::default(),
            840,
            660,
            &crate::cloth::ClothSim::new(120.0, 120.0, 600.0, 450.0),
        );
        renderer.active_rug = 3;
        renderer.is_paid = true;

        let mut cloth = crate::cloth::ClothSim::new(120.0, 105.0, 600.0, 450.0);
        // Add a subtle desktop icon lump under center-left to test 3D bump & weave lighting
        cloth.set_lumps_from_desktop_icons(&[(280.0, 260.0)]);

        // Render flat state offscreen
        let flat_rgba = renderer.render_offscreen_rgba_for_test(&cloth);
        // Check that fringe region outside left edge (x ~ 112..119, y ~ 180..440) has visible cotton fringe alpha
        let mut fringe_px = 0usize;
        for y in 180..440 {
            for x in 112..119 {
                let a = flat_rgba[((y * 840 + x) * 4 + 3) as usize];
                if a > 40 {
                    fringe_px += 1;
                }
            }
        }
        assert!(fringe_px > 120, "expected visible rendered fringe pixels, got {}", fringe_px);

        // Render folded state offscreen
        cloth.start_peel(715.0, 550.0);
        cloth.update_peel(420.0, 310.0);
        for _ in 0..40 {
            cloth.step(0.016);
        }
        let folded_rgba = renderer.render_offscreen_rgba_for_test(&cloth);

        if let Ok(dir) = std::env::var("RUG_PREVIEW_DIR") {
            let comp_wood = |img: &image::RgbaImage| -> image::RgbaImage {
                let mut out = image::RgbaImage::new(img.width(), img.height());
                for (x, y, p) in out.enumerate_pixels_mut() {
                    let fg = img.get_pixel(x, y);
                    let a = fg[3] as f32 / 255.0;
                    let bg = [194.0f32, 165.0, 132.0];
                    *p = image::Rgba([
                        (fg[0] as f32 + bg[0] * (1.0 - a)).min(255.0) as u8,
                        (fg[1] as f32 + bg[1] * (1.0 - a)).min(255.0) as u8,
                        (fg[2] as f32 + bg[2] * (1.0 - a)).min(255.0) as u8,
                        255,
                    ]);
                }
                out
            };

            let mut img_flat = image::RgbaImage::from_raw(840, 660, flat_rgba).unwrap();
            let _ = comp_wood(&img_flat).save(format!("{}/persian_flat.png", dir));
            let zoom = image::imageops::crop_imm(&mut img_flat, 92, 160, 280, 240).to_image();
            let _ = comp_wood(&zoom).save(format!("{}/persian_zoom.png", dir));

            let img_fold = image::RgbaImage::from_raw(840, 660, folded_rgba).unwrap();
            let _ = comp_wood(&img_fold).save(format!("{}/persian_folded.png", dir));

            // Also render Geometric Modern (active_rug = 2), Marble (0), and Minimal (1) flat on oak tone
            for idx in [0usize, 1usize, 2usize] {
                renderer.active_rug = idx;
                let flat_cloth = crate::cloth::ClothSim::new(120.0, 105.0, 600.0, 450.0);
                let rgba = renderer.render_offscreen_rgba_for_test(&flat_cloth);
                let img = image::RgbaImage::from_raw(840, 660, rgba).unwrap();
                let _ = comp_wood(&img).save(format!("{}/rug_{}_flat.png", dir, idx));
            }
        }
    }

    #[test]
    fn realistic_cloth_persian_renders_folded_and_bunched() {
        let mut renderer = super::RugRenderer::new(
            windows::Win32::Foundation::HWND::default(),
            840,
            660,
            &crate::cloth::ClothSim::new(120.0, 105.0, 600.0, 450.0),
        );
        renderer.active_rug = 3;
        renderer.is_paid = true;

        let mut cloth = crate::cloth::ClothSim::new(120.0, 105.0, 600.0, 450.0);
        cloth.dust_enabled = false;
        cloth.set_animation_mode(crate::config::AnimationMode::RealisticCloth);

        // 1. Top-right corner peel fold (matching video 00:13-00:15)
        cloth.start_xpbd_grab(716.0, 108.0);
        for step_i in 1..=32 {
            let t = step_i as f32 / 32.0;
            cloth.update_xpbd_grab(716.0 - 300.0 * t, 108.0 + 240.0 * t);
            cloth.step(0.016);
        }
        cloth.end_xpbd_grab();
        for _ in 0..35 {
            cloth.step(0.016);
        }
        let xpbd_fold_rgba = renderer.render_offscreen_rgba_for_test(&cloth);

        // Verify original exposed top-right pixel is transparent (except soft shadow edge) and folded center has opaque pixels
        let exposed_a = xpbd_fold_rgba[((108 * 840 + 716) * 4 + 3) as usize];
        assert!(exposed_a < 30, "expected exposed top-right corner transparent, got alpha={}", exposed_a);

        // 2. Flatten, then push right edge inward to form a 3D bunched wave arch (matching video 00:24)
        cloth.flatten();
        for _ in 0..60 {
            cloth.step(0.016);
        }
        cloth.start_xpbd_grab(716.0, 330.0);
        for step_i in 1..=26 {
            let t = step_i as f32 / 26.0;
            cloth.update_xpbd_grab(716.0 - 180.0 * t, 330.0 - 30.0 * t);
            cloth.step(0.016);
        }
        cloth.end_xpbd_grab();
        for _ in 0..25 {
            cloth.step(0.016);
        }
        let xpbd_bunch_rgba = renderer.render_offscreen_rgba_for_test(&cloth);

        if let Ok(dir) = std::env::var("RUG_PREVIEW_DIR") {
            let comp_wood = |img: &image::RgbaImage| -> image::RgbaImage {
                let mut out = image::RgbaImage::new(img.width(), img.height());
                for (x, y, p) in out.enumerate_pixels_mut() {
                    let fg = img.get_pixel(x, y);
                    let a = fg[3] as f32 / 255.0;
                    let bg = [194.0f32, 165.0, 132.0];
                    *p = image::Rgba([
                        (fg[0] as f32 + bg[0] * (1.0 - a)).min(255.0) as u8,
                        (fg[1] as f32 + bg[1] * (1.0 - a)).min(255.0) as u8,
                        (fg[2] as f32 + bg[2] * (1.0 - a)).min(255.0) as u8,
                        255,
                    ]);
                }
                out
            };

            let img_fold = image::RgbaImage::from_raw(840, 660, xpbd_fold_rgba).unwrap();
            let _ = comp_wood(&img_fold).save(format!("{}/xpbd_folded.png", dir));

            let img_bunch = image::RgbaImage::from_raw(840, 660, xpbd_bunch_rgba).unwrap();
            let _ = comp_wood(&img_bunch).save(format!("{}/xpbd_bunched.png", dir));

            // Also render Minimal rug (active_rug = 1) folded cleanly like user's rug
            renderer.active_rug = 1;
            let mut min_cloth = crate::cloth::ClothSim::new(120.0, 105.0, 600.0, 450.0);
            min_cloth.dust_enabled = false;
            min_cloth.set_animation_mode(crate::config::AnimationMode::RealisticCloth);
            min_cloth.start_xpbd_grab(716.0, 108.0);
            for step_i in 1..=30 {
                let t = step_i as f32 / 30.0;
                min_cloth.update_xpbd_grab(716.0 - 280.0 * t, 108.0 + 220.0 * t);
                min_cloth.step(0.016);
            }
            min_cloth.end_xpbd_grab();
            for _ in 0..35 {
                min_cloth.step(0.016);
            }
            let min_rgba = renderer.render_offscreen_rgba_for_test(&min_cloth);
            let img_min = image::RgbaImage::from_raw(840, 660, min_rgba).unwrap();
            let _ = comp_wood(&img_min).save(format!("{}/xpbd_minimal_folded.png", dir));

            // Render deep bottom-left fold over tall desktop icon lumps (matching user screenshot case)
            renderer.active_rug = 3;
            let mut deep_cloth = crate::cloth::ClothSim::new(120.0, 105.0, 600.0, 450.0);
            deep_cloth.dust_enabled = false;
            deep_cloth.set_animation_mode(crate::config::AnimationMode::RealisticCloth);
            deep_cloth.set_lumps_from_desktop_icons(&[
                (340.0, 320.0),
                (370.0, 305.0),
                (395.0, 340.0),
                (425.0, 290.0),
                (455.0, 325.0),
            ]);
            deep_cloth.start_xpbd_grab(124.0, 551.0);
            for step_i in 1..=45 {
                let t = step_i as f32 / 45.0;
                deep_cloth.update_xpbd_grab(124.0 + 440.0 * t, 551.0 - 340.0 * t);
                deep_cloth.step(0.016);
            }
            deep_cloth.end_xpbd_grab();
            for _ in 0..45 {
                deep_cloth.step(0.016);
            }
            let deep_rgba = renderer.render_offscreen_rgba_for_test(&deep_cloth);
            let img_deep = image::RgbaImage::from_raw(840, 660, deep_rgba).unwrap();
            let _ = comp_wood(&img_deep).save(format!("{}/xpbd_deep_fold_lumps.png", dir));

            // Render exact user screenshot scenario: Minimal rug (active_rug=1), rotation=2, scale 1.55 (1080x810), multi-fold + lumps
            let mut big_renderer = super::RugRenderer::new(
                windows::Win32::Foundation::HWND::default(),
                1440,
                1140,
                &crate::cloth::ClothSim::new(180.0, 165.0, 1080.0, 810.0),
            );
            big_renderer.active_rug = 1;
            big_renderer.rotation = 2;
            big_renderer.is_paid = true;

            let mut extreme = crate::cloth::ClothSim::new(180.0, 165.0, 1080.0, 810.0);
            extreme.dust_enabled = false;
            extreme.set_animation_mode(crate::config::AnimationMode::RealisticCloth);
            extreme.set_lumps_from_desktop_icons(&[
                (680.0, 560.0),
                (750.0, 580.0),
                (820.0, 550.0),
                (720.0, 650.0),
            ]);
            // Fold bottom-left up-right
            extreme.start_xpbd_grab(188.0, 967.0);
            for k in 1..=35 {
                let t = k as f32 / 35.0;
                extreme.update_xpbd_grab(188.0 + 540.0 * t, 967.0 - 420.0 * t);
                extreme.step(0.016);
            }
            extreme.end_xpbd_grab();
            // Fold top-right down-left over it
            extreme.start_xpbd_grab(1252.0, 173.0);
            for k in 1..=35 {
                let t = k as f32 / 35.0;
                extreme.update_xpbd_grab(1252.0 - 520.0 * t, 173.0 + 390.0 * t);
                extreme.step(0.016);
            }
            extreme.end_xpbd_grab();
            // Fold bottom-right inward too
            extreme.start_xpbd_grab(1252.0, 967.0);
            for k in 1..=30 {
                let t = k as f32 / 30.0;
                extreme.update_xpbd_grab(1252.0 - 380.0 * t, 967.0 - 310.0 * t);
                extreme.step(0.016);
            }
            extreme.end_xpbd_grab();
            for _ in 0..55 {
                extreme.step(0.016);
            }
            let t_render = std::time::Instant::now();
            let ext_rgba = big_renderer.render_offscreen_rgba_for_test(&extreme);
            eprintln!(
                "GPU offscreen render + 1440x1140 full readback: {:.2} ms",
                t_render.elapsed().as_secs_f64() * 1000.0
            );
            let img_ext = image::RgbaImage::from_raw(1440, 1140, ext_rgba).unwrap();
            let _ = comp_wood(&img_ext).save(format!("{}/xpbd_extreme_multifold_155.png", dir));

            // Also render S-fold + colliding flaps scenario (reproducing media_1796792757756_2e6663d0.png)
            let mut sfold = crate::cloth::ClothSim::new(180.0, 165.0, 1080.0, 810.0);
            sfold.dust_enabled = false;
            sfold.set_animation_mode(crate::config::AnimationMode::RealisticCloth);
            sfold.start_xpbd_grab(188.0, 173.0);
            for k in 1..=36 {
                let t = k as f32 / 36.0;
                sfold.update_xpbd_grab(188.0 + 680.0 * t, 173.0 + 520.0 * t);
                sfold.step(0.016);
            }
            sfold.end_xpbd_grab();
            for _ in 0..25 {
                sfold.step(0.016);
            }
            let tip = sfold.vertices[0].pos;
            sfold.start_xpbd_grab(tip[0], tip[1] - tip[2] * 0.24);
            for k in 1..=24 {
                let t = k as f32 / 24.0;
                sfold.update_xpbd_grab(tip[0] - 240.0 * t, tip[1] - 180.0 * t);
                sfold.step(0.016);
            }
            sfold.end_xpbd_grab();
            for _ in 0..20 {
                sfold.step(0.016);
            }
            sfold.start_xpbd_grab(188.0, 967.0);
            for k in 1..=34 {
                let t = k as f32 / 34.0;
                let scrub = (t * 10.0).sin() * 60.0;
                sfold.update_xpbd_grab(188.0 + 380.0 * t + scrub, 967.0 - 540.0 * t);
                sfold.step(0.016);
            }
            sfold.end_xpbd_grab();
            for _ in 0..45 {
                sfold.step(0.016);
            }
            let sfold_rgba = big_renderer.render_offscreen_rgba_for_test(&sfold);
            let img_sfold = image::RgbaImage::from_raw(1440, 1140, sfold_rgba).unwrap();
            let _ = comp_wood(&img_sfold).save(format!("{}/xpbd_sfold_stress_155.png", dir));
        }
    }
}
