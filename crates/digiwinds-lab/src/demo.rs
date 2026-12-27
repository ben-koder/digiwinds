//! `dw-lab demo`: a piece as a listener would hear it who tries one instrument after the other.

use digiwinds_app::demo;
use digiwinds_app::library::{Library, Sound};
use digiwinds_app::session::{Session, Setup};

pub struct Played {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    /// The sounds and the second each was chosen at.
    pub sounds: Vec<(String, f64)>,
}

/// Plays the piece `id` with `sounds` in turn (else the first that suits it), each for as long.
/// `alone` leaves out the band.
pub fn play(mut library: Library, id: &str, sounds: Vec<Sound>, alone: bool, rate: u32) -> Result<Played, String> {
    const FRAMES: usize = 256;
    let ids = || demo::pieces().iter().map(|p| p.id.as_str()).collect::<Vec<_>>().join(", ");
    let piece = demo::pieces().iter().find(|p| p.id == id).ok_or_else(|| format!("the pieces are {}", ids()))?;
    let mut chosen: Vec<String> = sounds.iter().map(|s| s.id.clone()).collect();
    for sound in sounds {
        library.add(sound);
    }
    if chosen.is_empty() {
        chosen.push(piece.suggested[0].clone());
    }
    let (mut session, mut stage, _) = Session::new(library, Setup::default(), rate as f32);
    session.select_id(&chosen[0])?;
    stage.begin_callback();
    session.tick();
    session.play_piece_alone(id, alone)?;
    let seconds = session.performing().map_or(0.0, |p| f64::from(p.seconds));
    let frames = (seconds * f64::from(rate)) as usize;
    let mut out = Played { left: vec![0.0; frames], right: vec![0.0; frames], sounds: Vec::new() };
    let each = seconds / chosen.len() as f64;
    for (i, (left, right)) in out.left.chunks_mut(FRAMES).zip(out.right.chunks_mut(FRAMES)).enumerate() {
        let now = (i * FRAMES) as f64 / f64::from(rate);
        if let Some(sound) = chosen.get(out.sounds.len()).filter(|_| now >= each * out.sounds.len() as f64) {
            session.select_id(sound)?;
            out.sounds.push((sound.clone(), (now * 10.0).round() / 10.0));
        }
        stage.begin_callback();
        stage.render(left, right);
        session.tick();
    }
    Ok(out)
}
