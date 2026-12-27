//! Four numbers at once, in one register where the processor has such: NEON on 64-bit ARM (the
//! compiler does not find it by itself there), SSE2 on x86-64. Every operation gives exactly what
//! the same one on a single `f32` gives, so a sound does not depend on how its parts are grouped.

use std::ops::{Add, Div, Mul, Sub};

use crate::synth::flush;

/// What the filters compute with: one number, or four of different filters side by side.
pub trait Number: Copy + Add<Output = Self> + Sub<Output = Self> + Mul<Output = Self> + Div<Output = Self> {
    fn of(x: f32) -> Self;
    /// `yes` where `x` is above `limit`, else `no`.
    fn above(x: Self, limit: f32, yes: Self, no: Self) -> Self;
    fn abs(self) -> Self;
    fn flushed(self) -> Self;
}

impl Number for f32 {
    #[inline(always)]
    fn of(x: f32) -> Self {
        x
    }

    #[inline(always)]
    fn above(x: Self, limit: f32, yes: Self, no: Self) -> Self {
        if x > limit {
            yes
        } else {
            no
        }
    }

    #[inline(always)]
    fn abs(self) -> Self {
        f32::abs(self)
    }

    #[inline(always)]
    fn flushed(self) -> Self {
        flush(self)
    }
}

#[cfg(target_arch = "aarch64")]
mod register {
    use std::arch::aarch64::*;

    pub type Four = float32x4_t;

    // SAFETY, here and below: NEON is part of every 64-bit ARM processor Rust builds for.
    macro_rules! each {
        ($($name:ident = $of:ident),*) => {
            $(#[inline(always)]
            pub fn $name(a: Four, b: Four) -> Four {
                unsafe { $of(a, b) }
            })*
        };
    }
    each!(add = vaddq_f32, sub = vsubq_f32, mul = vmulq_f32, div = vdivq_f32);

    #[inline(always)]
    pub fn load(x: [f32; 4]) -> Four {
        unsafe { vld1q_f32(x.as_ptr()) }
    }

    #[inline(always)]
    pub fn store(x: Four) -> [f32; 4] {
        let mut out = [0.0; 4];
        unsafe { vst1q_f32(out.as_mut_ptr(), x) };
        out
    }

    #[inline(always)]
    pub fn splat(x: f32) -> Four {
        unsafe { vdupq_n_f32(x) }
    }

    #[inline(always)]
    pub fn above(x: Four, limit: Four, yes: Four, no: Four) -> Four {
        unsafe { vbslq_f32(vcgtq_f32(x, limit), yes, no) }
    }

    #[inline(always)]
    pub fn abs(x: Four) -> Four {
        unsafe { vabsq_f32(x) }
    }
}

#[cfg(target_arch = "x86_64")]
mod register {
    use std::arch::x86_64::*;

    pub type Four = __m128;

    // SAFETY, here and below: SSE2 is part of every x86-64 processor.
    macro_rules! each {
        ($($name:ident = $of:ident),*) => {
            $(#[inline(always)]
            pub fn $name(a: Four, b: Four) -> Four {
                unsafe { $of(a, b) }
            })*
        };
    }
    each!(add = _mm_add_ps, sub = _mm_sub_ps, mul = _mm_mul_ps, div = _mm_div_ps);

    #[inline(always)]
    pub fn load(x: [f32; 4]) -> Four {
        unsafe { _mm_loadu_ps(x.as_ptr()) }
    }

    #[inline(always)]
    pub fn store(x: Four) -> [f32; 4] {
        let mut out = [0.0; 4];
        unsafe { _mm_storeu_ps(out.as_mut_ptr(), x) };
        out
    }

    #[inline(always)]
    pub fn splat(x: f32) -> Four {
        unsafe { _mm_set1_ps(x) }
    }

    #[inline(always)]
    pub fn above(x: Four, limit: Four, yes: Four, no: Four) -> Four {
        unsafe {
            let mask = _mm_cmpgt_ps(x, limit);
            _mm_or_ps(_mm_and_ps(mask, yes), _mm_andnot_ps(mask, no))
        }
    }

