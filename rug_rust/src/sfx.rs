//! Zero-asset procedural Win32 sound effects (straw broom swish, foot-lift rustle, carpet drop thump).
//! Synthesizes crisp 22.05 kHz mono 16-bit PCM WAV buffers in memory and plays them asynchronously via `winmm`.

const SAMPLE_RATE: u32 = 22_050;
const SND_ASYNC: u32 = 0x0001;
const SND_NODEFAULT: u32 = 0x0002;
const SND_MEMORY: u32 = 0x0004;

#[link(name = "winmm")]
extern "system" {
    fn PlaySoundW(psz_sound: *const u16, hmod: isize, fdw_sound: u32) -> i32;
}

pub struct BroomSfx {
    swish_a: Vec<u8>,
    swish_b: Vec<u8>,
    foot_lift: Vec<u8>,
    rug_thump: Vec<u8>,
    step: Vec<u8>,
    tap: Vec<u8>,
}

fn encode_wav_i16(samples: &[i16]) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36 + data_bytes;
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_size.to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    buf.extend_from_slice(&1u16.to_le_bytes()); // Mono
    buf.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    buf.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // Byte rate
    buf.extend_from_slice(&2u16.to_le_bytes()); // Block align
    buf.extend_from_slice(&16u16.to_le_bytes()); // Bits per sample
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        buf.extend_from_slice(&s.to_le_bytes());
    }
    buf
}

fn synth_swish(duration_sec: f32, seed: u32, bright: f32, volume: f32) -> Vec<u8> {
    let n = (duration_sec * SAMPLE_RATE as f32) as usize;
    let mut rng = seed;
    let mut lp1 = 0.0f32;
    let mut lp2 = 0.0f32;
    let mut prev = 0.0f32;
    let mut out = Vec::with_capacity(n);

    for i in 0..n {
        let t = i as f32 / n.max(1) as f32;
        // Fast attack, soft bristle sweep belly, gentle tail
        let env = (t * std::f32::consts::PI).sin().powf(1.35) * (1.0 - t * 0.25);

        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        let white = (rng as f32 / u32::MAX as f32) * 2.0 - 1.0;

        // Band-pass straw-bristle noise sweeping subtly upward then downward
        let cutoff = (0.14 + bright * 0.16 * (t * std::f32::consts::PI).sin()).clamp(0.06, 0.55);
        lp1 += (white - lp1) * cutoff;
        let hp = lp1 - prev;
        prev = lp1;
        lp2 += (hp - lp2) * 0.42;

        let sample = (lp2 * env * volume * 3.4).clamp(-0.92, 0.92);
        out.push((sample * 32767.0) as i16);
    }
    encode_wav_i16(&out)
}

fn synth_rug_thump(duration_sec: f32, volume: f32) -> Vec<u8> {
    let n = (duration_sec * SAMPLE_RATE as f32) as usize;
    let mut phase = 0.0f32;
    let mut rng = 0x51F7_3A2Du32;
    let mut lp = 0.0f32;
    let mut out = Vec::with_capacity(n);

    for i in 0..n {
        let sec = i as f32 / SAMPLE_RATE as f32;
        // Heavy wool carpet slap: pitch drops 104 Hz -> 42 Hz rapidly + soft dust puff noise
        let freq = 42.0 + 62.0 * (-sec * 18.0).exp();
        phase += freq * std::f32::consts::TAU / SAMPLE_RATE as f32;
        let body = phase.sin() * (-sec * 10.5).exp();

        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        let white = (rng as f32 / u32::MAX as f32) * 2.0 - 1.0;
        lp += (white - lp) * 0.18;
        let slap = lp * (-sec * 24.0).exp() * 0.55;

        let attack = (sec / 0.008).min(1.0);
        let sample = ((body * 0.78 + slap) * attack * volume).clamp(-0.95, 0.95);
        out.push((sample * 32767.0) as i16);
    }
    encode_wav_i16(&out)
}

impl Default for BroomSfx {
    fn default() -> Self {
        Self::new()
    }
}

impl BroomSfx {
    pub fn new() -> Self {
        Self {
            swish_a: synth_swish(0.24, 0xA12B_C34D, 1.0, 0.28),
            swish_b: synth_swish(0.22, 0x9182_7364, 1.25, 0.26),
            foot_lift: synth_swish(0.18, 0x44FE_1231, 0.55, 0.16),
            rug_thump: synth_rug_thump(0.32, 0.42),
            step: synth_rug_thump(0.095, 0.12),
            tap: synth_swish(0.065, 0x9721, 1.8, 0.15),
        }
    }

    fn play_buf(wav: &[u8]) {
        unsafe {
            let _ = PlaySoundW(
                wav.as_ptr() as *const u16,
                0,
                SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
            );
        }
    }

    pub fn play_swish(&self, friction: f32) {
        Self::play_buf(if friction < 5. {
            &self.swish_b
        } else {
            &self.swish_a
        });
    }

    pub fn play_step(&self) {
        Self::play_buf(&self.step);
    }

    pub fn play_tap(&self) {
        Self::play_buf(&self.tap);
    }

    pub fn play_foot_lift(&self) {
        Self::play_buf(&self.foot_lift);
    }

    pub fn play_rug_thump(&self) {
        Self::play_buf(&self.rug_thump);
    }
}
