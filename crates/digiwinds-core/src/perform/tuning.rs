//! What pitch a key stands for: the reference and the temperament. Players of old instruments, and
//! ensembles that tune higher or lower than 440 Hz, need both.

/// How the octave is divided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Temperament {
    #[default]
    Equal,
    Pythagorean,
    /// Pure major thirds near the root (quarter-comma).
    Meantone,
    /// Werckmeister's third, 1691: every key usable, each with its own colour.
    Werckmeister,
    /// Vallotti: like it, but milder.
    Vallotti,
    /// Pure intervals over the root.
    Just,
}

impl Temperament {
    pub const ALL: [Self; 6] =
        [Self::Equal, Self::Pythagorean, Self::Meantone, Self::Werckmeister, Self::Vallotti, Self::Just];

    pub fn id(self) -> &'static str {
        match self {
            Self::Equal => "equal",
            Self::Pythagorean => "pythagorean",
            Self::Meantone => "meantone",
            Self::Werckmeister => "werckmeister3",
            Self::Vallotti => "vallotti",
            Self::Just => "just",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Equal => "Equal",
            Self::Pythagorean => "Pythagorean",
            Self::Meantone => "Meantone, 1/4 comma",
            Self::Werckmeister => "Werckmeister III",
            Self::Vallotti => "Vallotti",
            Self::Just => "Just, major",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.id() == id)
    }

    /// Cents from equal temperament for the root and the eleven semitones above it.
    fn cents(self) -> [f32; 12] {
        const PURE_FIFTH: f32 = 1.955;
        match self {
            Self::Equal => [0.0; 12],
            Self::Pythagorean => fifths(|_| PURE_FIFTH),
            Self::Meantone => fifths(|_| PURE_FIFTH - SYNTONIC / 4.0),
            // Four narrow fifths: C-G, G-D, D-A and B-F♯.
            Self::Werckmeister => {
                fifths(|from| PURE_FIFTH - if matches!(from, 0..=2 | 5) { PYTHAGOREAN / 4.0 } else { 0.0 })
            }
            // Six: F-C to E-B.
            Self::Vallotti => fifths(|from| PURE_FIFTH - if matches!(from, -1..=4) { PYTHAGOREAN / 6.0 } else { 0.0 }),
            Self::Just => [0.0, 11.73, 3.91, 15.64, -13.69, -1.96, -9.78, 1.96, 13.69, -15.64, 17.6, -11.73],
        }
    }
}

const SYNTONIC: f32 = 21.506;
const PYTHAGOREAN: f32 = 23.46;

/// Twelve notes from a chain of fifths, E♭ (three below the root) to G♯ (eight above). `wide` says by
/// how many cents the fifth upwards from a place in the chain exceeds an equal one.
fn fifths(wide: impl Fn(i32) -> f32) -> [f32; 12] {
    let mut out = [0.0; 12];
    let at = |place: i32| (7 * place).rem_euclid(12) as usize;
    let mut up = 0.0;
    for from in 0..8 {
        up += wide(from);
        out[at(from + 1)] = up;
    }
    let mut down = 0.0;
    for from in [-1, -2, -3] {
        down -= wide(from);
        out[at(from)] = down;
    }
    out
}

/// Lowest and highest reference offered: French opera about 1700 is near 392, a high Venetian
/// pitch 466.
pub const A4_RANGE: (u16, u16) = (380, 480);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tuning {
    /// Hz of A4. It sounds at this pitch in every temperament.
    pub a4: u16,
    pub temperament: Temperament,
    /// Pitch class the temperament is laid out from, 0 = C. Sounding pitch, not as written.
    pub root: u8,
}

impl Default for Tuning {
    fn default() -> Self {
        Self { a4: 440, temperament: Temperament::Equal, root: 0 }
    }
}

impl Tuning {
    pub fn clamped(self) -> Self {
        Self { a4: self.a4.clamp(A4_RANGE.0, A4_RANGE.1), root: self.root % 12, ..self }
    }

    /// Semitones to add to each pitch class, from C.
    pub fn offsets(self) -> [f32; 12] {
        let t = self.clamped();
        let cents = t.temperament.cents();
        let of = |class: usize| cents[(class + 12 - usize::from(t.root)) % 12];
        let reference = 12.0 * (f32::from(t.a4) / 440.0).log2();
        std::array::from_fn(|class| reference + (of(class) - of(9)) / 100.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cents from one pitch class up to another.
    fn interval(t: Temperament, from: usize, to: usize) -> f32 {
        let c = t.cents();
        100.0 * (to as f32 - from as f32) + c[to % 12] - c[from % 12]
    }

    #[test]
    fn temperaments_have_their_known_intervals() {
        let near = |t, from, to, cents: f32| {
            let is = interval(t, from, to);
            assert!((is - cents).abs() < 0.05, "{t:?} {from}-{to}: {is}, not {cents}");
        };
        // Pure fifths 701.955, pure major thirds 386.31.
        near(Temperament::Pythagorean, 0, 7, 701.955);
        near(Temperament::Pythagorean, 0, 4, 407.82);
        near(Temperament::Meantone, 0, 4, 386.31);
        near(Temperament::Meantone, 7, 11, 386.31);
        near(Temperament::Meantone, 0, 7, 696.58);
        near(Temperament::Werckmeister, 0, 4, 390.225);
        near(Temperament::Werckmeister, 0, 7, 696.09);
        near(Temperament::Werckmeister, 0, 1, 90.225);
        near(Temperament::Werckmeister, 0, 10, 996.09);
        near(Temperament::Vallotti, 0, 4, 392.18);
        near(Temperament::Vallotti, 0, 6, 592.18);
        near(Temperament::Vallotti, 0, 5, 501.955);
        near(Temperament::Just, 0, 4, 386.31);
        near(Temperament::Just, 0, 9, 884.36);
        // The circle of the two well temperaments closes: G♯ to E♭ is a usable fifth.
        near(Temperament::Werckmeister, 8, 15, 701.955);
        near(Temperament::Vallotti, 8, 15, 701.955);
    }

    #[test]
    fn a4_keeps_the_reference_and_the_root_moves_the_rest() {
        assert_eq!(Tuning::default().offsets(), [0.0; 12]);
        for temperament in Temperament::ALL {
            for root in 0..12 {
                let offsets = Tuning { a4: 415, temperament, root }.offsets();
                assert!((offsets[9] + 1.0127).abs() < 1e-3, "{temperament:?} on {root}: {}", offsets[9]);
            }
        }
        // D major in just intonation: F♯ is a pure third over D.
        let d = Tuning { temperament: Temperament::Just, root: 2, ..Tuning::default() }.offsets();
        assert!((d[6] - d[2] + 0.1369).abs() < 1e-4);
    }
}
