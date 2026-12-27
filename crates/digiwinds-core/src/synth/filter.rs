//! Zero-delay-feedback (TPT) state-variable filter: LP / HP / BP / Notch / Off.
//!
//! Stable at any cutoff and safe to retune every control block.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterMode {
    LowPass,
    HighPass,
    BandPass,
    Notch,
    Off,
}

impl FilterMode {
    pub fn from_stored(value: u8) -> Self {
        match value {
            1 => Self::HighPass,
            2 => Self::BandPass,
            3 => Self::Notch,
            4 => Self::Off,
            _ => Self::LowPass,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SvfCoeffs {
    a1: f32,
    a2: f32,
    a3: f32,
    k: f32,
    pub mode: FilterMode,
}

impl SvfCoeffs {
    pub const OFF: Self = Self { a1: 1.0, a2: 0.0, a3: 0.0, k: 1.0, mode: FilterMode::Off };

    pub fn new(cutoff_hz: f32, q: f32, sample_rate: f32, mode: FilterMode) -> Self {
        if matches!(mode, FilterMode::Off) {
            return Self::OFF;
        }
        let sr = sample_rate.max(1.0);
        let fc = cutoff_hz.clamp(10.0, sr * 0.49);
        let g = (std::f32::consts::PI * fc / sr).tan();
        let k = 1.0 / q.clamp(0.5, 20.0);
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        Self { a1, a2, a3, k, mode }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Svf {
    ic1: f32,
    ic2: f32,
}

impl Svf {
    pub fn reset(&mut self) {
        self.ic1 = 0.0;
        self.ic2 = 0.0;
    }

    #[inline]
    pub fn tick(&mut self, input: f32, c: &SvfCoeffs) -> f32 {
        if matches!(c.mode, FilterMode::Off) {
            return input;
        }
        let v3 = input - self.ic2;
        let v1 = c.a1 * self.ic1 + c.a2 * v3;
        let v2 = self.ic2 + c.a2 * self.ic1 + c.a3 * v3;
        self.ic1 = flush(2.0 * v1 - self.ic1);
        self.ic2 = flush(2.0 * v2 - self.ic2);
        match c.mode {
            FilterMode::LowPass => v2,
            FilterMode::BandPass => v1,
            FilterMode::HighPass => input - c.k * v1 - v2,
            FilterMode::Notch => input - c.k * v1,
            FilterMode::Off => input,
        }
    }
}

/// WebAssembly does not flush denormals; decaying feedback would otherwise stall the CPU.
#[inline]
pub fn flush(x: f32) -> f32 {
    if x.abs() < 1e-15 || !x.is_finite() {
        0.0
    } else {
        x
    }
}

/// Stored cutoff 36–124 mapped to ~40 Hz – 20 kHz, plus key follow and an octave offset.
///
/// Stored cutoff 36–124 is read as a MIDI note number (C2 = 65 Hz … E9 = 10.5 kHz).
/// Key follow is stored 52–88 with 64 as none; 12 steps (76) is full tracking around middle C.
/// On the hardware this is what makes breath noise louder and brighter on high notes.
pub fn cutoff_hz(stored: u8, key_follow: u8, note: f32, octaves: f32) -> f32 {
    let follow = ((key_follow as f32) - 64.0) / 12.0;
    let semitones = stored as f32 + (note - 60.0) * follow + octaves * 12.0;
    super::osc::midi_hz(semitones).clamp(20.0, 20_000.0)
}

pub fn resonance(stored: u8) -> f32 {
    0.6 + (stored as f32 / 127.0) * 4.5
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn run(c: &SvfCoeffs, freq: f32, frames: usize) -> f32 {
        let mut f = Svf::default();
        let mut peak = 0.0f32;
        for i in 0..frames {
            let x = (std::f32::consts::TAU * freq * i as f32 / SR).sin();
            let y = f.tick(x, c);
            if i > frames / 2 {
                peak = peak.max(y.abs());
            }
        }
        peak
    }

    #[test]
    fn off_is_passthrough() {
        let mut f = Svf::default();
        assert_eq!(f.tick(0.3, &SvfCoeffs::OFF), 0.3);
    }

    #[test]
    fn lowpass_passes_dc() {
        let c = SvfCoeffs::new(800.0, 0.707, SR, FilterMode::LowPass);
        let mut f = Svf::default();
        let mut y = 0.0;
        for _ in 0..4000 {
            y = f.tick(1.0, &c);
        }
        assert!((y - 1.0).abs() < 1e-3, "lowpass DC gain was {y}");
    }

    #[test]
    fn modes_shape_the_spectrum() {
        let lp = SvfCoeffs::new(1000.0, 0.707, SR, FilterMode::LowPass);
        let hp = SvfCoeffs::new(1000.0, 0.707, SR, FilterMode::HighPass);
        let bp = SvfCoeffs::new(1000.0, 2.0, SR, FilterMode::BandPass);
        let notch = SvfCoeffs::new(1000.0, 2.0, SR, FilterMode::Notch);
        assert!(run(&lp, 100.0, 9600) > 0.9);
        assert!(run(&lp, 8000.0, 9600) < 0.05);
        assert!(run(&hp, 100.0, 9600) < 0.05);
        assert!(run(&hp, 8000.0, 9600) > 0.9);
        assert!(run(&bp, 1000.0, 9600) > 0.9);
        assert!(run(&bp, 100.0, 9600) < 0.15);
        assert!(run(&notch, 1000.0, 9600) < 0.05);
    }

    #[test]
    fn stable_near_nyquist_with_high_q() {
        let c = SvfCoeffs::new(23_000.0, 20.0, SR, FilterMode::LowPass);
        let peak = run(&c, 15_000.0, 4800);
        assert!(peak.is_finite() && peak < 50.0);
    }

    #[test]
    fn cutoff_rises_with_stored_value_and_key_follow() {
        assert!(cutoff_hz(120, 64, 60.0, 0.0) > cutoff_hz(40, 64, 60.0, 0.0));
        assert!(cutoff_hz(80, 88, 72.0, 0.0) > cutoff_hz(80, 64, 72.0, 0.0));
        let base = cutoff_hz(80, 64, 60.0, 0.0);
        assert!((cutoff_hz(80, 64, 60.0, 1.0) / base - 2.0).abs() < 1e-3);
    }
}
