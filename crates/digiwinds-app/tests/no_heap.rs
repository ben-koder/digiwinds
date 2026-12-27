//! The audio callback must not touch the heap: run the stage through playing, switches, edits,
//! panic and recording with a counting allocator.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use digiwinds_app::library::Library;
use digiwinds_app::session::{Session, Setup};
use digiwinds_app::stage::Stage;
use digiwinds_app::take::Take;
use digiwinds_core::{EngineKind, FxMode, FxParams};

thread_local! {
    static WATCHING: Cell<bool> = const { Cell::new(false) };
    static OPERATIONS: Cell<u32> = const { Cell::new(0) };
}

struct Counting;

fn count() {
    let _ = WATCHING.try_with(|w| {
        if w.get() {
            OPERATIONS.with(|o| o.set(o.get() + 1));
        }
    });
}

// SAFETY: every call is passed unchanged to the system allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count();
        System.dealloc(ptr, layout)
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count();
        System.realloc(ptr, layout, new_size)
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// One callback, counting what it allocates or frees.
fn callback(stage: &mut Stage, midi: &[[u8; 3]]) -> u32 {
    let [mut left, mut right] = [[0.0f32; 441]; 2];
    OPERATIONS.with(|o| o.set(0));
    WATCHING.with(|w| w.set(true));
    stage.begin_callback();
    for [status, d1, d2] in midi {
        stage.midi(u32::from(*status) | u32::from(*d1) << 8 | u32::from(*d2) << 16, Some(1));
    }
    stage.render(&mut left, &mut right);
    WATCHING.with(|w| w.set(false));
    OPERATIONS.with(Cell::get)
}

#[test]
fn the_audio_callback_does_not_use_the_heap() {
    let setup = Setup { engine: EngineKind::Spectral, instrument: "clarinet".into(), ..Setup::default() };
    let (mut session, mut stage, _) = Session::new(Library::factory(), setup, 48_000.0);
    let play: &[[u8; 3]] = &[[0xb0, 2, 100], [0x90, 62, 100], [0xe0, 0, 70], [0xb0, 5, 70]];
    let release: &[[u8; 3]] = &[[0x80, 62, 0], [0xb0, 2, 0]];
    let check = |stage: &mut Stage, session: &mut Session, what: &str| {
        for (i, midi) in [play, release, &[]].into_iter().enumerate() {
            assert_eq!(callback(stage, midi), 0, "{what}, callback {i}");
        }
        session.tick();
    };
    // The counter does see allocations.
    OPERATIONS.with(|o| o.set(0));
    WATCHING.with(|w| w.set(true));
    drop(std::hint::black_box(Box::new(1u8)));
    WATCHING.with(|w| w.set(false));
    assert_eq!(OPERATIONS.with(Cell::get), 2);
    check(&mut stage, &mut session, "start");
    for (engine, instrument) in [
        (EngineKind::Waveguide, "flute"),
        (EngineKind::Hybrid, "dw-midnight-sax"),
        (EngineKind::Ewi, "dw-lyric-reed"),
        (EngineKind::Synth, "dw-vox-seraph"),
        (EngineKind::Spectral, "trumpet"),
    ] {
        session.select(Some(engine), Some(instrument), None).unwrap();
        check(&mut stage, &mut session, instrument);
    }
    session.set_fx(FxParams { mode: FxMode::Custom, ..FxParams::default() }).unwrap();
    session.set_floor(10).unwrap();
    session.audition().unwrap();
    check(&mut stage, &mut session, "settings");
    session.start_recording(0).unwrap();
    session.select(None, Some("flute"), None).unwrap();
    check(&mut stage, &mut session, "recording");
    let take = Take::read(include_bytes!("../../../testdata/fixtures/phrase.jsonl").as_slice()).unwrap();
    session.shelf().lock().unwrap().keep(take);
    for _ in 0..3 {
        session.play_take(None).unwrap();
        check(&mut stage, &mut session, "playing a take");
        for _ in 0..200 {
            assert_eq!(callback(&mut stage, &[]), 0, "inside a take");
        }
        session.tick();
    }
    session.play_piece("saints").unwrap();
    for i in 0..1500 {
        match i {
            400 => session.select_id("waveguide:flute").map(drop).unwrap(),
            700 => session.press(64, 0.7).unwrap(),
            720 => session.press(67, 0.7).unwrap(),
            740 => session.release(67).unwrap(),
            760 => session.release(64).unwrap(),
            1400 => session.stop_playing().unwrap(),
            _ => {}
        }
        assert_eq!(callback(&mut stage, &[]), 0, "inside a piece, callback {i}");
        session.tick();
    }
    session.panic();
    session.stop_recording().unwrap();
    check(&mut stage, &mut session, "panic");
}
