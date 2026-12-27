# Modeling theory and fitting

How the instrument models of DigiWinds are built and fitted: the physics behind each model element, the measurements, the fitting procedures with their commands, what they showed, and the ideas that did not work.

Rule used throughout: **a model is compared with recordings only through the same measurement code**, and a parameter is fitted only to the measurement it explains. Hand-set values are labelled as such.

Contents:

1. [Reference data](#1-reference-data)
2. [Measurements](#2-measurements)
3. [The spectral engine](#3-the-spectral-engine)
4. [The waveguide engine: theory](#4-the-waveguide-engine-theory)
5. [The waveguide engine: fitting recipe](#5-the-waveguide-engine-fitting-recipe)
6. [What the measurements showed](#6-what-the-measurements-showed)
7. [Tried and rejected](#7-tried-and-rejected)
8. [Known limits](#8-known-limits)
9. [References](#9-references)

---

## 1. Reference data

Recordings are not part of the repository. The folders under `Reference/` are local downloads, and git ignores them.

| Source | How to get it | Good for | Caveats |
|---|---|---|---|
| University of Iowa Musical Instrument Samples, pre-2012 set (`Reference/iowa-mis/`) | `scripts/fetch-iowa-mis.sh [set…]` | anechoic chromatic scales, pp/mf/ff, one microphone, **fixed recording gain**: steady spectra, level span between dynamics, noise-to-tone, drift, vibrato (`*-vib` sets), *normal* attacks | pp notes often swell in (no clean pp attack); no tenor sax; the horn set lacks pp below C4 but for B♭1–B1, and mf at C3–B3 |
| Philharmonia Orchestra samples (`Reference/philharmonia_sound_samples/`, MP3) | download from [philharmonia.co.uk](https://philharmonia.co.uk/resources/sound-samples/); not redistributed here | single notes at pp…ff, long crescendos, phrases: slurs, crescendo slopes, **accented** attacks | loudness-normalised per file (no level information); the saxophonist articulates very hard, so these are the *accent* reference, not the norm |
| [ChoraleBricks](https://zenodo.org/records/20849469), CC BY 4.0 (`Reference/choralebricks/`) | download from Zenodo | judging sounds on players they were not fitted to (§6.6) | middle of the range, steady dynamics; rooms and microphones differ |

---

## 2. Measurements

All in `crates/digiwinds-core/src/analysis/`; every one runs unchanged on a recording or on a model render.

| Measure | Code | Definition |
|---|---|---|
| Notes | `note::analyze_notes` | segmentation by level, YIN pitch (de Cheveigné & Kawahara 2002), Hann-windowed DFT at k·f₀ (harmonics) and at the midpoints (noise), background noise from the gaps subtracted |
| Steady shape distance | `fit::distance` | RMS dB difference of harmonics relative to total power, weights 1/k (every octave counts equally), floor −50 dB |
| Level consistency | `fit::score` | per note, the level differences between dynamics must match the recording's (Iowa gain is fixed) |
| Breath prior | `fit::score` | pp/mf/ff should land near breath 40/85/120 (σ = 25): ties recorded dynamics to the EWI range |
| Noise in pulses | `note::noise_swing_db` | what a period (3.5–10 kHz) does not share with the one before, by its place in the period: dB between where it is strongest and weakest. A recording whose pitch wavers can seem to swing more than it does |
| Onset | `onset::analyze_onset` | rise 10→90 % (2 ms windows); overshoot (peak in 150 ms over steady); high-band burst (> 5 kHz, first 20 ms, over steady high band: a click or tongue noise); onset brightness (share > 1.5 kHz in the first 80 ms over steady share) |
| Transient (older) | `transient::analyze_transient` | per-harmonic half-rise times, overshoot, onset noise, onset pitch (5/15/30 ms) |
| Attack surge | `onset::surge_db` | loudest moment of the first 150 ms over the steady level, in windows of whole periods. The overshoot above uses 2 ms windows, shorter than a period: on low notes it finds wave crests and reads up to +7 dB on recordings whose surge is 0 |
| Slurs | `phrase::analyze_phrase` | pitch track every 2.5 ms limited to the phrase range, semitone plateaus; per transition the 10→90 % pitch time (glide) and the level dip; a dip below −20 dB counts as re-articulated |
| Vibrato | `vibrato::analyze_vibrato` | rate in 3–9 Hz; in-phase level and brightness per 100 cents of pitch |
| Registers | `foresight`, `WaveguideInstrument::registers` | growth per second of every register of a note while it is weak, from the equations of the model; no sound is made (§4.8). Waveguides only |
| Drift | `expression::analyze_drift` | spread of pitch and level around a 0.5 s moving average |
| Crescendo | `expression::analyze_crescendo` | slopes of pitch and brightness against level over the loudest 24 dB |
| Stability (models only) | `stability::scan_stability` | held notes at five breaths, a swell, slurs of ±2, 4, 7 and 12 semitones, repeated tonguing, and nine ways to start (soft to loud, sudden to slow, from silence and after another note), over the range. Counts notes that are silent or wrong, late (> 90 ms + 3 periods), > 25 cents out, warbling, rough, quieter when blown harder; frames off the note in a swell; slurs and repeats that miss. A note has *arrived* when its pitch holds within 60 cents and its level is within 10 dB of where it settles; a slur that dips below −20 dB has failed, as it would count as re-tongued in a recording. `score` is the mean failure rate, `strain` the same as a smooth quantity to search on |

A steady spectrum says nothing about stability: it is taken from the last 0.3 s of a held note, and a
sound with a good one can still miss half of its slurs.

How the models are *played* for measurement matters as much. `onset::play_like_ewi` sends breath as the EWI4000s does, measured on recorded playing ([§2.1](#21-what-the-ewi-sends)): `Gesture::Tongue` is a step (first message at ¾ of the level, the next at it, CC 2 every 7 ms, note-on 9 ms after the first message), `Gesture::Accent(share)` the same step overshooting by `share` and settling in 50 ms, `Gesture::Breath(ms)` a ramp with note-on at the threshold; releases are steps (80 % → 0 in ~7 ms). `transient::render_played` (older) uses ramps. `phrase::instrument_slur` slurs as the EWI does (new note-on, old note-off 1 ms later).

### 2.1 What the EWI sends

The attack model assumes what an Akai EWI4000s was measured to send:

| | Value |
|---|---|
| Tongued attack | a step: first breath message after silence at 50–115, level within one message; 93 % reach their level in ≤ 12 ms (median 6 ms) |
| Note-on | ~9 ms after the first breath message (p90 12 ms) |
| Accent | breath overshoot after the step: median +5, p90 +20 units |
| Breath attack | rare: 67–196 ms rise, note-on at low breath |
| Release | 80 % → ≤ 15 in 6–10 ms; note-off ~7 ms after the release starts |
| Breath while playing | median 78–98, ≥ 125 for 3–8 % of the time |
| CC 2 interval while changing | median 6–7 ms (a tick of 5.6–5.9 ms) |
| Slur | new note-on, then old note-off within 1 ms |
| Cross-fingerings | moving two fingers in opposite directions can pass through another note for 23–51 ms |
| Fast tonguing | notes at 160–210 ms intervals last about 112 ms; light bounces can briefly cross the gate |

The articulator (`articulation.rs`) reads tonguing *strength* as how sudden the attack was — rise time from silence to 80 % of the level reached (≤ 15 ms → 1, ≥ 50 ms → 0, also 0 when the note starts on breath settled for > 30 ms: the fingers started it) — not how much the breath rose. Dynamics stay separate; accents come through the breath. A gentle swell just after a tongue step does not count as a breath attack.

**Transport.** Over USB the spacing of messages is kept. Over Bluetooth, through a WIDI adapter, an attack burst can be stamped with one and the same millisecond; the attack reading does not depend on it (jitter and batching of up to 7.5 ms flip at most about 1 attack in 100). The 13-bit BLE-MIDI time stamp wraps every 8.192 s, so it is unwrapped against the arrival time, which also works after long rests. `take_timing` checks a recorded take, and `ble_capture` replays raw Bluetooth notifications through the decoder and clock map (examples of `digiwinds-core`).

---

## 3. The spectral engine

Model (`instrument/spectral.rs`): harmonics + noise.

$$A_n = \text{loudness}(d)\cdot n^{-s}\cdot E(n f_0)\cdot b(d)^{\kappa(n-1)}\cdot n^{\text{brass}(d)}$$

with drive d = breath^curve, E a fixed spectral envelope (three Gaussian formants in log frequency, a cutoff with roll-off, an optional high-pass), b the brightness rising with drive (Worman's rule: harmonic n grows like the n-th power of the fundamental in the weakly nonlinear regime; Worman 1971), and a brassiness tilt above a threshold (nonlinear steepening; Hirschberg et al. 1996). Noise: band-pass turbulence plus a comb at the note (bore-resonated), level ∝ flow^exp · pitch^exp (aeroacoustic noise grows steeply with flow; Lighthill). Articulation: logistic build-up (exponential growth, then saturation — a self-sustained oscillator), accent, tongue noise, scoop, chiff, slur glide/dip, regime switch on leaps, 1/f drift, vibrato coupling.

Fitting procedures (all `dw-analyze --instrument <id> --fit …`; results are the sound documents):

| Step | Command | Fitted | Method |
|---|---|---|---|
| Steady | `dw-analyze --fit Reference/iowa-mis/<id>/*.aif*` | slope, envelope, κ, loudness exponent, breath curve, brassiness, even-harmonic cut | Nelder–Mead on `fit::cost` with the analytic `SteadyModel` (~1 ms per evaluation); noise by closed-form least squares on log residuals |
| Attacks | `cargo run --release -p digiwinds-core --example onsets -- fit <id>` | attack_ms, attack_drive_exp, accent_db/ms/soft, tongue_noise, tongue_breath_exp, blip | Nelder–Mead on onset medians vs targets in `examples/onsets.rs`, notes from ref −10 to +22: Iowa for a normal tongue (`Gesture::Tongue`, weight 2), Philharmonia 1.5 s notes for accents (`Gesture::Accent(0.2)`). Not fitted: `tongue_speed` = 1 (breath attacks 2× slower; unconstrained by step attacks), `attack_pitch_exp` = 0.7 for saxes and trumpet (set by the top-register click check, which medians cannot see) |
| Slurs | `dw-analyze --slurs --fit <Philharmonia phrases>` | slur_ms, slur_dip, leap_dip, octave_dip, octave_seed | closed-form/damped updates per class |
| Vibrato | `dw-analyze --vibrato --fit Reference/iowa-mis/<id>-vib/*` | vibrato_level_db, vibrato_bright | in-phase transfer; fitted only when all dynamics agree on the sign |
| Drift | `dw-analyze --drift --fit` | jitter_cents, jitter_db | variance above the estimator's floor |
| Breath–pitch | `dw-analyze --crescendo --fit <long notes>` | breath_pitch_cents | linear in the parameter: two probes |

What "normal" means is measured ([§2.1](#21-what-the-ewi-sends)): a tongued step, strength 1. Fit normal tonguing to recordings of normal tonguing, and play the model with that step: an assumed 20 ms ramp or accented recordings give clicks or harshness.

---

## 4. The waveguide engine: theory

Code: `instrument/waveguide/`. One loop per instrument (McIntyre, Schumacher & Woodhouse 1983): a nonlinear exciter coupled to a linear bore, simulated with digital waveguides (Smith, *Physical Audio Signal Processing*). Units are normalized: pressure relative to the reed-closing pressure (γ = p_mouth / p_M; Dalmont et al. 2003), bore characteristic impedance Zc = 1.

### 4.1 Bore

- **Delay lines with 3rd-order Lagrange interpolation** (Laakso et al. 1996): pitch can move continuously (bend, vibrato, glide plate).
- **Losses**: a round-trip gain `loss` scaled as ln g ∝ L·√f (wall losses; L ∝ 1/f₀ for a fixed fingering family), and two one-pole low-passes at `loss_hz` standing in for the tone-hole lattice cutoff / bell (Benade: woodwind cutoff ≈ 1–2 kHz; the corner is kept ≥ 2·f₀ so a note's own fundamental is never cut).
- **Tuning**: the loop delay is compensated analytically for every filter in the loop (phase delay of the loss filters, the DC blocker, the jet filter, the mouthpiece), and the residual from the nonlinear exciter is removed by a per-instrument **tuning table** (`tune`, 14 points 6 semitones apart, written by `waveguide_probe --calibrate` and by every fit, converges in 2 passes to < 0.5 cents).
- **Cylinder** (clarinet): closed at the reed, open at the bell; the period is two round trips; odd harmonics dominate in the chalumeau.
- **Cone** (saxophone, also used for the trumpet bore): a truncated cone has harmonic resonances only together with its missing apex; it is modelled exactly as the main bore **in parallel with a short open branch** of the apex length x₁ (the "cylindrical saxophone" equivalence; Dalmont & Kergomard, see Chaigne & Kergomard 2016). Facts that mattered:
  - The fundamental's impedance peak scales as sin²(π·x₁/(L+x₁)): too short an apex and low notes lose their fundamental. The alto's physical x₁ (taper ~1.6°, ~6 mm at the mouthpiece end → ~20 cm, c/2x₁ ≈ 800 Hz) works: `apex_hz` 700.
  - At `apex_max` 0.5 the reed of a high note is open for exactly half the period. That is symmetrical, so the even harmonics vanish, as on a clarinet. On the alto, the oboe and the bassoon this held for the whole upper register (§6.4).
  - An undamped apex branch shorts the mouthpiece at multiples of c/2x₁: a hole at one harmonic of every high note. A real mouthpiece is a lossy volume: `apex_damp_hz` 1000 (low-pass inside the branch), branch length capped at half the period (`apex_max` 0.5).

### 4.2 Reed (clarinet, saxophone)

Quasistatic flow (Dalmont, Gilbert & Ollivier 2003):

$$u = \zeta\,(1 + x)\;\text{sign}(\gamma - p)\sqrt{|\gamma - p|}$$

with the reed displacement x from a second-order resonator x''/ω² + q·x'/ω + x = (p − γ) / k_v (`valve_stiffness` k_v = 1 for reeds), clamped at the lay (beating). At the bore junction p = z·u + v (v: the arriving waves, z = 1 cylinder, ½ two branches) is solved **in closed form** (Guillemain, Kergomard & Voinier 2005): no iteration, unconditionally stable. Embouchure: ζ scales from `zeta_soft`·ζ at soft breath to ζ at full (players close for pp), and `reed_hz` / `reed_q` interpolate geometrically from `reed_hz_soft` / `reed_q_soft` at soft breath (lip damping on the reed).

- **Reed boundary phase delay**: around equilibrium (x₀ = −γ, p₀ ≈ 0), the reed's linearized admittance Y_r(ω) = −ζ(1 − γ)/(2√γ) + ζ√γ / (1 − (ω/ω_r)² + j·q·ω/ω_r) adds a reflection phase −arg((1 + z·Y_r)/(1 − z·Y_r)) at the mouthpiece end. On a cone (full-period loop, high reed resonance) this shifts soft notes by ≤ 5 cents, whereas on a cylinder (half-period loop) lowering `reed_hz_soft` or raising `reed_q_soft` adds 2.5–3.5 samples of lag — up to −180 cents at the top of the clarinet. Compensating `reed_phase_delay` analytically in `control()` keeps soft notes in tune across dynamics, which makes a `tilt_hz_soft` stand-in unnecessary on the clarinet.

- **The pressure at which a note starts to sound** (`speak`): on a cylinder the same linearized reed gives it, as the pressure at which |(1 + Y_r)/(1 − Y_r)| makes up for the round-trip loss at the played frequency. For the clarinet it runs from γ 0.38 at the bottom to 0.51 around note 74 and predicts nearly note for note which ones are silent at a given breath: the bore's low-pass takes a fifth of the fundamental up there. With `speak` 0.02 the softest breath blows 2 % above it, and pressure rises a quarter as fast as usual until it meets the profile's own line; louder playing is unchanged. The `tune` table cancels a sharpness that only grows above that pressure, so it fades out toward it. Soft notes then stay within 5 cents. See §6.7.
  On a cone, `speak` opens the embouchure instead. With each branch returning a = −g·e^(−jθ) at the played frequency, the note starts when Re Y_r reaches 2(1 − Σ Re a/(1 + a)); Y_r is proportional to ζ, so the smallest ζ follows directly, and the embouchure is never closed further than `speak` above that. Louder playing, with a wider opening already, is unchanged.

Saxophone-specific: the conical bore is multistable (fundamental, octave, twelfth all available). The reed is nearly quasistatic (`reed_hz` 8 kHz, `reed_q` 0.5): a slow, resonant reed smears the Helmholtz motion's switching and the regime wanders.

- **Double reed — lenticular aperture + narrow cone** (`Exciter::DoubleReed`, oboe and bassoon): two symmetrical arched cane blades form an eye-shaped slit whose central height h and lateral width w(h) ∝ √h shrink to zero together as the blades touch from the corners inward (Almeida, Vergez & Caussé 2007), so the open conductance scales as W(x) = ζ·max(0, 1 + x)^{3/2} (`h * h.sqrt()`, exact GKV closed-form junction solve, linearized reflection phase compensated in `reed_phase_delay`). Because W'(−1) = 0, closure rounds off naturally at pp while rapid opening bursts at mf/ff inject narrow volume-flow pulses rich in upper harmonics — neither `WG_OBOE` nor `WG_BASSOON` needs `tilt_hz_soft`. Their narrow cones + staple/bocal (`apex_hz` 1064 Hz on oboe, 470 Hz on bassoon, with `apex_ratio` 0.16–0.18 standing in for the staple/bocal cavity on the lowest fifth) place the cone's sin²(πf / 2f_apex) peak directly under the characteristic ~1.3 kHz nasal oboe formant and ~520 Hz vocalic bassoon formant, so harmonics 2–4 naturally exceed H1 on low notes. Small chimney tone holes radiate very little during legato transitions (`key_loss` 0.00–0.05, recorded dips −1.2 to −4.0 dB vs −8 to −14 dB on single reeds/brass).

### 4.3 Lips and mouthpiece (trumpet, horn)

The numbers given are examples; the sound documents hold the current ones.

- **Lips and stiffness scale** the same valve equations with the force sign reversed — an *outward-striking* valve, blown open (Fletcher 1993's classification; Campbell, Gilbert & Myers 2021): W(x) = ζ·max(0, h₀ + x), driven by (γ − p_cup) / `valve_stiffness`. Linearizing u = W(x)√(γ − p_cup) around x_dc = Δ₀ / k_v shows that active negative conductance Re(−du/dp) = ζ·√Δ₀·Re(−H_lip(ω))/k_v − W₀/(2√Δ₀) can exceed bore damping only when the rest opening h₀ is small (`rest_opening` 0.03) and the static deflection x_dc is O(1) (`valve_stiffness` 3.15 with similarity-scaled `pressure_soft` 3.5, `pressure_full` 10.0, `zeta` 0.30, `reed_q` 0.37, `lip_ratio` 0.83). Scaling pressure and `valve_stiffness` by K and `zeta` by √K leaves x(t) invariant while raising bore wave pressure by √K so nonlinear wave steepening (`steepen` 12.5) stays in its physical brassiness regime.
- **Mouthpiece cup** : a Helmholtz resonator between lips and bore (UNSW brass pages; Benade: a trumpet mouthpiece "pops" near 800 Hz and raises the impedance peaks near that frequency 3–6×). Cup volume = compliance C, throat/backbore = inertance L plus resistance R, in units of Zc: `cup_hz` = 1/(2π√LC), `cup_z` = √(L/C), `cup_r`. Discretization: the lip flow into the cup solved implicitly with the cup pressure (the same closed form as the reed, with k = dt/C), the throat flow semi-implicitly. The lips are driven by the **cup** pressure.
- **Bell compensation**: as the bore sweeps through resonance, the cup+bore input admittance Y_in traces a circle centered at (1/2R, ωC); on a two-branch cone, subtracting the closed-end cup reflection phase left |Z_in| peaks 15–145 cents flat above `cup_hz`. `cup_cone_main_delay` places the circle point closest to the origin (maximum |Z_in|) directly on the played partial across both sides of `cup_hz`.
- **Input impedance** (`examples/bore_impedance.rs`): sweeps 30–4000 Hz over the exact discrete-time waveguide bore + mouthpiece equations and prints every |Z_in| peak (`ratio:magnitude`, Hz). Without throat loss the peaks near the pop tone grow 40× and the lips run off into multiphonics; with `cup_z` 2.8, `cup_r` 0.55 the peaks rise 2–3× around 800 Hz and stay strong enough in the low register (|Z_in| ≈ 7–15) for every note from E3 (MIDI 52) to C6 (MIDI 84) to **self-oscillate from zero pilot (`seed = 0`)**.
- **Brass fingering**: real valve/partial selection (`brass_fingering`): notes on the same valve combination slur by lip (the lips retune over `slur_ms`), others change bore length.
- **Brassiness**: nonlinear propagation — higher pressure travels faster, so the wave steepens (Hirschberg et al. 1996). Implemented as an amplitude-dependent read position (`steepen` 12.5); how much a sound takes before the partial becomes unstable depends on the rest (trumpet 14, horn 20). It counts samples at 48 kHz whatever the device's rate; otherwise a third of the notes are late or out of tune at 96 kHz.
- **Steepening and key changes**: the steepened read position must take part in the blend between two bore lengths and in the loss during a valve change. Otherwise the bore keeps ringing at its old pitch after a slur, which makes a trumpet very unstable.
- **Buzz** (`buzz`): a player's lips move at the note's pitch before the tube has answered. A round trip of a horn in low B♭ takes 28 ms, and a standing wave needs several, yet recorded low notes reach their level in 40–60 ms. So at the tongue release and at each slur a force at the note's pitch acts on the *lips*, strongest after 22 ms or two round trips and gone after four times that. A sine added to the bore instead has to be weak not to be heard and takes three to five times as long. The notes do not depend on it: every trumpet and horn note also starts from breath noise alone, up to 1.6 s later.

### 4.4 Jet (flute)

Jet-drive model (Fabre & Hirschberg 2000 review; Verge, Coltman): an open–open bore; the acoustic velocity at the embouchure deflects the jet after its transit time (½ period at mf, ∝ 1/√pressure), a tanh edge splits it, and the inverted flow feeds the pipe. Faster breath shortens the transit: pitch rises and the octave takes over, as real overblowing does. `jet_offset` (jet off-centre) gives the even harmonics.

### 4.5 Output path

Radiated sound = the wave leaving the exciter (≈ the wave reaching the open end), then: radiation high-pass (`radiation_hz`: an open end radiates the internal pressure through a high-pass at ~c/2πa), three body resonances (peaking filters), a breath-dependent brightness low-pass (`tilt_hz_soft` → `tilt_hz_full`), the level span (`dynamics_db`), breath noise (follows the tone's level), room, limiter.

Physics note on harmonics: in a closed–open cylinder the **radiated** even harmonics follow the *flow* waveform at the reed, not the mouthpiece pressure (at even harmonics the bore just passes flow; U_end = ±U_reed). Impedance minima therefore do not set them; the asymmetry of the reed's flow (duty cycle, curvature) does. A duty-cycle error δ gives H2/H1 ≈ π·δ.

### 4.6 Articulation in the loop

- **Lips**: the buzz of §4.3 starts the note, not the pilot below; the regime guard remains. A disturbance during a valve change lasts at least one round trip of the tube, or part of the old wave survives it.

- **Tongue release**: the opening ramps over `tongue_ms` (faster when hard); a re-attack while ringing keeps the opening (no click).
- **Pilot and regime guard**: a sine at the intended frequency fed into the bore — a little while the tongue opens (`seed`·30 %; for self-sustained brass, a smooth 22 ms raised-bell tongue-release pulse that vanishes by 100 ms), then by a guard that listens (10 ms heterodyne of the mouthpiece pressure / lip displacement at the target) and drives while the fundamental's power is < 15 % of the oscillation's AC power (`guard_share`; for legacy unscaled profiles, also gated against squared mean blowing pressure). This is the model's equivalent of a player's voicing and ear: on the self-sustained trumpet (`valve_stiffness` 3.15), all 33 notes self-oscillate with `seed = 0`, and the pulse only speeds up partial lock on upper-partial attacks while the guard stays off once locked (`f0-share` 0.56–0.99 across 98/99 probe points). On reeds, a note whose fundamental sinks below −26 dB of the blowing pressure is too soft to sound by itself; it gets a constant push of 5 % of the guard's strength until the next attack (§6.7).
- **Attack voicing**: the loop's loss corner starts just above the fundamental and opens to `loss_hz` over `voicing_ms` × drive^−`voicing_drive_exp` (≤ 4×): the spectrum fills in from the bottom, and louder attacks fill in faster (recorded: clarinet 54 ms at mf, 20 ms at ff).
- **Key changes**: the bore's effective end moves from the old opening to the new one over the key's travel time — two reflection points blended (`slur_ms` for steps; 4 ms for leaps, the recordings' near-instant switch), with overlapping changes measured from the currently blended pitch. The old standing wave no longer fits, decays, and the new one builds. A transition loss peaks mid-key (∝ 4t(1−t), the partly open hole radiates, pad and finger add turbulence): `key_loss` (steps), `leap_loss`, `octave_loss`, over `slur_ms` or `leap_ms`; the radiated wave passes the same region (√ of the round-trip loss). Because a high note makes `f₀ / f_ref` times as many round trips during `dip_s`, the per-trip gain `(1 − loss)` is raised to `f_ref / f₀` (brass takes the loss as given), keeping the standing-wave decay over `dip_s` uniform across registers instead of extinguishing upper-register leaps and cross-fingerings. Octaves are separate because physically they are different gestures: the register key on a sax, a lip slur on brass (same fingering), a real fingering change on the flute. The glide plate keeps a true portamento (the bore length slides).

### 4.7 Stand-ins (not yet physical)

| Stand-in | Stands in for | Remove when |
|---|---|---|
| `dynamics_db` | the reed's soft-playing level (a conical reed jumps to full amplitude at threshold: inverse Hopf bifurcation) | a reed model with a soft onset |
| `tilt_hz_soft/full` | soft playing's rounded excitation | not needed by saxes, clarinet, oboe and bassoon (lenticular `(1+x)^{3/2}` and soft-reed damping); flute and trumpet use it |
| pilot / regime guard, brass `buzz` | the player's voicing, ear and lips | (probably permanent: they choose among several stable notes) |
| `even_low_db`, `even_high_db` (0 in the standard sounds) | the unevenness of a real bore with its holes: recorded upper registers have more of the even harmonics than the model's, a chalumeau fewer (§6.4). With `even_second` they act on the 2nd harmonic alone, which is where the fault is (§6.10) | a tone-hole lattice that reproduces it |
| `key_loss` etc. | hole radiation and turbulence during key motion | a tone-hole model with a time-varying open area |
| brass `key_loss` / `leap_loss` (trumpet 0.05 / 0.6, horn 0.3 / 0.65) | valve passing through blocked positions and the player's lip retuning | a valve/lip-retuning model; the lips + cup otherwise buzz on through any transition |

### 4.8 What can be told without playing

Three questions, three pieces of mathematics (`instrument/waveguide/modes.rs`, `analysis/foresight.rs`).

**In which register does a note start, and how soon?** While a sound is weak, the reed, lips or jet answer in proportion, and the loop is a linear filter closed on itself. Its poles are the solutions s of

$$1 = Y(e^{s})\,Z(e^{s})$$

with Y the linearized admittance of the valve around its rest under pressure (for the jet the same balance with its delay) and Z the impedance of the tube, in the z-domain and with every filter, delay and interpolation of the engine. Each solution is a register: Im s is its frequency, Re s its **growth** per second. Newton's method finds them all. Nothing is fitted, and no sound is computed: all notes of a clarinet at five breaths take 0.02 s.

- The note speaks if its own register grows. It needs about 3 e-folds within the time after which it counts as late, so a growth of 3 / (90 ms + 3 s·Hz / f₀): 27 per second at the bottom of the alto, 32 at the top of the flute.
- Where another register grows faster, the note needs the player, or our pilot, to choose it.
- Against the engine: a weak note rises as fast as foretold, within 5 % on alto and flute, 10 to 20 % on clarinet and oboe. Brass speeds up as it gets louder, so there only the beginning agrees.

`dw-lab registers <sound>` prints the growth of every note and its rivals.

**How far does a slur dip?** The amplitude a of the new note follows

$$\dot a / a = g\,(1 - a^2) + n \ln\!\big(1 - \ell \cdot 4t(1-t)\big)$$

with g its growth, n the round trips per second and ℓ the loss of the moving key per trip. On single reeds this gives the median dip of steps and leaps within about 1 dB, with a scatter of 1 to 2.5 dB between slurs. At octaves the engine dips 2 to 5 dB further, on double reeds 1 to 3 dB and on the flute 4 to 20 dB: there something else does much of it. So `key_loss` and `leap_loss` are worked out on single reeds and searched for on the others.

**Does a sounding note stay put?** Two copies of the loop, one slightly disturbed, drift apart or together; the rate is the largest Lyapunov exponent beside the zero that a mere shift in time gives (for a periodic tone, the logarithm of a Floquet multiplier). Tried outside the repository only. A disturbance dies away in a few ms on the clarinet, in 20 to 100 ms on cones and flutes. That goes with how much the level wavers (rank correlation −0.3 to −0.8), but **not** with the notes that warble. Some loud notes of the trumpet and horn never settle: two runs that differ by 1 in 10⁵ soon differ by 0.5 to 8 % and stay so, hence the tone is not quite periodic. Whether that is heard as roughness is open.

What it does not tell: tone, level, tuning when loud, wrong notes that only appear at full amplitude, slurs on flute and brass.

---

## 5. The waveguide engine: fitting recipe

One card judges, and the search follows the same card (`analysis::card`). It holds everything we can measure about how a sound plays, each line with the value at which it is a fault worth mending:

| Lines | Held against |
|---|---|
| tone, soft to loud, breath of the recordings, above 8 kHz, noise, noise in pulses | recordings (`--recordings`) |
| attack loudness, time and harshness, click | the tongued notes among them, by dynamic |
| dips in slurs | recorded medians of the instrument |
| level and brightness at each breath | a sound whose response feels right (`--like`; the spectral one of the same instrument by default) |
| twelve ways not to stay on the note, at the limiter, sounds only with help | nothing: they are faults by themselves |

The cost is the sum of (value / limit)², so no fault can be bought with another without it showing. The limits are set so that our better sounds stay within them.

1. **Look** — `dw-lab score waveguide:<id> <id> --recordings <folder>` puts the waveguide beside the spectral instrument. `beyondLimit` lists the faults, the costliest first, and `worstNotes` where the tone is furthest off. `dw-lab stability` names the notes that fail, and `dw-lab registers` often says why: they grow too slowly, or another register grows faster (§4.8).
2. **Understand** — change one thing: `--try steepen=8 --try steepen=12,loss=0.9` adds a column for each variant, without rebuilding. `--settle` tunes each variant and gives it its best output path and level first, as the search does; without it a change of the lips mostly shows up as mistuning. `bore_impedance` and `waveguide_probe` (examples of `digiwinds-core`) look inside the tube.
3. **Search** — `dw-lab fit waveguide:<id> new.json --id user:new --recordings <folder>`. Without `--vary` it moves everything that decides how the instrument speaks and sounds at its source (`wgfit::voice`: 20 to 24 parameters by kind of mouthpiece). What needs no search is worked out for every candidate (`wgfit::settle`): tuning, radiation, body, breath tilt, breath curve, level span, `trim`, gain, and on single reeds the losses of slurs (§4.8). The search is CMA-ES in three stages, from few notes and wide steps to more notes and small ones; a candidate that is already too costly is not played to the end. Of three candidates drawn, the one whose notes lack least growth is played (§4.8, what came of it in §6.11). The result is judged on the whole range, and saved only if it is better than the start.
4. **Listen**, against the sound before and the recording. If the ear disagrees with the card, `--weigh tone=3` lets a line count for more, and search again. If the ear hears something that no line shows, a line is missing: add it.
5. **Take over** — `dw-lab diff waveguide:<id> new.json` prints the changed values as source lines of a profile.
6. **What the card does not hold** — `jitter_*` (example `drift`), the tongue parameters by gesture (example `onsets`), and other sample rates. Then `cargo test --release -p digiwinds-core`.

Spectral instruments: [§3](#3-the-spectral-engine). A working order for a new one: `dw-analyze --fit` (steady), `--slurs --fit`, `--drift --fit`, `--crescendo --fit`, then `onsets fit`, and `onsets slurs` over the whole range. The last step matters: a phrase fit can make steps dip so far that they count as re-tongued and drop out of its median.

### 5.1 Working rules

Most lost time comes from measuring, not from the models.

- **One ruler.** Measure model and recording with the same code, windows and conditions, and check it against an independent measure *before* a long search. A 40 ms window hid the holes in slurs, and the search exploited it: 17.5 % of the trumpet's slurs broke while the score improved. A 2 ms window measures wave crests, not attacks.
- **Count failures apart.** A median over the notes that worked hides those that did not. Report the share that failed beside every median, and re-measure "before" when a measure changes.
- **Check what was written.** After applying fitted values, read them back and probe the instrument. An inherited `tune` table that was not written made the horn look mistuned.
- **Vary one thing to test a cause.** Steepening, pilot length and lip damping were each blamed for a fault and cleared by one run each.
- **Repeat an identical run first.** Before blaming the code for a spike, run the same thing again. Load spikes that seemed to come from the hybrid sounds moved between identical runs: they were the machine's. `dw-lab load` therefore reports the code's cost (best of three passes) apart from the paced time.
- **Listen to a player, not only to held notes.** The card holds breath and pitch still. In a piece the soft notes of the clarinet stuttered: a simulated player's vibrato of 2 cents was added to the pitch of the *key*, so every step of it was a slur with its loss, and the note recovered only at the turning points, twice in each turn, 10 times a second. It swung by 5 dB; now by 0.2. That the rate was the same at every pitch showed that it was not the tube. Windows of 12 ms, or the level period by period, show such a thing; a usual spectrogram hardly does.
- **Other sample rates.** Run at 44.1 and 96 kHz too: anything applied per sample must scale with the rate. The trumpet's wave steepening did not, and a third of its notes failed at 96 kHz.
- **A failing test is evidence.** Find out whether test or model is wrong before relaxing either.
- **Say what is running.** Long jobs report progress; one that may take minutes first runs small.
- **Compare at the same breath.** Matching each recording with the breath that suits it best hides a wrong breath response, which is what the player feels first.
- **What the score does not count, the search spends.** It gave away attacks, then roughness, then steady pitch, each time in favour of a better tone. Add the measure, then search again. Hence the one card of §5.
- **A step that solves must see all the costs too.** The first version of `settle` matched the breath response and nothing else: it drove a trumpet into the limiter, and chose a breath curve that left a clarinet's soft notes below the threshold of its reed.
- **Know what the player did.** Recorded *pp* notes of the clarinet and sax fade in over half a second. That is the player's breath, not the attack of the instrument; such notes are left out.
- **Numbers choose candidates, ears decide.** Keep renders of before, after and the recording's register for listening.

---

## 6. What the measurements showed

Numbers are steady-shape distance or card values against the Iowa recordings unless said otherwise (lower is better). They show the size of effects; `dw-lab score` gives the values of the sounds as they are.

Steady shape distance of the two engines:

| Instrument | Spectral | Waveguide |
|---|---|---|
| Alto sax | 4.1 dB | 5.2 dB |
| Clarinet | 4.2 | 5.3 |
| Flute | 3.7 | 5.4 |
| Trumpet | 2.1 | 2.9 |
| French horn | 1.9 | 3.1 |
| Oboe | 4.6 | 6.0 |
| Bassoon | 4.0 | 5.8 |

### 6.1 Why the waveguide brass sounded harsh

The steady tones were not the reason: at equal brightness the waveguides are as clean between the harmonics as the recordings (`examples/texture.rs`). What differed:

- **Breath response.** Soft breath was 8–15 dB louder than on the spectral instrument, and bright, with the recorded pp → ff change of tone squeezed into the lowest breaths. A fit that picks the breath that suits each recording best cannot see this. So `breath_curve`, `dynamics_db`, `gain` and the per-register level table `trim` are set by the spectral instrument at the *same* breath.
- **The limiter.** Upper horn notes ran into it from three quarters of full breath.
- **Two ways of vibrating.** Neighbouring horn notes jumped by 6 dB and low ones by 12–21 cents during a crescendo. More resistance in the cup and more loss in the tube remove it; the stability scan counts both.
- **A kink in the steepening rule** at the 6th partial made level steps of 4–6 dB. Steepening grows with the length of the tube, as a shock does, and falls off smoothly with the partial.
- **Wavering that is too fast.** The slow wavering of pitch and pressure is filtered noise with a weak fast tail, and a long tube turns that into noise between the harmonics. `drift_hz` limits how fast the two may waver and keeps their size: on the horn it lowers that noise by about 7 dB at 2–5 kHz (`examples/between_harmonics.rs` in `digiwinds-app`). It does nothing for the woodwinds. See §6.10.

### 6.2 What the fitting tool reaches

`dw-lab fit waveguide:<id>`, 400 candidates, takes one to three minutes on 16 threads. It improves mainly how notes speak, slur and answer breath. A search is one throw: the same instrument can end at 20 or at 24. Run it again from its result, or from another start, before concluding that a limit is the model's.

### 6.3 Why the hybrids warble

A hybrid adds a waveguide and a spectral half of the same note. Each has its own pitch: the waveguide's comes out of the bore, a few cents from the spectral one's, and both drift. So every partial of a held note swells and sinks by 1.5–3 dB, which neither half does alone. With the parameter `lock` the spectral half follows the phase of the waveguide's fundamental (a phase-locked loop that may correct 34 cents, more in the first periods of a note), and the two are one tone. The share of held notes that warble falls from 23–74 % to 0–10 %, and neighbouring notes become equally loud. The `-locked` sounds in `sounds/alternatives/hybrid` have it.

### 6.4 How close a tone can come, and what was missing

`examples/tone_limit.rs` asks two things of the recordings: how much a note differs from its neighbours in the *same* recording (a model without that note's own irregularities cannot come closer), and what would be left of the model's error with a fixed filter or a fixed correction for each harmonic of each register.

- Every tone hole and fingering colours its note: woodwind notes differ by 3–4 dB from their neighbours, brass by 1–1.5 dB. The card's limit of 3 dB is out of reach for woodwinds, and the spectral instruments are close to what is possible.
- The waveguide woodwinds shared one fault: in the upper register the 2nd harmonic was too weak and the 3rd too strong. On the cones one cause is `apex_max` (§4.1): 0.4 to 0.46 is better than 0.5, so the search may move it.
- For what remains, the output path has a balance of even against odd harmonics for each register. `wgfit::settle` works it out, and leaves at least a quarter of the power in odd harmonics, or low notes are taken for an octave higher.

### 6.5 A clarinet with a register hole

`vent` is the width of a register hole relative to the bore; 0, as in the standard clarinet, is none. With one, the notes from `register_break` up to 13 semitones above it are played on a tube three times as long, and the hole, a third of the way down, moves the tube into its second register. Its outer end loses part of the wave to the air jet (Szwarcberg et al., see [§9](#9-references)). Notes above keep the short tube, as real ones have fingerings of their own.

`examples/register_hole.rs` slurs twelfths on one breath. Widths from 0.2 to 0.3 work from breath 60 up at 44.1, 48 and 96 kHz; a clarinet has about 0.2; at 0.12 most notes stay in the low register. The hole must sit at the note's own node, which is closer to the reed than a third of the tube by the length the reed adds. Fitted against a control with the same search, it changes register for the real reason but does not come closer to the recordings (card 18.4 against 17.2, deeper slur dips). It is the alternative `clarinet-register-hole`.

### 6.6 Judged by players the sounds were not fitted to

All fits are made with the Iowa recordings. `crates/digiwinds-app/examples/other_players.rs` asks other players: the ten chorales of ChoraleBricks. One fixed filter for room and microphone is fitted on half of the songs and tested on the other half.

- **The sounds are about as close to these players as another player (Iowa) is**, or closer. A tone error of 4 to 5 dB is what players, instruments and rooms differ by, not a fault to fit away.
- **A better tone on the Iowa notes is partly that one player.** A tone fit should be confirmed here before it replaces a sound.
- It judges only the middle of each range and steady tone, not dynamics or slurs.

### 6.7 Notes that were silent when blown softly

`examples/soft_notes.rs` maps, for each breath, which notes speak, tongued and slurred. Below the pressure at which a note starts to sound:

- A clarinet was silent in its upper register at soft breath. More pressure or less treble loss helps; reed damping, wall loss and noise hardly do. A higher `pressure_soft` for all would cost the low notes their pianissimo, so each note gets its own (`speak`, §4.2).
- On saxophones, the top of the oboe and the highest bassoon note the regime guard hid the fault: it let a note die away, started it again, and so on about twice a second. A small constant push holds such a note; one that follows the level makes it jump.
- The attack's voicing starts with a darker tube, which also took part of the fundamental, so soft notes waited below their threshold for up to 0.9 s. Sparing the fundamental near the threshold brings them to 50–135 ms.

### 6.8 Saxophones that hold soft notes by themselves

The helper may start a note, which is its job on a cone with several notes to choose from, but the note must then go on without it. The card checks this ("sounds only with help") at breath 20, 45 and 80. With `speak`, which opens the embouchure for high notes, and a search from an earlier fit, the refitted alto holds its notes by itself. The tenor and soprano refits are that alto with its frequencies scaled by the size of the horn, then a short search against the breath response of the spectral saxophones; no recordings of them were used, so their tone is derived from the alto. They are the `-refit` alternatives.

### 6.9 Oboe and bassoon

Further searches from the best earlier fits found little more. The refits mend notes out of tune, warbles and shifts when blown harder; against a player they were not fitted to, their tone is as close as the standard sounds'. Bringing a sound to another loudness can spoil it: at the loudness of the standard bassoon, 7 % of the refit's notes reach the limiter, so it is 1.3 dB softer.

### 6.10 Three things settled before fine tuning

All three are options, off in the standard sounds.

**What the sample rate folds back.** Woodwinds: nothing that matters, their breath noise lies 10 dB or more above it. Brass: tones between the harmonics that stand out of the noise, worst on high loud notes. `double_rate` computes the tube and the lips at twice the device's rate and halves it with a 12th-order half-band filter. With it and `drift_hz` 20 the difference in noise between model and recording drops from 4.4 to 0.3 dB on the trumpet and 1.6 dB on the horn, at about 1.1 % of a period instead of 0.6 %. At 88.2 kHz or more the switch does nothing.

**Which even harmonics are wrong** (`crates/digiwinds-app/examples/even_harmonics.rs`). It is the 2nd harmonic: too strong in the clarinet's low register, too weak on the flute; the 4th and higher are right. `even_second` lets the register's two output values act there only, through a band-pass that follows the pitch. It helps tone by up to 0.5 dB. The cause in the bore is not found.

**Do notes start, however they are started?** The card's line "starts missed" tries nine: breath 30, 70 and 115, reached at once, in 50 and in 150 ms. No note ends on a wrong pitch; what is missed comes late, mostly at soft breath. The spectral clarinet takes 0.4 to 0.7 s to arrive at breath 25.

### 6.11 Does it help to calculate first?

The search of §5 with the growth rates of §4.8, against one without, four runs per instrument with the same time: the cost ends 10 % lower over five instruments (flute, alto and oboe gain most, the clarinet nothing). What improves is how notes speak and connect, not tone. The same equation can point at a fault directly: a clarinet whose slurs break has too deep a `leap_loss`; lowering it mends them (the alternative `clarinet-smooth-slurs`).

### 6.12 Breath noise that sounded like a coding artefact

Soft clarinet notes had noise that seemed tied to the tone, like a rounding error. It was the breath noise: `turbulence` is part of the blowing pressure, and the reed shuts it off in every period. Recorded clarinet noise pulses by 2 to 5 dB within a period, the model's by 14 to 20. `turbulence_steady` lets a share of the noise in behind the valve, as if the air went on whirling in the mouthpiece; level, tone and pitch stay. At 0.95 the excess falls to about 2 dB or less on the reeds. The card's line "noise in pulses" measures it. Flutes do not use the setting: a jet is never shut off.

### 6.13 Longer searches with calculation first

Searches of 500 candidates, from the refit with `turbulence_steady` 0.95, ended lower than searches from the standard sound, gaining 5 to 7 % on the card; most of the gain over the refits is the steady noise, which costs no search. Tone stays where it was. A search tends to make a sound softer, which counts as a better level at each breath: hold the loudness of the start. These are the `-fine` alternatives.

---

## 7. Tried and rejected

Each was implemented and measured; kept here so it is not repeated without a new idea.

| Idea | Why it seemed right | What happened |
|---|---|---|
| Write a full-amplitude sine into the sax bore at note-on | selects the fundamental regime | it did, but the note started at full level in one sample: a "click" (2 ms rise, +9 dB high-band burst) |
| Sax apex `apex_hz` 1500–2700 | a guess, then "physical" for a shorter mouthpiece | low notes oscillated with almost **no fundamental** (H2/H3 10–25 dB above H1) while YIN still reported the right pitch |
| Mouthpiece without throat loss | lossless lumped model | impedance peaks near the pop tone ×40, lips ran into multiphonics (YIN read −2400 to −2800 cents) |
| Throat resistance acting only on the oscillating flow | real viscous loss ∝ √f is negligible at DC | the steady cup pressure had been what kept the lips from being blown wide open; without it the trumpet stopped oscillating. Lip stiffness vs blowing pressure is not set by anything else in the normalization |
| Clarinet register hole without loss (side branch at ⅓ of a 3× longer bore for the clarion) | it perturbs exactly the even harmonics (antinode at the hole) | clarion notes fell to the detuned first mode without the pilot; with it, H2 changed by < 2 dB. With the loss of the hole's air jet it works, see §6.5 |
| Softer closing of the horn's lips (contact spread out, or a short opening for a small gap) | an abrupt closing makes tones that the sample rate folds back between the harmonics | less than 1 dB in what is heard, at four softnesses of each kind. The trumpet's lips never close fully. The noise came from elsewhere, see §6.1 |
| Length-scaled loss for the clarion (g³) | the clarion's air column is 3× longer | no measurable H2 change: the radiated even harmonics follow the reed flow, not the impedance minima (§4.5) |
| Linear-phase (FIR) loss filter | IIR dispersion detunes upper resonances, skewing the square wave | clarion H2 +3.6 dB at first, but after the output fit the overall shape was worse (6.6 vs 6.0 dB) and H2 the same |
| Lower reed resonance for clarion H2 | harmonics near the reed resonance | ≤ 2 dB effect, and cracking at the top |
| Soft reed on the clarinet *without* reed-phase compensation | the same mechanism that replaced the tilt on the saxes | pulled soft notes flat (up to −40 cents at the top; tuning is calibrated at mf) for 0.1–0.2 dB of shape; **it works** once `reed_phase_delay` compensates the reed's reflection lag |
| Dalmont curved-lay exponent `(1+x)^α`, GKV reed-piston flow `−S_r·dx/dt`, allpass bell dispersion, or fixed-position 15 cm register hole for clarinet H2 | candidate physical sources of chalumeau/clarion even-harmonic split | curved lay raised H2 uniformly in both registers; piston flow shifted H2 ≤ 2 dB; allpass dispersion moved H2 in individual notes but cancelled across the register; a fixed 15 cm register shunt quenched notes whose antinode hit the hole (MIDI 71, 76) |
| Fitting `tongue_speed` with step attacks | it shapes attacks | every fitted attack is a step (strength 1), so the parameter only rescales `attack_ms`; it drifted until breath attacks took 416 ms (flute) |
| Fitting `attack_pitch_exp` on medians | it shapes the attack across the range | the problem (a 6 ms build-up clicking on the top three notes) is invisible to medians |
| Trumpet cup started at a real mouthpiece's 800 Hz (joint search) | Benade's pop tone | worse than from 1.7 kHz (4.2 % failing, 3.8 dB): `cup_hz` of the trumpet is an effective value. The horn's stayed at 764 Hz |
| Longer pilot in the bore for low notes | 22 ms is under two periods | no effect: the lips, not the air column, are slow (Q ≈ 10 at 50 Hz) |
| More lip damping for low notes | faster response | more late notes, less tone |
| Slur dips measured in 40 ms windows | cheap | hid holes of 20 dB; the search then deepened the losses until 17 % of slurs broke off. The scan now measures as `phrase` does |
| Less steepening for the horn (16 instead of 20) | fewer missed slurs | shape 4.8 instead of 3.5 dB |
| Oboe without the pilot, against warbling | the pilot chooses the register, so it might also pull at a sounding note | the oboe's warbling went, but other notes failed; alto, tenor and bassoon warbled more |
| Smooth delay stretch for slurs | continuous pitch | resamples the old wave into the new pitch: 7–15 ms glides and −1 dB dips on leaps (recordings: 0–2.5 ms, −8 to −14 dB) |

---

## 8. Known limits

- **Clarinet chalumeau even harmonics**: the 2nd harmonic of the low register is −25 to −32 dB against −37 to −39 dB recorded. A lower ζ mends it at the cost of the upper register: one note-independent pressure window cannot place the low register deep in beating and the upper at threshold without coupling embouchure to pitch, or a full tone-hole lattice.
- **Horn waveguide**: leaps switch at once where recorded ones glide for 50 ms; wide slurs down to the lowest octave are the ones that miss; A♭2–B2 drop 10–18 cents when blown hard; steepening, lip ratio and lip damping end at the edge of their ranges. Hand stopping and the F side's own resonances are not modelled.
- **Loud notes that are not periodic** (§4.8): some trumpet and horn notes never settle. Whether that is heard as roughness is not known.
- **Slurs on flute, double reeds and brass** dip deeper than the equation of §4.8 says. What else takes the level there is not known.
- **Locked hybrids** (§6.3): some notes still settle late, the clarinet misses more slurs, and oboe and duduk shift more when blown harder.
- **Judged by measurement.** Most of the options above, and the alternatives, have not been compared by ear.

---

## 9. References

Books and theses:

- A. H. Benade, *Fundamentals of Musical Acoustics*, Oxford University Press, 1976 — tone-hole lattice cutoff, mouthpiece popping frequency, regimes of oscillation.
- N. H. Fletcher, T. D. Rossing, *The Physics of Musical Instruments*, 2nd ed., Springer, 1998.
- A. Chaigne, J. Kergomard, *Acoustics of Musical Instruments*, Springer, 2016 — reed models, conical bores and the cylindrical-saxophone equivalence, brass.
- M. Campbell, J. Gilbert, A. Myers, *The Science of Brass Instruments*, Springer, 2021 — lips, mouthpieces, bells.
- J. O. Smith III, *Physical Audio Signal Processing*, CCRMA (online book) — digital waveguides, scattering junctions.
- W. E. Worman, *Self-sustained nonlinear oscillations of medium amplitude in clarinet-like systems*, PhD thesis, Case Western Reserve University, 1971.
- V. Välimäki, *Discrete-time modeling of acoustic tubes using fractional delay filters*, PhD thesis, Helsinki University of Technology, 1995.
- G. P. Scavone, *An acoustic analysis of single-reed woodwind instruments with an emphasis on design and performance issues and digital waveguide modeling techniques*, PhD thesis, Stanford, 1997.

Papers:

- M. E. McIntyre, R. T. Schumacher, J. Woodhouse, "On the oscillations of musical instruments", JASA 74(5), 1983.
- J.-P. Dalmont, J. Gilbert, S. Ollivier, "Nonlinear characteristics of single-reed instruments: quasistatic volume flow and reed opening measurements", JASA 114(4), 2003.
- A. Almeida, C. Vergez, R. Caussé, "Quasi-static non-linear characteristics of double-reed instruments", JASA 121(1), 2007 — lenticular double-reed slit geometry.
- Ph. Guillemain, J. Kergomard, Th. Voinier, "Real-time synthesis of clarinet-like instruments using digital impedance models", JASA 118(1), 2005.
- N. H. Fletcher, "Autonomous vibration of simple pressure-controlled valves in gas flows", JASA 93(4), 1993 — inward/outward-striking valves.
- S. Adachi, M. Sato, "Trumpet sound simulation using a two-dimensional lip vibration model", JASA 99(2), 1996.
- A. Hirschberg, J. Gilbert, R. Msallam, A. P. J. Wijnands, "Shock waves in trombones", JASA 99(3), 1996.
- B. Fabre, A. Hirschberg, "Physical modeling of flue instruments: a review of lumped models", Acta Acustica 86, 2000.
- A. de Cheveigné, H. Kawahara, "YIN, a fundamental frequency estimator for speech and music", JASA 111(4), 2002.
- T. I. Laakso, V. Välimäki, M. Karjalainen, U. K. Laine, "Splitting the unit delay", IEEE Signal Processing Magazine 13(1), 1996.
- M. R. Schroeder, "Synthesis of low-peak-factor signals and binary sequences with low autocorrelation", IEEE Trans. Inf. Theory 16, 1970 — the spectral engine's partial phases.
- J. A. Nelder, R. Mead, "A simplex method for function minimization", Computer Journal 7, 1965.

- N. Szwarcberg, T. Colinot, C. Vergez, M. Jousserand, "Second register production on the clarinet", 2024 — https://arxiv.org/abs/2404.07540 (jet losses at the register hole).

Web (UNSW Music Acoustics, J. Wolfe et al.; start at https://www.phys.unsw.edu.au/jw/basics.html):

- Brass acoustics — https://www.phys.unsw.edu.au/jw/brassacoustics.html (lip valve, soft vs loud, mouthpiece as Helmholtz resonator, pedal notes, bell).
- Clarinet acoustics — https://www.phys.unsw.edu.au/jw/clarinetacoustics.html (odd harmonics in the chalumeau, "the systematic difference between odd and even harmonics almost disappears" in the clarion, register holes, tone-hole end effects).
- Saxophone acoustics — https://www.phys.unsw.edu.au/jw/saxacoustics.html.
- Clarinet and saxophone articulations — https://www.phys.unsw.edu.au/jw/articulations.html.
- Air speed and blowing pressure — https://www.phys.unsw.edu.au/jw/air-speed.html.
- Cutoff frequencies and cross-fingering — https://www.phys.unsw.edu.au/jw/cutoff.html.
- Cone angle and bell diameter — https://www.phys.unsw.edu.au/jw/bore-angle.html.
- J. Wolfe, "The acoustics of woodwind instruments", Acoustics Today 2018 — https://www.phys.unsw.edu.au/jw/reprints/Wolfe_AT2018.pdf.

Data: University of Iowa Musical Instrument Samples — https://theremin.music.uiowa.edu/MIS.html; Philharmonia Orchestra sound samples — https://philharmonia.co.uk/resources/sound-samples/ (their terms apply); ChoraleBricks — https://zenodo.org/records/20849469 (CC BY 4.0).
