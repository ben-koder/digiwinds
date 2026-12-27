//! Search for the parameters of a model that is slow, noisy and full of cliffs (a note that
//! stops speaking), where Nelder–Mead gets stuck: CMA-ES (Hansen, "The CMA evolution strategy: a
//! tutorial", 2016) with a Cholesky factor in place of the eigendecomposition. Candidates of a
//! generation are evaluated in parallel.

use super::par;

/// With something that can judge a candidate at a glance, this many are drawn for each one tried.
const DRAWN: usize = 3;

/// A candidate may cost this much more than the last one that counted in the generation before.
const BOUND_ROOM: f32 = 1.3;

/// Deterministic normal deviates: the same search gives the same answer.
struct Normal(u64);

impl Normal {
    fn uniform(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 40) as f32 + 0.5) / (1u64 << 24) as f32
    }

    fn next(&mut self) -> f32 {
        (-2.0 * self.uniform().ln()).sqrt() * (std::f32::consts::TAU * self.uniform()).cos()
    }
}

/// Lower-triangular L with L·Lᵀ = C.
fn cholesky(c: &[Vec<f32>]) -> Vec<Vec<f32>> {
    let n = c.len();
    let mut l = vec![vec![0.0f32; n]; n];
    for i in 0..n {
        for j in 0..=i {
            let dot: f32 = (0..j).map(|k| l[i][k] * l[j][k]).sum();
            l[i][j] = if i == j { (c[i][i] - dot).max(1e-10).sqrt() } else { (c[i][j] - dot) / l[j][j] };
        }
    }
    l
}

/// A candidate: the deviates it was drawn from, its step, where it lies, and that within the cube.
struct Try {
    z: Vec<f32>,
    y: Vec<f32>,
    x: Vec<f32>,
    inside: Vec<f32>,
}

