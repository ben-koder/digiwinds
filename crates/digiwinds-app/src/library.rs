//! The sounds that can be played. Identity is a runtime value: a stable string id, and a small
//! `Copy` handle (the position in this library) for the audio thread and status.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use digiwinds_core::render::Model;
use digiwinds_core::synth::SynthExt;
use digiwinds_core::{EngineKind, EwiPatch};

use crate::document::{self, About};

/// The sound documents of the repository's `sounds` folder, by file name.
const BUILT_IN: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/sounds.rs"));

pub type SoundHandle = u32;

/// Where a sound came from; factory sounds are read-only and edited as forks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    Factory,
    /// A program of the loaded EWI bank.
    Bank(u8),
    /// A sound document.
    File(PathBuf),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sound {
    /// `flute`, `waveguide:flute`, `hybrid:dw-duduk`, `ewi:dw-lyric-reed`, `user:…`.
    pub id: String,
    /// What engine A/B keeps: the same instrument has the same value in every engine.
    pub instrument: String,
    /// The instrument this is another version of. It also links a sound to other engines.
    pub family: Option<String>,
    pub name: String,
    pub ref_note: u8,
    pub about: About,
    pub model: Model,
    pub origin: Origin,
}

impl Sound {
    pub fn engine(&self) -> EngineKind {
        self.model.kind()
    }

    /// What versions of one instrument have in common, in every engine.
    pub fn family(&self) -> &str {
        self.family.as_deref().unwrap_or(&self.instrument)
    }
}

/// The instrument a sound's id names: `flute` for `waveguide:flute`. A sound of the user's is an
/// instrument of its own.
pub fn instrument_of(id: &str) -> &str {
    match id.split_once(':') {
        Some((engine, instrument)) if EngineKind::from_id(engine).is_some() => instrument,
        _ => id,
    }
}

/// The id of a built-in sound.
pub fn built_in_id(engine: EngineKind, instrument: &str) -> String {
    match engine {
        EngineKind::Spectral => instrument.into(),
        engine => format!("{}:{instrument}", engine.id()),
    }
}

#[derive(Debug, Clone, Default)]
pub struct Library {
    sounds: Vec<Sound>,
}

impl Library {
    /// The built-in sounds: the standard set and its alternatives, read from their documents.
    pub fn factory() -> Self {
        static READ: OnceLock<Library> = OnceLock::new();
        let read = || {
            let mut library = Library::default();
            for (file, text) in BUILT_IN {
                // They are part of the program: a test reads them all.
                let doc = document::parse(text).unwrap_or_else(|e| panic!("sounds/{file}: {e}"));
                library.add(doc.into_sound(Origin::Factory));
            }
            library
        };
        READ.get_or_init(read).clone()
    }

    /// Adds the programs of an EWI bank as `ewi:program-NN` (display numbers).
    pub fn add_bank(&mut self, patches: &[EwiPatch]) {
        for patch in patches {
            let display = patch.internal_program.to_display().get();
            self.add(Sound {
                id: program_id(display),
                instrument: format!("program-{display:02}"),
                family: None,
                name: patch.name_string(),
                ref_note: 60,
                about: About::default(),
                model: Model::Ewi { patch: Some(Box::new(patch.clone())), ext: SynthExt::NONE },
                origin: Origin::Bank(display),
            });
        }
    }

    /// Loads every `*.json` sound document in `dir`. A missing directory is an empty one; a file
    /// that does not load is reported and left alone.
    pub fn load_dir(&mut self, dir: &Path) -> Vec<String> {
        let mut problems = Vec::new();
        let Ok(entries) = std::fs::read_dir(dir) else { return problems };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        paths.sort();
        for path in paths {
            match document::load(&path) {
                Ok(doc) if self.find(&doc.id).is_some() => {
                    problems.push(format!("{}: the id {} is already taken", path.display(), doc.id));
                }
                Ok(doc) => {
                    self.add(doc.into_sound(Origin::File(path)));
                }
                Err(e) => problems.push(format!("{}: {e}", path.display())),
            }
        }
        problems
    }

    /// Adds a sound, or replaces the one with the same id (its handle stays).
    pub fn add(&mut self, sound: Sound) -> SoundHandle {
        match self.sounds.iter().position(|s| s.id == sound.id) {
            Some(i) => {
                self.sounds[i] = sound;
                i as SoundHandle
            }
            None => {
                self.sounds.push(sound);
                (self.sounds.len() - 1) as SoundHandle
            }
        }
    }

    pub fn get(&self, handle: SoundHandle) -> Option<&Sound> {
        self.sounds.get(handle as usize)
    }

