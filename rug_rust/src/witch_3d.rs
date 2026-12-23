//! Real-time `wgpu` GLB 3D character renderer for the Arabic tarha witch.
//! Automatically loads `witch.glb` if placed in:
//!   - `<exe_dir>/witch.glb`
//!   - `<exe_dir>/assets/witch/witch.glb`
//!   - `%APPDATA%/UnderTheRug/witch.glb`
//!   - `assets/witch/witch.glb` (dev working dir)
//! Supports both fully rigged skeletal animations (auto-matched by clip name) AND static
//! unrigged `.glb` meshes (still giving genuine 360° 3D rotation, top-left lighting & cast shadow).

use std::path::PathBuf;

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use crate::broom::{BroomController, BroomPhase, WitchPose};

const MAX_JOINTS: usize = 128;

// ---------------------------------------------------------------------------
// Minimal column-major Mat4 + Quat helpers (zero extra dependencies)
// ---------------------------------------------------------------------------
type Mat4 = [[f32; 4]; 4];

fn mix_transform(dst: &mut Mat4, target: &Mat4, weight: f32) {
    for (v, p) in dst.iter_mut().flatten().zip(target.iter().flatten()) {
        *v += (*p - *v) * weight;
    }
}

fn mat4_identity() -> Mat4 {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn mat4_mul(a: Mat4, b: Mat4) -> Mat4 {
    let mut r = [[0.0f32; 4]; 4];
    for c in 0..4 {
        for row in 0..4 {
            r[c][row] = a[0][row] * b[c][0]
                + a[1][row] * b[c][1]
                + a[2][row] * b[c][2]
                + a[3][row] * b[c][3];
        }
    }
    r
}

fn mat4_translate(x: f32, y: f32, z: f32) -> Mat4 {
    let mut m = mat4_identity();
    m[3] = [x, y, z, 1.0];
    m
}

fn mat4_scale(x: f32, y: f32, z: f32) -> Mat4 {
    [
        [x, 0.0, 0.0, 0.0],
        [0.0, y, 0.0, 0.0],
        [0.0, 0.0, z, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn mat4_rot_y(rad: f32) -> Mat4 {
    let (s, c) = rad.sin_cos();
    [
        [c, 0.0, -s, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [s, 0.0, c, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn mat4_rot_z(rad: f32) -> Mat4 {
    let (s, c) = rad.sin_cos();
    [
        [c, s, 0.0, 0.0],
        [-s, c, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn mat4_from_trs(t: [f32; 3], q: [f32; 4], s: [f32; 3]) -> Mat4 {
    let [x, y, z, w] = q;
    let x2 = x + x;
    let y2 = y + y;
    let z2 = z + z;
    let xx = x * x2;
    let xy = x * y2;
    let xz = x * z2;
    let yy = y * y2;
    let yz = y * z2;
    let zz = z * z2;
    let wx = w * x2;
    let wy = w * y2;
    let wz = w * z2;
    [
        [
            (1.0 - (yy + zz)) * s[0],
            (xy + wz) * s[0],
            (xz - wy) * s[0],
            0.0,
        ],
        [
            (xy - wz) * s[1],
            (1.0 - (xx + zz)) * s[1],
            (yz + wx) * s[1],
            0.0,
        ],
        [
            (xz + wy) * s[2],
            (yz - wx) * s[2],
            (1.0 - (xx + yy)) * s[2],
            0.0,
        ],
        [t[0], t[1], t[2], 1.0],
    ]
}

fn mat4_ortho(left: f32, right: f32, bottom: f32, top: f32, near: f32, far: f32) -> Mat4 {
    let rl = (right - left).max(1e-4);
    let tb = (top - bottom).max(1e-4);
    let nf = (far - near).max(1e-4);
    [
        [2.0 / rl, 0.0, 0.0, 0.0],
        [0.0, 2.0 / tb, 0.0, 0.0],
        [0.0, 0.0, -1.0 / nf, 0.0],
        [-(right + left) / rl, -(top + bottom) / tb, far / nf, 1.0],
    ]
}

fn quat_slerp(a: [f32; 4], mut b: [f32; 4], t: f32) -> [f32; 4] {
    let mut dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    if dot < 0.0 {
        dot = -dot;
        b = [-b[0], -b[1], -b[2], -b[3]];
    }
    let out = if dot > 0.9995 {
        [
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
            a[3] + (b[3] - a[3]) * t,
        ]
    } else {
        let theta = dot.clamp(-1.0, 1.0).acos();
        let sn = theta.sin().max(1e-5);
        let wa = ((1.0 - t) * theta).sin() / sn;
        let wb = (t * theta).sin() / sn;
        [
            a[0] * wa + b[0] * wb,
            a[1] * wa + b[1] * wb,
            a[2] * wa + b[2] * wb,
            a[3] * wa + b[3] * wb,
        ]
    };
    let len = (out[0] * out[0] + out[1] * out[1] + out[2] * out[2] + out[3] * out[3])
        .sqrt()
        .max(1e-5);
    [out[0] / len, out[1] / len, out[2] / len, out[3] / len]
}

// ---------------------------------------------------------------------------
// GPU types & GLB scene structs
// ---------------------------------------------------------------------------
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct Vertex3d {
    pos: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
    joints: [u32; 4],
    weights: [f32; 4],
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct WitchUniforms {
    view_proj: Mat4,
    model: Mat4,
    base_color_factor: [f32; 4],
    params: [f32; 4],
    shadow_offset: [f32; 4],
    occlusion: [f32; 4],
    joints: [Mat4; MAX_JOINTS],
}

struct NodeData {
    parent: Option<usize>,
    base_t: [f32; 3],
    base_r: [f32; 4],
    base_s: [f32; 3],
}

enum TrackValues {
    Translation(Vec<[f32; 3]>),
    Rotation(Vec<[f32; 4]>),
    Scale(Vec<[f32; 3]>),
}

struct AnimChannel {
    node_idx: usize,
    times: Vec<f32>,
    values: TrackValues,
}

struct AnimClip {
    name_lower: String,
    duration: f32,
    channels: Vec<AnimChannel>,
}

struct Primitive3d {
    vb: wgpu::Buffer,
    ib: wgpu::Buffer,
    index_count: u32,
    uniform_buf: wgpu::Buffer,
    uniform_bg: wgpu::BindGroup,
    tex_bg: wgpu::BindGroup,
    has_texture: bool,
    base_color: [f32; 4],
    skin_joints: Vec<usize>,
    inverse_binds: Vec<Mat4>,
}

pub struct Witch3dRenderer {
    width: u32,
    height: u32,
    padded_bpr: u32,

    device: wgpu::Device,
    queue: wgpu::Queue,
    color_tex: wgpu::Texture,
    color_view: wgpu::TextureView,
    msaa: Option<wgpu::TextureView>,
    depth_view: wgpu::TextureView,
    readback: wgpu::Buffer,

    pipeline_main: wgpu::RenderPipeline,
    pipeline_shadow: wgpu::RenderPipeline,

    primitives: Vec<Primitive3d>,
    nodes: Vec<NodeData>,
    clips: Vec<AnimClip>,
    clip_idle: Option<usize>,
    clip_walk: Option<usize>,
    clip_sweep: Option<usize>,
    clip_lift: Option<usize>,
    clip_under: Option<usize>,

    norm_scale: f32,
    norm_offset: [f32; 3],
    anim_clock: f32,
    active_clip: Option<usize>,
    hagga: bool,
    clip_pivot: Option<usize>,
    legs: [Option<usize>; 8],
    tool_joints: [Option<usize>; 5],
    idle_joints: Vec<Mat4>,
    toe: Option<usize>,
    calf: Option<usize>,
    expression: [Option<usize>; 3],
    previous_frame: Vec<Mat4>,
    transition: Vec<Mat4>,
    blend: f32,
}

pub fn discover_witch_glb_path() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("witch.glb"));
            candidates.push(dir.join("assets").join("witch").join("witch.glb"));
        }
    }
    if let Some(app_dir) = crate::wallpaper::app_dir() {
        candidates.push(app_dir.join("witch.glb"));
    }
    candidates.push(PathBuf::from("assets").join("witch").join("witch.glb"));
    candidates.push(
        PathBuf::from("rug_rust")
            .join("assets")
            .join("witch")
            .join("witch.glb"),
    );
    candidates.into_iter().find(|p| p.is_file())
}

impl Witch3dRenderer {
    pub fn try_load(width: u32, height: u32) -> Option<Self> {
        Self::load(discover_witch_glb_path().as_deref(), width, height).ok()
    }

    pub fn load(path: Option<&std::path::Path>, width: u32, height: u32) -> Result<Self, String> {
        let (doc, buffers, images) = match path {
            Some(path) => gltf::import(path),
            None => gltf::import_slice(include_bytes!("../assets/witch/hagga.glb")),
        }
        .map_err(|e| format!("gltf import failed: {e}"))?;
        let hagga = path.is_none();
        let joint = |name: &str| {
            doc.nodes()
                .find(|n| n.name() == Some(name))
                .map(|n| n.index())
        };
        let legs = [
            "Boot1", "Boot-1", "Calf1", "Calf-1", "Thigh1", "Thigh-1", "Hem1", "Hem-1",
        ]
        .map(joint);
        let toe = joint("Boot1");
        let calf = joint("Calf1");
        let expression = ["Eyelids", "Jaw", "Brow"].map(joint);

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12 | wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))
        .or_else(|| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: None,
                force_fallback_adapter: true,
            }))
        })
        .ok_or_else(|| "No GPU/WARP adapter for Witch3D".to_string())?;

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("Witch3dDevice"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_defaults(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
            },
            None,
        ))
        .map_err(|e| format!("Witch3D device failed: {e}"))?;

        let format = wgpu::TextureFormat::Bgra8Unorm;
        let tex_size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let color_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Witch3dColor"),
            size: tex_size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let color_view = color_tex.create_view(&Default::default());
        let samples = if [format, wgpu::TextureFormat::Depth32Float]
            .iter()
            .all(|&f| {
                adapter
                    .get_texture_format_features(f)
                    .flags
                    .sample_count_supported(4)
            }) {
            4
        } else {
            1
        };
        let msaa = (samples > 1).then(|| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("Hagga MSAA"),
                    size: tex_size,
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        });
        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Witch3dDepth"),
            size: tex_size,
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth_tex.create_view(&Default::default());

        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = ((width * 4) + align - 1) / align * align;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Witch3dReadback"),
            size: (padded_bpr * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Witch3dUniformBGL"),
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
        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Witch3dTexBGL"),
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

        let init_u = WitchUniforms {
            view_proj: mat4_identity(),
            model: mat4_identity(),
            base_color_factor: [1.0; 4],
            params: [0.0, 0.0, 1.0, 0.0],
            shadow_offset: [0.22, 0.28, 0.34, 0.0],
            occlusion: [0.; 4],
            joints: [mat4_identity(); MAX_JOINTS],
        };

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        // 1x1 white fallback texture
        let white_bg = Self::upload_rgba_tex(
            &device,
            &queue,
            &tex_bgl,
            &sampler,
            1,
            1,
            &[255, 255, 255, 255],
        );

        let mut img_bgs: Vec<wgpu::BindGroup> = Vec::with_capacity(images.len());
        for im in &images {
            let rgba = Self::gltf_image_to_rgba8(im);
            let bg = Self::upload_rgba_tex(
                &device,
                &queue,
                &tex_bgl,
                &sampler,
                im.width.max(1),
                im.height.max(1),
                &rgba,
            );
            img_bgs.push(bg);
        }

        // Parse node hierarchy
        let mut nodes: Vec<NodeData> = doc
            .nodes()
            .map(|n| {
                let (t, r, s) = n.transform().decomposed();
                NodeData {
                    parent: None,
                    base_t: t,
                    base_r: r,
                    base_s: s,
                }
            })
            .collect();
        for n in doc.nodes() {
            let pid = n.index();
            for ch in n.children() {
                if let Some(slot) = nodes.get_mut(ch.index()) {
                    slot.parent = Some(pid);
                }
            }
        }

        // Parse mesh primitives & compute global bounding box for auto-normalization
        let mut primitives = Vec::new();
        let mut min_p = [f32::INFINITY; 3];
        let mut max_p = [f32::NEG_INFINITY; 3];

        for node in doc.nodes() {
            let Some(mesh) = node.mesh() else {
                continue;
            };
            let (skin_joints, inverse_binds) = if let Some(skin) = node.skin() {
                let j_ids: Vec<usize> = skin.joints().map(|j| j.index()).take(MAX_JOINTS).collect();
                let reader = skin.reader(|b| Some(&buffers[b.index()]));
                let ibms: Vec<Mat4> = reader
                    .read_inverse_bind_matrices()
                    .map(|it| it.take(MAX_JOINTS).collect())
                    .unwrap_or_else(|| vec![mat4_identity(); j_ids.len()]);
                (j_ids, ibms)
            } else {
                (Vec::new(), Vec::new())
            };

            for prim in mesh.primitives() {
                let reader = prim.reader(|b| Some(&buffers[b.index()]));
                let Some(positions_it) = reader.read_positions() else {
                    continue;
                };
                let positions: Vec<[f32; 3]> = positions_it.collect();
                let normals: Vec<[f32; 3]> = reader
                    .read_normals()
                    .map(|it| it.collect())
                    .unwrap_or_else(|| vec![[0.0, 1.0, 0.0]; positions.len()]);
                let uvs: Vec<[f32; 2]> = reader
                    .read_tex_coords(0)
                    .map(|c| c.into_f32().collect())
                    .unwrap_or_else(|| vec![[0.0, 0.0]; positions.len()]);
                let joints_u: Vec<[u32; 4]> = reader
                    .read_joints(0)
                    .map(|j| {
                        j.into_u16()
                            .map(|v| [v[0] as u32, v[1] as u32, v[2] as u32, v[3] as u32])
                            .collect()
                    })
                    .unwrap_or_else(|| vec![[0; 4]; positions.len()]);
                let weights_f: Vec<[f32; 4]> = reader
                    .read_weights(0)
                    .map(|w| w.into_f32().collect())
                    .unwrap_or_else(|| vec![[0.0; 4]; positions.len()]);

                for &p in &positions {
                    for k in 0..3 {
                        min_p[k] = min_p[k].min(p[k]);
                        max_p[k] = max_p[k].max(p[k]);
                    }
                }

                let verts: Vec<Vertex3d> = (0..positions.len())
                    .map(|i| Vertex3d {
                        pos: positions[i],
                        normal: normals.get(i).copied().unwrap_or([0.0, 1.0, 0.0]),
                        uv: uvs.get(i).copied().unwrap_or([0.0, 0.0]),
                        joints: joints_u.get(i).copied().unwrap_or([0; 4]),
                        weights: weights_f.get(i).copied().unwrap_or([0.0; 4]),
                    })
                    .collect();

                let indices: Vec<u32> = reader
                    .read_indices()
                    .map(|r| r.into_u32().collect())
                    .unwrap_or_else(|| (0..verts.len() as u32).collect());
                if verts.is_empty() || indices.is_empty() {
                    continue;
                }

                let mat = prim.material().pbr_metallic_roughness();
                let base_color = mat.base_color_factor();
                let (tex_bg, has_texture) = match mat.base_color_texture() {
                    Some(info) => {
                        let idx = info.texture().source().index();
                        if idx < img_bgs.len() {
                            (img_bgs[idx].clone(), true)
                        } else {
                            (white_bg.clone(), false)
                        }
                    }
                    None => (white_bg.clone(), false),
                };

                let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Witch3dVB"),
                    contents: bytemuck::cast_slice(&verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let ib = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Witch3dIB"),
                    contents: bytemuck::cast_slice(&indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
                let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Witch3dPrimUB"),
                    contents: bytemuck::bytes_of(&init_u),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                });
                let uniform_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("Witch3dPrimUBG"),
                    layout: &uniform_bgl,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform_buf.as_entire_binding(),
                    }],
                });

                primitives.push(Primitive3d {
                    vb,
                    ib,
                    index_count: indices.len() as u32,
                    uniform_buf,
                    uniform_bg,
                    tex_bg,
                    has_texture,
                    base_color,
                    skin_joints: skin_joints.clone(),
                    inverse_binds: inverse_binds.clone(),
                });
            }
        }

        if primitives.is_empty() {
            return Err("GLB contained no renderable mesh primitives".to_string());
        }

        let span_y = (max_p[1] - min_p[1]).max(0.01);
        let norm_scale = 1.0 / span_y;
        let center_x = (min_p[0] + max_p[0]) * 0.5;
        let center_z = (min_p[2] + max_p[2]) * 0.5;
        let norm_offset = [
            -center_x * norm_scale,
            -min_p[1] * norm_scale,
            -center_z * norm_scale,
        ];

        // Parse animation clips
        let mut clips = Vec::new();
        for anim in doc.animations() {
            let mut duration = 0.0f32;
            let mut channels = Vec::new();
            for ch in anim.channels() {
                let reader = ch.reader(|b| Some(&buffers[b.index()]));
                let Some(times_it) = reader.read_inputs() else {
                    continue;
                };
                let times: Vec<f32> = times_it.collect();
                if let Some(&last_t) = times.last() {
                    duration = duration.max(last_t);
                }
                let Some(outputs) = reader.read_outputs() else {
                    continue;
                };
                let values = match outputs {
                    gltf::animation::util::ReadOutputs::Translations(it) => {
                        TrackValues::Translation(it.collect())
                    }
                    gltf::animation::util::ReadOutputs::Rotations(r) => {
                        TrackValues::Rotation(r.into_f32().collect())
                    }
                    gltf::animation::util::ReadOutputs::Scales(it) => {
                        TrackValues::Scale(it.collect())
                    }
                    gltf::animation::util::ReadOutputs::MorphTargetWeights(_) => continue,
                };
                channels.push(AnimChannel {
                    node_idx: ch.target().node().index(),
                    times,
                    values,
                });
            }
            if !channels.is_empty() {
                clips.push(AnimClip {
                    name_lower: anim.name().unwrap_or("").to_lowercase(),
                    duration: duration.max(0.01),
                    channels,
                });
            }
        }

        let find_clip = |keys: &[&str]| {
            clips
                .iter()
                .position(|c| keys.iter().any(|k| c.name_lower.contains(k)))
        };
        let clip_idle = find_clip(&["idle", "stand", "breath"]).or_else(|| {
            if !clips.is_empty() {
                Some(0)
            } else {
                None
            }
        });
        let clip_walk = find_clip(&["walk", "stride", "run", "move"]);
        let clip_sweep = find_clip(&["sweep", "clean", "mop", "brush"]);
        let clip_lift = find_clip(&["lift", "kick", "raise", "foot"]);
        let clip_under = find_clip(&["under", "tuck", "push"]);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Witch3dShader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("witch_3d.wgsl").into()),
        });
        let v_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex3d>() as wgpu::BufferAddress,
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
                    format: wgpu::VertexFormat::Uint32x4,
                },
                wgpu::VertexAttribute {
                    offset: 48,
                    shader_location: 4,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Witch3dPipelineLayout"),
            bind_group_layouts: &[&uniform_bgl, &tex_bgl],
            push_constant_ranges: &[],
        });

        let pipeline_shadow = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Witch3dShadowPipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_shadow_3d"),
                buffers: &[v_layout.clone()],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_shadow_3d"),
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
                depth_compare: wgpu::CompareFunction::Less,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview: None,
            cache: None,
        });

        let pipeline_main = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Witch3dMainPipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_witch_3d"),
                buffers: &[v_layout],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_witch_3d"),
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
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview: None,
            cache: None,
        });

        Ok(Self {
            width,
            height,
            padded_bpr,
            device,
            queue,
            color_tex,
            color_view,
            msaa,
            depth_view,
            readback,
            pipeline_main,
            pipeline_shadow,
            primitives,
            nodes,
            idle_joints: Vec::new(),
            clip_pivot: clips.iter().position(|clip| clip.name_lower == "pivot"),
            legs,
            tool_joints: ["Broom", "Brush", "StrawEnds", "Hand1", "Hand-1"].map(joint),
            clips,
            clip_idle,
            clip_walk,
            clip_sweep,
            clip_lift,
            clip_under,
            norm_scale,
            norm_offset,
            anim_clock: 0.0,
            active_clip: clip_idle,
            hagga,
            toe,
            calf,
            expression,
            previous_frame: Vec::new(),
            transition: Vec::new(),
            blend: 1.,
        })
    }

    fn gltf_image_to_rgba8(im: &gltf::image::Data) -> Vec<u8> {
        let count = (im.width * im.height) as usize;
        match im.format {
            gltf::image::Format::R8G8B8A8 => im.pixels.clone(),
            gltf::image::Format::R8G8B8 => {
                let mut out = Vec::with_capacity(count * 4);
                for ch in im.pixels.chunks_exact(3) {
                    out.extend_from_slice(&[ch[0], ch[1], ch[2], 255]);
                }
                out
            }
            gltf::image::Format::R8G8 => {
                let mut out = Vec::with_capacity(count * 4);
                for ch in im.pixels.chunks_exact(2) {
                    out.extend_from_slice(&[ch[0], ch[0], ch[0], ch[1]]);
                }
                out
            }
            gltf::image::Format::R8 => {
                let mut out = Vec::with_capacity(count * 4);
                for &g in &im.pixels {
                    out.extend_from_slice(&[g, g, g, 255]);
                }
                out
            }
            _ => vec![255; count * 4],
        }
    }

    fn upload_rgba_tex(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> wgpu::BindGroup {
        let size = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        // Small on-screen faces and woven cloth need prefiltered texels.
        let levels = 1 + w.min(h).ilog2().min(6);
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Witch3dTex"),
            size,
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mut pixels = image::RgbaImage::from_raw(w, h, rgba.to_vec()).unwrap();
        for level in 0..levels {
            let (mw, mh) = (w >> level, h >> level);
            if level > 0 {
                pixels =
                    image::imageops::resize(&pixels, mw, mh, image::imageops::FilterType::Triangle);
            }
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &tex,
                    mip_level: level,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(mw * 4),
                    rows_per_image: Some(mh),
                },
                wgpu::Extent3d {
                    width: mw,
                    height: mh,
                    depth_or_array_layers: 1,
                },
            );
        }
        let view = tex.create_view(&Default::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Witch3dTexBG"),
            layout: bgl,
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

    fn sample_globals(&self, clip_idx: Option<usize>, t: f32) -> Vec<Mat4> {
        let n = self.nodes.len();
        let mut lt: Vec<[f32; 3]> = self.nodes.iter().map(|nd| nd.base_t).collect();
        let mut lr: Vec<[f32; 4]> = self.nodes.iter().map(|nd| nd.base_r).collect();
        let mut ls: Vec<[f32; 3]> = self.nodes.iter().map(|nd| nd.base_s).collect();

        if let Some(ci) = clip_idx.and_then(|i| self.clips.get(i)) {
            let ct = t.clamp(0., ci.duration);
            for ch in &ci.channels {
                if ch.node_idx >= n || ch.times.is_empty() {
                    continue;
                }
                let (k0, k1, f) = Self::find_keyframe(&ch.times, ct);
                match &ch.values {
                    TrackValues::Translation(v) => {
                        let a = v[k0.min(v.len() - 1)];
                        let b = v[k1.min(v.len() - 1)];
                        lt[ch.node_idx] = [
                            a[0] + (b[0] - a[0]) * f,
                            a[1] + (b[1] - a[1]) * f,
                            a[2] + (b[2] - a[2]) * f,
                        ];
                    }
                    TrackValues::Rotation(v) => {
                        let a = v[k0.min(v.len() - 1)];
                        let b = v[k1.min(v.len() - 1)];
                        lr[ch.node_idx] = quat_slerp(a, b, f);
                    }
                    TrackValues::Scale(v) => {
                        let a = v[k0.min(v.len() - 1)];
                        let b = v[k1.min(v.len() - 1)];
                        ls[ch.node_idx] = [
                            a[0] + (b[0] - a[0]) * f,
                            a[1] + (b[1] - a[1]) * f,
                            a[2] + (b[2] - a[2]) * f,
                        ];
                    }
                }
            }
        }

        let locals: Vec<Mat4> = (0..n).map(|i| mat4_from_trs(lt[i], lr[i], ls[i])).collect();
        let mut globals = vec![mat4_identity(); n];
        for i in 0..n {
            let mut m = locals[i];
            let mut cur = self.nodes[i].parent;
            let mut guard = 0;
            while let Some(p) = cur {
                if guard > 64 {
                    break;
                }
                m = mat4_mul(locals[p], m);
                cur = self.nodes[p].parent;
                guard += 1;
            }
            globals[i] = m;
        }
        globals
    }

    fn find_keyframe(times: &[f32], t: f32) -> (usize, usize, f32) {
        if times.len() == 1 || t <= times[0] {
            return (0, 0, 0.0);
        }
        let last = times.len() - 1;
        if t >= times[last] {
            return (last, last, 0.0);
        }
        for i in 0..last {
            if t >= times[i] && t <= times[i + 1] {
                let dt = (times[i + 1] - times[i]).max(1e-5);
                return (i, i + 1, ((t - times[i]) / dt).clamp(0.0, 1.0));
            }
        }
        (last, last, 0.0)
    }

    /// Renders the real 3D witch rotated at `yaw_rad` directly into the caller's premultiplied BGRA DIB buffer.
    #[allow(clippy::too_many_arguments)]
    pub fn render_into_bgra(
        &mut self,
        dst_bgra: &mut [u8],
        ctrl: &BroomController,
        yaw_rad: f32,
        tilt_rad: f32,
        bob_y_px: f32,
        target_height_px: f32,
        dt: f32,
    ) {
        let pose = ctrl.pose;
        self.anim_clock += dt.clamp(0.002, 0.05);
        let desired_clip = match pose {
            WitchPose::Idle => self.clip_idle,
            WitchPose::Walk1 | WitchPose::Walk2 | WitchPose::Walk3 | WitchPose::Walk4 => {
                self.clip_walk.or(self.clip_idle)
            }
            WitchPose::Sweep1 | WitchPose::Sweep2 | WitchPose::Sweep3 | WitchPose::Sweep4 => {
                self.clip_sweep.or(self.clip_idle)
            }
            WitchPose::Lift1 | WitchPose::Lift2 => self.clip_lift.or(self.clip_idle),
            WitchPose::Under1 | WitchPose::Under2 | WitchPose::Under3 => {
                self.clip_under.or(self.clip_sweep).or(self.clip_idle)
            }
        };
        let desired_clip = if ctrl.view_yaw.is_some() && self.hagga {
            self.clips
                .iter()
                .position(|clip| clip.name_lower == "portrait")
                .or(desired_clip)
        } else {
            desired_clip
        };
        if desired_clip != self.active_clip {
            self.transition.clone_from(&self.previous_frame);
            self.blend = 0.;
            self.active_clip = desired_clip;
            self.anim_clock = 0.0;
        }

        let duration = desired_clip.map(|i| self.clips[i].duration).unwrap_or(1.);
        let clock = match pose {
            WitchPose::Idle => self.anim_clock % duration,
            WitchPose::Walk1 | WitchPose::Walk2 | WitchPose::Walk3 | WitchPose::Walk4 => {
                ctrl.stride * duration
            }
            WitchPose::Lift1 | WitchPose::Lift2 => ctrl.lift_fraction * duration,
            _ => ctrl.stroke * duration,
        };
        let mut globals = self.sample_globals(desired_clip, clock);
        // The push and the stride have independent clocks. Overlay the
        // distance-driven leg cycle without disturbing the hands or contact.
        if self.hagga
            && ctrl.view_yaw.is_none()
            && (desired_clip == self.clip_walk || desired_clip == self.clip_sweep)
        {
            if let Some(walk) = self.clip_walk {
                if self.idle_joints.is_empty() {
                    self.idle_joints = self.sample_globals(self.clip_idle, 0.);
                }
                let resting = &self.idle_joints;
                let steps = (desired_clip != self.clip_walk).then(|| {
                    self.sample_globals(Some(walk), ctrl.stride * self.clips[walk].duration)
                });
                let weight = ctrl.step_weight;
                for (i, idx) in self.legs.iter().enumerate() {
                    let Some(j) = *idx else {
                        continue;
                    };
                    let base = resting[j];
                    let mut target = steps.as_ref().map_or(globals[j], |frames| frames[j]);
                    // Foreshorten the step as she moves up/down the screen.
                    if i < 6 {
                        target[3][0] = base[3][0] + (target[3][0] - base[3][0]) * ctrl.step_forward;
                    }
                    if i >= 6 && desired_clip == self.clip_sweep {
                        // Keep the loaded sweep's drape and add delayed knee movement.
                        for k in 0..3 {
                            globals[j][3][k] += (target[3][k] - base[3][k]) * weight;
                        }
                    } else {
                        globals[j] = base;
                        mix_transform(&mut globals[j], &target, weight);
                    }
                }
                if desired_clip == self.clip_sweep {
                    let phase = std::f32::consts::TAU * ctrl.stride;
                    let rise = weight * 0.011 * phase.sin().powi(2);
                    for (j, m) in globals.iter_mut().enumerate() {
                        if !self.legs.contains(&Some(j)) && !self.tool_joints.contains(&Some(j)) {
                            m[3][1] += rise;
                        }
                    }
                }
            }
        }
        // Blend the outgoing skeleton into the new pose during anticipation.
        // Finish before the loaded part of the stroke.
        self.blend = (self.blend + dt / 0.096).min(1.);
        if self.blend < 1. {
            let f = self.blend * self.blend * (3. - 2. * self.blend);
            for (m, old) in globals.iter_mut().zip(&self.transition) {
                mix_transform(m, old, 1. - f);
            }
        }
        // Meet at a frontal stance with the broom centered, then transfer
        // support to the opposite side before the next stride.
        let pivot = if ctrl.view_yaw.is_none() && self.hagga {
            ctrl.pivot
        } else {
            0.
        };
        let turn = (1. - (2. * pivot - 1.).abs()).clamp(0., 1.);
        let turn = turn * turn * (3. - 2. * turn);
        if turn > 0. && self.clip_pivot.is_some() {
            let centered = self.sample_globals(self.clip_pivot, 0.);
            for (m, center) in globals.iter_mut().zip(centered.iter()) {
                mix_transform(m, center, turn);
            }
        }
        // Retain the corrected ankle when blending from the lift to rest.
        self.previous_frame.clone_from(&globals);
        let h = target_height_px.max(80.);
        let aspect = self.width as f32 / self.height as f32;
        let view_h = self.height as f32 / h;
        let half_w = view_h * aspect * 0.5;
        let bottom = -((self.height as f32 - 364.).min(56.)) / h;
        let view_proj = mat4_ortho(-half_w, half_w, bottom, bottom + view_h, -4., 4.);
        let mut clip = [0.; 4];
        let model = if self.hagga {
            let dir = ctrl.direction();
            let t = ctrl.anim_time;
            // A small nod on interaction leaves both boots and the broom grounded.
            if pose == WitchPose::Idle && ctrl.poke_bounce > 0. && ctrl.view_yaw.is_none() {
                let nod = (ctrl.poke_bounce * std::f32::consts::PI).sin() * 0.012;
                for (j, m) in globals.iter_mut().enumerate() {
                    if !self.legs.contains(&Some(j)) && !self.tool_joints.contains(&Some(j)) {
                        m[3][1] -= nod * (m[3][1] - 0.46).max(0.) * 2.;
                    }
                }
            }
            let blink = (1. - ((t % 3.65) - 2.56).abs() / 0.092).max(0.);
            let talking = ctrl
                .active_speech_animated()
                .map_or(0., |(_, a, elapsed, _)| a * (elapsed * 14.).sin().abs());
            let brow = if ctrl.is_hovered {
                0.006
            } else {
                talking * 0.002
            };
            for (joint, dy) in self
                .expression
                .iter()
                .zip([-0.010 * blink, -0.004 * talking, brow])
            {
                if let Some(j) = joint {
                    globals[*j][3][1] += dy;
                }
            }
            let mut contact = ctrl.lip.map(|(x, y)| {
                let dx = (x - ctrl.witch_x) * dir / h;
                let dy = (ctrl.witch_y - y) / h;
                if ctrl.phase == BroomPhase::SweepUnderRug {
                    clip = [dx, dy, dir, 1.];
                }
                [dx - 0.093, (dy + 0.018).max(0.034)]
            });
            if ctrl.foot_return > 0. && pose == WitchPose::Lift1 {
                let r = ctrl.foot_return;
                contact = Some([
                    0.196 - 0.148 * r,
                    0.034 + 0.032 * (r * std::f32::consts::PI).sin(),
                ]);
            }
            // Sole follows the projected fabric, independent of the grounded leg.
            if let (Some(ankle), Some(j)) = (contact, self.toe) {
                if let Some(calf) = self.calf {
                    // The calf's local Y axis runs from knee to ankle.
                    for k in 0..2 {
                        globals[calf][1][k] = ankle[k] - globals[calf][3][k];
                    }
                }
                globals[j][3][0] = ankle[0];
                globals[j][3][1] = ankle[1];
                self.previous_frame[j] = globals[j];
                if let Some(calf) = self.calf {
                    self.previous_frame[calf] = globals[calf];
                }
            }
            if ctrl.view_yaw.is_some() {
                mat4_rot_y(yaw_rad)
            } else {
                // Breathing belongs to the chest. Never bob both soles off the floor.
                let side = if pivot > 0.5 { -dir } else { dir };
                mat4_mul(mat4_scale(side, 1., 1.), mat4_rot_y(-0.68 * turn))
            }
        } else {
            let norm = mat4_mul(
                mat4_translate(
                    self.norm_offset[0],
                    self.norm_offset[1],
                    self.norm_offset[2],
                ),
                mat4_scale(self.norm_scale, self.norm_scale, self.norm_scale),
            );
            mat4_mul(
                mat4_translate(0., -bob_y_px / h, 0.),
                mat4_mul(mat4_rot_y(yaw_rad), mat4_mul(mat4_rot_z(tilt_rad), norm)),
            )
        };

        // Upload per-primitive uniforms first so every draw reads its own exact matrices & material
        for prim in &self.primitives {
            let mut joints_arr = [mat4_identity(); MAX_JOINTS];
            let has_skin = !prim.skin_joints.is_empty();
            if has_skin {
                for (i, &node_idx) in prim.skin_joints.iter().enumerate().take(MAX_JOINTS) {
                    let g = globals.get(node_idx).copied().unwrap_or_else(mat4_identity);
                    let ibm = prim
                        .inverse_binds
                        .get(i)
                        .copied()
                        .unwrap_or_else(mat4_identity);
                    joints_arr[i] = mat4_mul(g, ibm);
                }
            }
            let u = WitchUniforms {
                view_proj,
                model,
                base_color_factor: prim.base_color,
                params: [
                    if prim.has_texture { 1.0 } else { 0.0 },
                    if has_skin { 1.0 } else { 0.0 },
                    1.0,
                    0.0,
                ],
                shadow_offset: [0.13, 0.28, 0.26, 0.0],
                occlusion: clip,
                joints: joints_arr,
            };
            self.queue
                .write_buffer(&prim.uniform_buf, 0, bytemuck::bytes_of(&u));
        }

        // Single clean render pass: shadow first, then lit 3D mesh with depth test
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Witch3dEncoder"),
            });
        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Witch3dPass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: self.msaa.as_ref().unwrap_or(&self.color_view),
                    resolve_target: self.msaa.as_ref().map(|_| &self.color_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            for pipeline in [&self.pipeline_shadow, &self.pipeline_main] {
                rpass.set_pipeline(pipeline);
                for prim in &self.primitives {
                    rpass.set_bind_group(0, &prim.uniform_bg, &[]);
                    rpass.set_bind_group(1, &prim.tex_bg, &[]);
                    rpass.set_vertex_buffer(0, prim.vb.slice(..));
                    rpass.set_index_buffer(prim.ib.slice(..), wgpu::IndexFormat::Uint32);
                    rpass.draw_indexed(0..prim.index_count, 0, 0..1);
                }
            }
        }

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.color_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded_bpr),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        self.queue.submit(std::iter::once(encoder.finish()));

        let slice = self.readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = self.device.poll(wgpu::Maintain::Wait);
        {
            let mapped = slice.get_mapped_range();
            let row_bytes = (self.width * 4) as usize;
            let padded = self.padded_bpr as usize;
            for y in 0..(self.height as usize) {
                let src = &mapped[y * padded..y * padded + row_bytes];
                let dst = &mut dst_bgra[y * row_bytes..(y + 1) * row_bytes];
                dst.copy_from_slice(src);
            }
        }
        self.readback.unmap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mat4_ortho_maps_depth_to_wgpu_unit_range() {
        let m = mat4_ortho(-1.0, 1.0, -1.0, 1.0, -4.0, 4.0);
        let z_for = |z: f32| m[2][2] * z + m[3][2];
        assert!(
            (z_for(4.0) - 0.0).abs() < 1e-5,
            "front plane should map to z=0"
        );
        assert!(
            (z_for(0.0) - 0.5).abs() < 1e-5,
            "center should map to z=0.5"
        );
        assert!(
            (z_for(-4.0) - 1.0).abs() < 1e-5,
            "back plane should map to z=1"
        );
    }

    #[test]
    fn witch_3d_wgsl_parses_cleanly() {
        let src = include_str!("witch_3d.wgsl");
        let module =
            wgpu::naga::front::wgsl::parse_str(src).expect("witch_3d.wgsl must parse cleanly");
        let mut validator = wgpu::naga::valid::Validator::new(
            wgpu::naga::valid::ValidationFlags::all(),
            wgpu::naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .expect("witch_3d.wgsl must validate cleanly");
    }
}