/// Minimizes `cost` over the unit cube from `start`, first steps about `sigma` wide.
/// Returns the best point seen and its cost; `progress` hears both after each generation.
///
/// `cost` is also told a bound: a candidate that costs more will not lead the search on, so it may
/// stop there and return what it has counted so far.
///
/// `glance` tells cheaply how much a candidate surely lacks (0 = nothing known against it). Of several
/// times as many candidates only those that lack least are tried. Where it has nothing to say, the
/// search is the same as without it.
pub fn minimize(
    cost: &(dyn Fn(&[f32], f32) -> f32 + Sync),
    glance: Option<&(dyn Fn(&[f32]) -> f32 + Sync)>,
    start: &[f32],
    mut sigma: f32,
    evaluations: usize,
    mut progress: impl FnMut(usize, f32, &[f32]),
) -> (Vec<f32>, f32) {
    let n = start.len();
    let dim = n as f32;
    let lambda = (4 + (3.0 * dim.ln()) as usize).max(16);
    let mu = lambda / 2;
    let raw: Vec<f32> = (0..mu).map(|i| (mu as f32 + 0.5).ln() - (i as f32 + 1.0).ln()).collect();
    let total: f32 = raw.iter().sum();
    let weights: Vec<f32> = raw.iter().map(|w| w / total).collect();
    let mu_eff = 1.0 / weights.iter().map(|w| w * w).sum::<f32>();
    let cs = (mu_eff + 2.0) / (dim + mu_eff + 5.0);
    let ds = 1.0 + 2.0 * (((mu_eff - 1.0) / (dim + 1.0)).sqrt() - 1.0).max(0.0) + cs;
    let cc = (4.0 + mu_eff / dim) / (dim + 4.0 + 2.0 * mu_eff / dim);
    let c1 = 2.0 / ((dim + 1.3).powi(2) + mu_eff);
    let cmu = (1.0 - c1).min(2.0 * (mu_eff - 2.0 + 1.0 / mu_eff) / ((dim + 2.0).powi(2) + mu_eff));
    let chi = dim.sqrt() * (1.0 - 1.0 / (4.0 * dim) + 1.0 / (21.0 * dim * dim));

    let mut mean = start.to_vec();
    let mut c: Vec<Vec<f32>> = (0..n).map(|i| (0..n).map(|j| (i == j) as u8 as f32).collect()).collect();
    let (mut ps, mut pc) = (vec![0.0f32; n], vec![0.0f32; n]);
    let mut rng = Normal(0x9e37_79b9_7f4a_7c15);
    let clamp = |x: &[f32]| x.iter().map(|v| v.clamp(0.0, 1.0)).collect::<Vec<f32>>();
    let mut best = (clamp(start), cost(&clamp(start), f32::INFINITY));
    let mut used = 1;
    let mut bound = f32::INFINITY;
    while used + lambda <= evaluations {
        let l = cholesky(&c);
        let drawn = if glance.is_some() { DRAWN * lambda } else { lambda };
        let mut tries: Vec<Try> = (0..drawn)
            .map(|_| {
                let z: Vec<f32> = (0..n).map(|_| rng.next()).collect();
                let y: Vec<f32> = (0..n).map(|i| (0..=i).map(|k| l[i][k] * z[k]).sum()).collect();
                let x: Vec<f32> = (0..n).map(|i| mean[i] + sigma * y[i]).collect();
                Try { inside: clamp(&x), x, y, z }
            })
            .collect();
        if let Some(glance) = glance {
            let lacks = par::map(&tries, |t| glance(&t.inside));
            let mut found: Vec<(f32, Try)> = lacks.into_iter().zip(tries).collect();
            // Stable: equals stay in the order they were drawn.
            found.sort_by(|a, b| a.0.total_cmp(&b.0));
            tries = found.into_iter().take(lambda).map(|(_, t)| t).collect();
        }
        let of = |f: fn(&Try) -> &Vec<f32>| tries.iter().map(|t| f(t).clone()).collect::<Vec<Vec<f32>>>();
        let (z, y, x, inside) = (of(|t| &t.z), of(|t| &t.y), of(|t| &t.x), of(|t| &t.inside));
        let costs = par::map(&inside, |x| cost(x, bound));
        used += lambda;
        let mut order: Vec<usize> = (0..lambda).collect();
        // Outside the cube costs a little more, so the mean stays in.
        let ranked: Vec<f32> = (0..lambda)
            .map(|i| {
                let out: f32 = x[i].iter().zip(&inside[i]).map(|(a, b)| (a - b).powi(2)).sum();
                costs[i] + out * costs[i].abs().max(1.0)
            })
            .collect();
        order.sort_by(|&a, &b| ranked[a].total_cmp(&ranked[b]));
        if costs[order[0]] < best.1 {
            best = (inside[order[0]].clone(), costs[order[0]]);
        }
        // Only the better half counts. The next generation is about as good; leave it some room.
        bound = BOUND_ROOM * costs[order[mu - 1]].abs();
        let pick = |v: &[Vec<f32>], i: usize| weights.iter().zip(&order).map(|(w, &k)| w * v[k][i]).sum::<f32>();
        let (yw, zw): (Vec<f32>, Vec<f32>) = (0..n).map(|i| (pick(&y, i), pick(&z, i))).unzip();
        let mut size = 0.0;
        for i in 0..n {
            mean[i] += sigma * yw[i];
            ps[i] = (1.0 - cs) * ps[i] + (cs * (2.0 - cs) * mu_eff).sqrt() * zw[i];
            size += ps[i] * ps[i];
        }
        let size = size.sqrt();
        let steady =
            size / (1.0 - (1.0 - cs).powi(2 * (used / lambda) as i32)).sqrt() < (1.4 + 2.0 / (dim + 1.0)) * chi;
        for i in 0..n {
            pc[i] = (1.0 - cc) * pc[i] + if steady { (cc * (2.0 - cc) * mu_eff).sqrt() * yw[i] } else { 0.0 };
        }
        for i in 0..n {
            for j in 0..n {
                let rank_mu: f32 = weights.iter().zip(&order).map(|(w, &k)| w * y[k][i] * y[k][j]).sum();
                c[i][j] = (1.0 - c1 - cmu) * c[i][j] + c1 * pc[i] * pc[j] + cmu * rank_mu;
            }
        }
        sigma = (sigma * ((cs / ds) * (size / chi - 1.0)).exp()).clamp(1e-4, 0.5);
        progress(used, best.1, &best.0);
        if sigma < 2e-3 {
            break;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_bottom_of_a_narrow_valley_with_a_cliff() {
        let cost = |x: &[f32], _: f32| {
            let (a, b, c) = (x[0] - 0.7, x[1] - x[0], x[2] - 0.2);
            let cliff = if x[0] > 0.85 { 50.0 } else { 0.0 };
            a * a + 30.0 * b * b + c * c + cliff
        };
        let (x, best) = minimize(&cost, None, &[0.2, 0.9, 0.9], 0.3, 1200, |_, _, _| {});
        assert!(best < 1e-3, "{best} at {x:?}");
    }

    /// Half of the cube fails, and that can be seen at a glance: hardly any try is to be spent there.
    #[test]
    fn a_glance_keeps_tries_out_of_what_fails() {
        let fails = |x: &[f32]| (0.5 - x[0]).max(0.0);
        let tries = |glance: Option<&(dyn Fn(&[f32]) -> f32 + Sync)>| {
            let failed = std::sync::atomic::AtomicUsize::new(0);
            let cost = |x: &[f32], _: f32| {
                failed.fetch_add((x[0] < 0.5) as usize, std::sync::atomic::Ordering::Relaxed);
                (x[0] - 0.52).powi(2) + (x[1] - 0.4).powi(2) + 100.0 * fails(x)
            };
            let (_, best) = minimize(&cost, glance, &[0.3, 0.9], 0.2, 200, |_, _, _| {});
            assert!(best < 1e-2, "{best}");
            failed.into_inner()
        };
        let (blind, seeing) = (tries(None), tries(Some(&fails)));
        assert!(3 * seeing < blind, "{seeing} of 200 tries wasted, {blind} without");
        // Nothing to say, nothing changed.
        assert_eq!(tries(Some(&|_| 0.0)), tries(Some(&|_| 1.0)));
    }
}