    pub fn find(&self, id: &str) -> Option<(SoundHandle, &Sound)> {
        self.sounds.iter().position(|s| s.id == id).map(|i| (i as SoundHandle, &self.sounds[i]))
    }

    /// The sound of `instrument` in `engine`.
    pub fn of(&self, engine: EngineKind, instrument: &str) -> Option<(SoundHandle, &Sound)> {
        self.sounds
            .iter()
            .position(|s| s.engine() == engine && s.instrument == instrument)
            .map(|i| (i as SoundHandle, &self.sounds[i]))
    }

    /// The name to show: without the id it starts with, the engine (told beside it) and what a
    /// bank file adds in square brackets. `dw-duduk · Armenian Duduk` is an *Armenian Duduk*.
    pub fn title(&self, sound: &Sound) -> String {
        let name = sound.name.split(" [").next().unwrap_or_default().trim();
        let mut title = name.split_once(" · ").map_or(name, |(_, name)| name).to_string();
        // `Oboe (hybrid)` and `Oboe (hybrid, locked)`.
        for (engine, rest) in [(" (hybrid)", ""), ("(hybrid, ", "(")] {
            title = title.replace(engine, rest);
        }
        // A version is called after its instrument: `dw-midnight-sax (locked)`.
        let family = sound.family.as_deref().and_then(|family| self.of(sound.engine(), family));
        match family {
            Some((_, of)) if of.id != sound.id && title.starts_with(&of.instrument) => {
                title.replacen(&of.instrument, &self.title(of), 1)
            }
            _ => title,
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Sound> {
        self.sounds.iter()
    }

    /// All sounds, each instrument followed by its other versions in the same engine.
    pub fn listed(&self) -> Vec<&Sound> {
        let first = |sound: &Sound| {
            let of = self.of(sound.engine(), sound.family());
            of.map_or_else(|| self.find(&sound.id), Some).map(|(handle, _)| handle)
        };
        let mut all: Vec<&Sound> = self.sounds.iter().collect();
        // Sorting keeps the order of equals; the instrument itself was there first.
        all.sort_by_cached_key(|sound| (first(sound), sound.family.is_some()));
        all
    }
}

pub fn program_id(display: u8) -> String {
    format!("ewi:program-{display:02}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn titles_name_the_instrument_and_nothing_else() {
        let library = Library::factory();
        let title = |id: &str| library.title(library.find(id).unwrap().1);
        assert_eq!(title("synth:dw-lyric-reed"), "Lyric Reed");
        assert_eq!(title("ewi:dw-lyric-reed"), "Lyric Prime");
        assert_eq!(title("hybrid:oboe"), "Oboe");
        assert_eq!(title("hybrid:oboe-locked"), "Oboe (locked)");
        assert_eq!(title("hybrid:dw-midnight-sax-locked"), "Soul Tenor Sax (locked)");
        for sound in library.iter() {
            let title = library.title(sound);
            assert!(!title.is_empty() && !title.contains("dw-") && !title.contains('['), "{}: {title}", sound.id);
        }
    }

    use super::*;

    #[test]
    fn factory_ids_are_unique_and_engine_variants_share_an_instrument() {
        let library = Library::factory();
        let mut ids: Vec<&str> = library.iter().map(|s| s.id.as_str()).collect();
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count);
        let (_, spectral) = library.of(EngineKind::Spectral, "clarinet").unwrap();
        let (_, waveguide) = library.of(EngineKind::Waveguide, "clarinet").unwrap();
        assert_eq!((spectral.id.as_str(), waveguide.id.as_str()), ("clarinet", "waveguide:clarinet"));
    }

    #[test]
    fn versions_follow_their_instrument() {
        let library = Library::factory();
        let listed = library.listed();
        assert_eq!(listed.len(), library.iter().count());
        for pair in listed.windows(2) {
            if let Some(family) = &pair[1].family {
                assert_eq!((pair[0].engine(), pair[0].family()), (pair[1].engine(), family.as_str()), "{}", pair[1].id);
            }
        }
        for sound in library.iter() {
            assert_eq!(sound.id, built_in_id(sound.engine(), &sound.instrument));
            assert!(library.of(sound.engine(), sound.family()).is_some(), "{} is a version of nothing", sound.id);
        }
    }

    #[test]
    fn replacing_a_sound_keeps_its_handle() {
        let mut library = Library::factory();
        let (handle, sound) = library.find("flute").unwrap();
        let renamed = Sound { name: "Renamed".into(), ..sound.clone() };
        assert_eq!(library.add(renamed), handle);
        assert_eq!(library.get(handle).unwrap().name, "Renamed");
    }
}