    #[inline(always)]
    pub fn abs(x: Four) -> Four {
        unsafe { _mm_andnot_ps(_mm_set1_ps(-0.0), x) }
    }
}

/// WebAssembly and the rest: left to the compiler.
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
mod register {
    pub type Four = [f32; 4];

    macro_rules! each {
        ($($name:ident = $of:tt),*) => {
            $(#[inline(always)]
            pub fn $name(a: Four, b: Four) -> Four {
                [a[0] $of b[0], a[1] $of b[1], a[2] $of b[2], a[3] $of b[3]]
            })*
        };
    }
    each!(add = +, sub = -, mul = *, div = /);

    #[inline(always)]
    pub fn load(x: [f32; 4]) -> Four {
        x
    }

    #[inline(always)]
    pub fn store(x: Four) -> [f32; 4] {
        x
    }

    #[inline(always)]
    pub fn splat(x: f32) -> Four {
        [x; 4]
    }

    #[inline(always)]
    pub fn above(x: Four, limit: Four, yes: Four, no: Four) -> Four {
        std::array::from_fn(|i| if x[i] > limit[i] { yes[i] } else { no[i] })
    }

    #[inline(always)]
    pub fn abs(x: Four) -> Four {
        x.map(f32::abs)
    }
}

#[derive(Clone, Copy)]
pub struct Four(register::Four);

impl Four {
    pub const LANES: usize = 4;

    #[inline(always)]
    pub fn load(x: [f32; 4]) -> Self {
        Self(register::load(x))
    }

    #[inline(always)]
    pub fn store(self) -> [f32; 4] {
        register::store(self.0)
    }
}

macro_rules! operator {
    ($($name:ident $of:ident),*) => {
        $(impl $name for Four {
            type Output = Self;
            #[inline(always)]
            fn $of(self, other: Self) -> Self {
                Self(register::$of(self.0, other.0))
            }
        })*
    };
}
operator!(Add add, Sub sub, Mul mul, Div div);

impl Number for Four {
    #[inline(always)]
    fn of(x: f32) -> Self {
        Self(register::splat(x))
    }

    #[inline(always)]
    fn above(x: Self, limit: f32, yes: Self, no: Self) -> Self {
        Self(register::above(x.0, register::splat(limit), yes.0, no.0))
    }

    #[inline(always)]
    fn abs(self) -> Self {
        Self(register::abs(self.0))
    }

    #[inline(always)]
    fn flushed(self) -> Self {
        let (size, zero) = (self.abs(), Self::of(0.0));
        // What is not a number is above nothing.
        Self::above(size, f32::MAX, zero, Self::above(size, BELOW_FLOOR, self, zero))
    }
}

/// The number just below what [`flush`] keeps.
const BELOW_FLOOR: f32 = f32::from_bits(1e-15f32.to_bits() - 1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_at_once_give_what_each_gives_alone() {
        for a in [[1.5f32, -0.3, 1e-16, 7.0e5], [f32::NAN, f32::INFINITY, -1e-15, 0.99e-15]] {
            alike(a, [0.1f32, 3.7, -2.0, 11.0]);
        }
    }

    fn alike(a: [f32; 4], b: [f32; 4]) {
        let (x, y) = (Four::load(a), Four::load(b));
        let same = |got: Four, one: &dyn Fn(f32, f32) -> f32| {
            for (i, got) in got.store().into_iter().enumerate() {
                let one = one(a[i], b[i]);
                assert!(got.to_bits() == one.to_bits() || got.is_nan() && one.is_nan(), "{i}: {got} {one}");
            }
        };
        same(x + y, &|a, b| a + b);
        same(x - y, &|a, b| a - b);
        same(x * y, &|a, b| a * b);
        same(x / y, &|a, b| a / b);
        same(x.abs(), &|a, _| a.abs());
        same(x.flushed(), &|a, _| flush(a));
        same(Four::above(x, 1.0, x, y), &|a, b| if a > 1.0 { a } else { b });
        same(Four::of(0.7), &|_, _| 0.7);
    }
}
