//! Small summed-area buffer for the speech capsule. Costs O(width × height)
//! even with a wide, spatially varying blur. No window or disk access here.
#[derive(Default)]
pub struct Frost {
    sums: Vec<[u32; 3]>,
    width: usize,
    height: usize,
}

impl Frost {
    pub fn sample(&mut self, bgra: &[u8], stride: usize, width: usize, height: usize) {
        self.width = width;
        self.height = height;
        let pitch = width + 1;
        self.sums.resize(pitch * (height + 1), [0; 3]);
        self.sums[..pitch].fill([0; 3]);
        for y in 0..height {
            let mut row = [0u32; 3];
            self.sums[(y + 1) * pitch] = [0; 3];
            for x in 0..width {
                let above = self.sums[y * pitch + x + 1];
                let i = (y * stride + x) * 4;
                for c in 0..3 {
                    row[c] += u32::from(bgra[i + 2 - c]);
                    self.sums[(y + 1) * pitch + x + 1][c] = above[c] + row[c];
                }
            }
        }
    }

    pub fn refract(&self, x: f32, y: f32) -> [f32; 3] {
        let half = self.height as f32 * 0.5;
        let mid = x.clamp(half, self.width as f32 - half);
        let (nx, ny) = ((x - mid) / half, (y - half) / half);
        let r2 = (nx * nx + ny * ny).min(1.);
        // Bend samples inward at the rim; frost the centre more strongly.
        let offset = 8. * r2 * r2;
        let radius = 2. + 6. * (1. - r2);
        let sx = x - nx * offset;
        let sy = y - ny * offset;
        let x0 = (sx - radius).max(0.) as usize;
        let x1 = ((sx + radius).ceil() as usize).min(self.width);
        let y0 = (sy - radius).max(0.) as usize;
        let y1 = ((sy + radius).ceil() as usize).min(self.height);
        let at = |x, y| self.sums[y * (self.width + 1) + x];
        let n = ((x1 - x0) * (y1 - y0)) as f32;
        std::array::from_fn(|c| {
            let sum = at(x0, y0)[c] + at(x1, y1)[c] - at(x0, y1)[c] - at(x1, y0)[c];
            sum as f32 / n
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blur_preserves_flat_colour_across_resizes_and_ignores_padding() {
        let mut frost = Frost::default();
        for w in [180, 92, 202] {
            let mut data = vec![255; 240 * 46 * 4];
            for y in 0..46 {
                for x in 0..w {
                    let i = (y * 240 + x) * 4;
                    data[i..i + 4].copy_from_slice(&[8, 16, 35, 0]);
                }
            }
            frost.sample(&data, 240, w, 46);
            for x in 0..w {
                for y in 0..46 {
                    assert_eq!(frost.refract(x as f32, y as f32), [35., 16., 8.]);
                }
            }
        }
    }
    #[test]
    fn blends_both_sides_of_an_edge() {
        let mut frost = Frost::default();
        let mut data = vec![0; 100 * 46 * 4];
        for y in 0..46 {
            data[(y * 100 + 50) * 4..(y + 1) * 400].fill(255);
        }
        frost.sample(&data, 100, 100, 46);
        assert_eq!(frost.refract(50., 23.), [127.5; 3]);
    }
}
