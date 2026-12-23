//! Photographic character poses. Asset coordinates are normalized to the
//! same standing height so that the cloth and controller share a floor.
use crate::broom::{stroke_extension, BroomController, BroomPhase};
use image::RgbaImage;
use serde::Deserialize;

pub const ANCHOR_X: f32 = 270.;
pub const ANCHOR_Y: f32 = 364.;

#[derive(Clone, Copy, Debug, Default, Deserialize)]
struct Point {
    x: f32,
    y: f32,
}

impl Point {
    fn mix(self, other: Self, t: f32) -> Self {
        Self {
            x: self.x + (other.x - self.x) * t,
            y: self.y + (other.y - self.y) * t,
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
struct Frame {
    rect: [u32; 4],
    grip: Option<Point>,
    toe: Option<Point>,
    eye: Option<Point>,
    mouth: Option<Point>,
}

#[derive(Deserialize)]
struct Atlas {
    stand: Vec<Frame>,
    turn: Vec<Frame>,
    walk: Vec<Frame>,
    sweep: Vec<Frame>,
    lift: Vec<Frame>,
    under: Vec<Frame>,
}

pub struct HaggaSprite {
    pixels: RgbaImage,
    brush: RgbaImage,
    atlas: Atlas,
    view: f32,
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn nearest(frames: &[Frame], proportion: f32, loops: bool) -> Frame {
    if loops {
        frames[((proportion * frames.len() as f32).round() as usize) % frames.len()]
    } else {
        frames[(proportion.clamp(0., 1.) * (frames.len() - 1) as f32).round() as usize]
    }
}

impl HaggaSprite {
    pub fn new() -> Self {
        let atlas: Atlas = serde_json::from_str(include_str!("../assets/witch/hagga-photo.json"))
            .expect("bundled Hagga frame metadata");
        let pixels = load_premultiplied(include_bytes!("../assets/witch/hagga-photo.webp"));
        let brush = load_premultiplied(include_bytes!("../assets/witch/hagga-brush.png"));
        Self {
            pixels,
            brush,
            atlas,
            view: 1.,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        buf: &mut [u8],
        width: usize,
        height: usize,
        ctrl: &BroomController,
        center: (f32, f32),
        scale: f32,
        dt: f32,
    ) {
        buf.fill(0);
        let (cx, cy) = center;
        let dir = ctrl.direction();
        let shade_width = 0.224 * scale;
        for y in (cy - 0.065 * scale).max(0.) as usize..((cy + 0.09 * scale) as usize).min(height) {
            for x in (cx - shade_width).max(0.) as usize..((cx + shade_width) as usize).min(width) {
                let dx = (x as f32 - cx) / shade_width;
                let dy = (y as f32 - cy - 0.013 * scale) / (0.065 * scale);
                let shadow = (1. - dx * dx - dy * dy).max(0.);
                buf[(y * width + x) * 4 + 3] = (92. * shadow * shadow) as u8;
            }
        }

        let inspecting = ctrl.view_yaw.is_some();
        let base_view = if ctrl.facing_right { 1. } else { 7. };
        let target_view = ctrl
            .view_yaw
            .map_or(base_view, |y| (y + 0.68) / std::f32::consts::FRAC_PI_4);
        // Move through neighboring photographs during a turn. Use the
        // shortest path around front/back, including the 7 -> 0 seam.
        let delta = (target_view - self.view + 4.).rem_euclid(8.) - 4.;
        self.view = (self.view + delta.clamp(-dt * 10., dt * 10.)).rem_euclid(8.);
        let pose = ctrl.phase;
        let lift = matches!(
            pose,
            BroomPhase::LiftRugWithFoot | BroomPhase::LowerFootAndDrop
        );
        let under = pose == BroomPhase::SweepUnderRug;
        let sweeping = pose == BroomPhase::SweepIconToRug;
        let walking = matches!(
            pose,
            BroomPhase::WalkToIcon | BroomPhase::ApproachRugEdge | BroomPhase::WalkBackToRug
        );
        let turned = (self.view - base_view + 4.).rem_euclid(8.) - 4.;
        let use_stand = inspecting || ctrl.pivot > 0.;
        let work = stroke_extension(ctrl.stroke);
        let (frame, flip) = if use_stand {
            (nearest(&self.atlas.turn, self.view / 8., true), 1.)
        } else if sweeping {
            (nearest(&self.atlas.sweep, work, false), dir)
        } else if under {
            (nearest(&self.atlas.under, work, false), dir)
        } else if lift {
            let reach = ctrl
                .lift_fraction
                .max(if ctrl.lip.is_some() { 0.16 } else { 0. });
            let reach = if ctrl.foot_return > 0. {
                reach.max((1. - ctrl.foot_return) * 0.36)
            } else {
                reach
            };
            (nearest(&self.atlas.lift, reach, false), dir)
        } else if walking && ctrl.step_weight > 0.12 {
            (nearest(&self.atlas.walk, ctrl.stride, true), dir)
        } else {
            (
                nearest(
                    &self.atlas.stand,
                    if turned.abs() > 0.1 {
                        self.view / 8.
                    } else {
                        base_view / 8.
                    },
                    true,
                ),
                1.,
            )
        };
        let motion = ctrl.anim_time;
        let effort = if sweeping { ctrl.step_weight } else { 0. };
        let gait = ctrl.stride * std::f32::consts::TAU;
        let sway = 0.014 * effort * gait.sin() + if walking { 0.008 * gait.sin() } else { 0. };
        let breath = 0.0035 * (motion * 2.5).sin() - 0.013 * effort * gait.sin().powi(2);
        let nod = 0.012 * (ctrl.poke_bounce * std::f32::consts::PI).sin();
        let blink = (1. - ((motion % 3.8) - 2.42).abs() / 0.078).max(0.);
        let speech = ctrl
            .active_speech_animated()
            .map_or(0., |(_, alpha, time, _)| {
                alpha * ((time * 15.4).sin() * (time * 3.9).cos()).abs()
            });
        let lip = ctrl.lip.map(|(x, y)| Point {
            x: dir * (x - ctrl.witch_x) / scale,
            y: (y - ctrl.witch_y) / scale,
        });
        if let Some(grip) = frame.grip {
            let (x, y) = ctrl.broom_tip_pos();
            let tip = Point {
                x: dir * (x - ctrl.witch_x) / scale,
                y: (y - ctrl.witch_y) / scale,
            };
            self.draw_brush(
                buf,
                width,
                height,
                center,
                scale,
                dir,
                Point {
                    x: grip.x,
                    y: grip.y + breath * 0.65,
                },
                tip,
                if under { lip } else { None },
            );
        }

        let [left, top, cell_width, cell_height] = frame.rect;
        let x0 = (cx - 0.67 * scale).max(0.) as usize;
        let x1 = ((cx + 0.67 * scale).ceil() as usize).min(width);
        let y0 = (cy - 1.05 * scale).max(0.) as usize;
        let y1 = ((cy + 0.11 * scale).ceil() as usize).min(height);
        let target_toe = frame
            .toe
            .zip(lip)
            .map(|(toe, target)| toe.mix(target, 0.86));
        for y in y0..y1 {
            let local_y = (y as f32 + 0.5 - cy) / scale;
            let upper = smooth((-local_y - 0.28) / 0.66);
            let hem = smooth((local_y + 0.65) / 0.53) * (1. - smooth((local_y + 0.12) / 0.14));
            for x in x0..x1 {
                let local_x = flip * (x as f32 + 0.5 - cx) / scale;
                let mut point = Point {
                    x: local_x - hem * sway,
                    y: local_y - upper * (breath + nod),
                };
                if let (Some(toe), Some(target)) = (frame.toe, target_toe) {
                    let weight = compact_weight(point, target, 0.20, 0.25);
                    point.x -= (target.x - toe.x).clamp(-0.12, 0.12) * weight;
                    point.y -= (target.y - toe.y).clamp(-0.14, 0.14) * weight;
                }
                if let Some(eye) = frame.eye {
                    point.y -= 0.009 * blink * compact_weight(point, eye, 0.050, 0.018);
                }
                if let Some(mouth) = frame.mouth {
                    let w = compact_weight(point, mouth, 0.022, 0.018);
                    point.y -= 0.007 * speech * w;
                }
                let u = 122. + point.x * 320.;
                let v = 326. + point.y * 320.;
                if u < 0. || v < 0. || u >= (cell_width - 1) as f32 || v >= (cell_height - 1) as f32
                {
                    continue;
                }
                let mut pixel = sample(&self.pixels, left as f32 + u, top as f32 + v);
                if let Some(mouth) = frame.mouth {
                    let shadow = 1. - 0.53 * speech * compact_weight(point, mouth, 0.017, 0.007);
                    for c in &mut pixel[..3] {
                        *c *= shadow;
                    }
                }
                composite(buf, (y * width + x) * 4, pixel);
            }
        }
    }

    // Rotate and scale the photographed straw below the grip so the point
    // used by icon collisions is also the visible contact point.
    #[allow(clippy::too_many_arguments)]
    fn draw_brush(
        &self,
        buf: &mut [u8],
        width: usize,
        height: usize,
        (cx, cy): (f32, f32),
        scale: f32,
        dir: f32,
        grip: Point,
        tip: Point,
        lip: Option<Point>,
    ) {
        let dx = tip.x - grip.x;
        let dy = tip.y - grip.y;
        let length = dx.hypot(dy).max(0.08);
        let axis_x = dx / length;
        let axis_y = dy / length;
        let radius = 0.116;
        let min_x = cx + (grip.x * dir).min(tip.x * dir) * scale - radius * scale;
        let max_x = cx + (grip.x * dir).max(tip.x * dir) * scale + radius * scale;
        let max_y = cy + (tip.y.max(grip.y) + radius) * scale;
        let min_y = cy + (tip.y.min(grip.y) - radius * 0.5) * scale;
        for y in min_y.max(0.) as usize..(max_y.ceil() as usize).min(height) {
            for x in min_x.max(0.) as usize..(max_x.ceil() as usize).min(width) {
                let p = Point {
                    x: dir * (x as f32 + 0.5 - cx) / scale,
                    y: (y as f32 + 0.5 - cy) / scale,
                };
                if lip.is_some_and(|edge| p.x > (edge.x - 0.045).max(0.28) && p.y > edge.y - 0.055)
                {
                    continue;
                }
                let along = ((p.x - grip.x) * axis_x + (p.y - grip.y) * axis_y) / length;
                let side = (p.x - grip.x) * axis_y - (p.y - grip.y) * axis_x;
                if !(-0.015..=1.035).contains(&along) || side.abs() >= radius {
                    continue;
                }
                let u = (0.5 + 0.49 * side / radius) * (self.brush.width() - 1) as f32;
                let v = along.clamp(0., 1.) * (self.brush.height() - 1) as f32;
                composite(buf, (y * width + x) * 4, sample(&self.brush, u, v));
            }
        }
    }
}

fn compact_weight(point: Point, center: Point, rx: f32, ry: f32) -> f32 {
    let d = ((point.x - center.x) / rx).powi(2) + ((point.y - center.y) / ry).powi(2);
    (1. - d).max(0.).powi(2)
}

fn load_premultiplied(bytes: &[u8]) -> RgbaImage {
    let mut image = image::load_from_memory(bytes)
        .expect("bundled Hagga image")
        .into_rgba8();
    for pixel in image.pixels_mut() {
        for i in 0..3 {
            pixel[i] = (u16::from(pixel[i]) * u16::from(pixel[3]) / 255) as u8;
        }
    }
    image
}

fn sample(image: &RgbaImage, x: f32, y: f32) -> [f32; 4] {
    let (u, v) = (x as u32, y as u32);
    let (tx, ty) = (x.fract(), y.fract());
    let right = (u + 1).min(image.width() - 1);
    let bottom = (v + 1).min(image.height() - 1);
    let a = image.get_pixel(u, v);
    let b = image.get_pixel(right, v);
    let c = image.get_pixel(u, bottom);
    let d = image.get_pixel(right, bottom);
    std::array::from_fn(|i| {
        (a[i] as f32 * (1. - tx) + b[i] as f32 * tx) * (1. - ty)
            + (c[i] as f32 * (1. - tx) + d[i] as f32 * tx) * ty
    })
}

fn composite(buf: &mut [u8], index: usize, rgba: [f32; 4]) {
    if rgba[3] < 0.5 {
        return;
    }
    let inverse_alpha = 1. - rgba[3] / 255.;
    for (i, component) in [2, 1, 0, 3].into_iter().enumerate() {
        buf[index + i] =
            (rgba[component] + inverse_alpha * f32::from(buf[index + i])).min(255.) as u8;
    }
}
