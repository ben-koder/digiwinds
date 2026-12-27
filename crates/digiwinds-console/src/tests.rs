use super::*;
use ratatui::backend::TestBackend;
use ratatui::Terminal;

fn console() -> Console {
    let programs = (0..5).map(|d| Program { display: d, name: format!("Patch {d}") }).collect();
    Console::new(Settings { auto_audition: false, ..Settings::default() }, programs)
}

fn typed(c: &mut Console, text: &str) -> Vec<Action> {
    for ch in text.chars() {
        assert!(c.key(Key::Char(ch)).is_empty(), "typing {ch:?} acted at once");
    }
    c.key(Key::Enter)
}

#[test]
fn number_chooses_an_instrument_and_e_chooses_the_engine() {
    let mut c = console();
    assert_eq!(
        typed(&mut c, "e 3"),
        vec![Action::Select { engine: EngineKind::Waveguide, instrument: "tenor-sax".into() }]
    );
    assert_eq!(
        typed(&mut c, "3"),
        vec![Action::Select { engine: EngineKind::Waveguide, instrument: "clarinet".into() }]
    );
    // No space needed, and the instrument is kept across engines (A/B).
    assert_eq!(
        typed(&mut c, "e2"),
        vec![Action::Select { engine: EngineKind::Spectral, instrument: "clarinet".into() }]
    );
    assert!(typed(&mut c, "e 9").is_empty());
    assert!(typed(&mut c, "42").is_empty());
}

#[test]
fn ewi_engine_numbers_are_bank_programs() {
    let mut c = console();
    assert_eq!(
        typed(&mut c, "3"),
        vec![Action::Program(3), Action::Select { engine: EngineKind::Ewi, instrument: "tenor-sax".into() }]
    );
    assert_eq!(c.settings().program, 3);
    assert!(typed(&mut c, "77").is_empty(), "program not in the bank");
}

#[test]
fn names_choose_by_prefix_and_ambiguity_is_reported() {
    let mut c = console();
    typed(&mut c, "e 2");
    assert_eq!(typed(&mut c, "fl"), vec![Action::Select { engine: EngineKind::Spectral, instrument: "flute".into() }]);
    assert_eq!(
        typed(&mut c, "Trum"),
        vec![Action::Select { engine: EngineKind::Spectral, instrument: "trumpet".into() }]
    );
    assert_eq!(typed(&mut c, "ob"), vec![Action::Select { engine: EngineKind::Spectral, instrument: "oboe".into() }]);
    assert_eq!(
        typed(&mut c, "ba"),
        vec![Action::Select { engine: EngineKind::Spectral, instrument: "bassoon".into() }]
    );
    // The main voicing wins over its classic variant; the full id reaches the variant.
    assert_eq!(
        typed(&mut c, "te"),
        vec![Action::Select { engine: EngineKind::Spectral, instrument: "tenor-sax".into() }]
    );
    assert_eq!(
        typed(&mut c, "tenor-sax-classic"),
        vec![Action::Select { engine: EngineKind::Spectral, instrument: "tenor-sax-classic".into() }]
    );
    assert!(typed(&mut c, "kazoo").is_empty());
}

#[test]
fn arrows_step_through_instruments_and_engines() {
    let mut c = console();
    typed(&mut c, "e 3");
    // The versions of an instrument come right after it.
    let mut down = || c.key(Key::Down);
    let versions = vec![Action::Select { engine: EngineKind::Waveguide, instrument: "tenor-sax-refit".into() }];
    assert_eq!(down(), versions);
    assert_eq!(down(), vec![Action::Select { engine: EngineKind::Waveguide, instrument: "alto-sax".into() }]);
    assert_eq!(c.key(Key::Up), versions);
    assert_eq!(c.key(Key::Up), vec![Action::Select { engine: EngineKind::Waveguide, instrument: "tenor-sax".into() }]);
    assert!(c.key(Key::Up).is_empty(), "already first");
    assert_eq!(c.key(Key::Right), vec![Action::Select { engine: EngineKind::Hybrid, instrument: "tenor-sax".into() }]);
    let synth = vec![Action::Select { engine: EngineKind::Synth, instrument: "dw-lyric-reed".into() }];
    assert_eq!(c.key(Key::Right), synth);
    // The EWI emulation has that sound too, and keeps it for comparison.
    assert_eq!(c.key(Key::Right), vec![Action::Select { engine: EngineKind::Ewi, instrument: "dw-lyric-reed".into() }]);
    assert_eq!(c.key(Key::Left), synth);
    assert_eq!(c.key(Key::Left), vec![Action::Select { engine: EngineKind::Hybrid, instrument: "tenor-sax".into() }]);
}

#[test]
fn immediate_keys_and_settings() {
    let mut c = console();
    assert_eq!(c.key(Key::Char('+')), vec![Action::Volume(85)]);
    assert_eq!(c.key(Key::Char('-')), vec![Action::Volume(80)]);
    assert_eq!(c.key(Key::Char(' ')), vec![Action::Audition]);
    assert_eq!(c.key(Key::Esc), vec![Action::Panic]);
    assert_eq!(typed(&mut c, "f 26"), vec![Action::BreathFloor(26)]);
    assert_eq!(typed(&mut c, "v 101"), vec![]);
    assert_eq!(typed(&mut c, "r"), vec![Action::Record]);
    assert_eq!(typed(&mut c, "t"), vec![Action::PlayTake]);
    assert_eq!(typed(&mut c, "q"), vec![Action::Quit]);
    assert_eq!(c.key(Key::Interrupt), vec![Action::Quit]);
    // Esc with text on the line only clears the line.
    c.key(Key::Char('7'));
    assert!(c.key(Key::Esc).is_empty());
    assert!(c.key(Key::Enter).is_empty());
}

#[test]
fn auto_audition_confirms_a_choice_by_ear() {
    let mut c = console();
    typed(&mut c, "a 1");
    typed(&mut c, "e 2");
    assert_eq!(typed(&mut c, "4").last(), Some(&Action::Audition));
    typed(&mut c, "a 0");
    assert!(!typed(&mut c, "5").contains(&Action::Audition));
}

#[test]
fn sync_follows_changes_from_the_web_app() {
    let mut c = console();
    assert!(c.sync(EngineKind::Waveguide, "flute"));
    assert_eq!((c.settings().engine, c.settings().instrument.clone()), (EngineKind::Waveguide, "flute".into()));
    assert!(!c.sync(EngineKind::Waveguide, "flute"));
    assert!(!c.sync(EngineKind::Waveguide, "kazoo"));
}

#[test]
fn renders_lists_meters_and_help_in_a_small_terminal() {
    let mut c = console();
    typed(&mut c, "e 3");
    c.log("ble: connected");
    let status = Status { sample_rate: 48_000, frames: 64, breath: 90, note: Some(61), ..Status::default() };
    for (w, h) in [(100, 30), (60, 16)] {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| c.render(f, &status)).unwrap();
        let text: String = terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect();
        assert!(text.contains("Waveguide"), "{w}x{h}");
        assert!(text.contains("Tenor sax"));
        assert!(text.contains("C#4"), "{w}x{h}: note meter");
    }
    c.set_recording(true);
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    terminal.draw(|f| c.render(f, &status)).unwrap();
    let text: String = terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect();
    assert!(text.contains("■ REC"));
    c.key(Key::Char('?'));
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
    terminal.draw(|f| c.render(f, &status)).unwrap();
    let text: String = terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect();
    assert!(text.contains("Help"));
}

#[test]
fn another_part_is_asked_for_and_then_shown() {
    let mut c = console();
    assert!(typed(&mut c, "p").is_empty(), "there is one part");
    c.set_parts(1, 2);
    assert!(typed(&mut c, "p 3").is_empty());
    assert_eq!(typed(&mut c, "p 2"), vec![Action::Part(2)]);
    c.set_parts(2, 2);
    c.follow(&Settings { engine: EngineKind::Waveguide, instrument: "flute".into(), ..Settings::default() });
    let shown = draw(&mut c, 120, 30, &Status::default());
    assert!(shown.contains("Part 2 of 2") && shown.contains("Part 2: Waveguide Flute"), "{shown}");
    // From the other screens too, and with the pointer.
    c.key(Key::F(5));
    assert_eq!(c.key(Key::Char('p')), vec![Action::Part(1)]);
    let at = c.hits.iter().find(|h| h.target == Target::Part).unwrap().rect;
    assert_eq!(c.mouse(Mouse { kind: MouseKind::Press, col: at.x, row: at.y }), vec![Action::Part(1)]);
}

#[test]
fn note_names() {
    assert_eq!(note_name(60), "C4");
    assert_eq!(note_name(70), "Bb4");
}

fn draw(c: &mut Console, w: u16, h: u16, status: &Status) -> String {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| c.render(f, status)).unwrap();
    terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect()
}

/// Where `needle` appears on screen as (col, row), found by rendering line by line.
fn find(c: &mut Console, w: u16, h: u16, needle: &str) -> (u16, u16) {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| c.render(f, &Status::default())).unwrap();
    let buf = terminal.backend().buffer();
    for y in 0..h {
        let line: String = (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect();
        if let Some(byte) = line.find(needle) {
            return (line[..byte].chars().count() as u16, y);
        }
    }
    panic!("{needle:?} not on screen");
}

fn press(col: u16, row: u16) -> Mouse {
    Mouse { kind: MouseKind::Press, col, row }
}

fn catalog() -> DeviceCatalog {
    DeviceCatalog {
        hosts: vec![
            HostEntry { name: "WASAPI".into(), outputs: vec!["Speakers".into(), "Headset".into()] },
            HostEntry { name: "ASIO".into(), outputs: vec!["Example USB ASIO".into(), "FlexASIO".into()] },
        ],
        default_host: "WASAPI".into(),
        midi_inputs: vec!["EWI-USB 1".into()],
        ble: true,
    }
}

#[test]
fn function_keys_switch_screens_and_typing_stays_on_play() {
    let mut c = console();
    assert_eq!(c.screen(), Screen::Play);
    for (n, screen) in
        [(2, Screen::Effects), (3, Screen::Presets), (4, Screen::Devices), (5, Screen::Controller), (1, Screen::Play)]
    {
        assert!(c.key(Key::F(n)).is_empty());
        assert_eq!(c.screen(), screen);
    }
    assert!(c.key(Key::F(9)).is_empty());
    assert_eq!(c.screen(), Screen::Play);
    c.key(Key::F(2));
    c.key(Key::Char('x'));
    c.key(Key::F(1));
    // Nothing typed on another screen reached the command line.
    assert!(c.key(Key::Enter).is_empty());
    // Ctrl+C quits from every screen.
    c.key(Key::F(4));
    assert_eq!(c.key(Key::Interrupt), vec![Action::Quit]);
}

#[test]
fn every_screen_renders_even_in_a_small_terminal() {
    let mut c = console();
    c.set_catalog(catalog());
    let status = Status {
        sample_rate: 48_000,
        frames: 480,
        audio_host: "WASAPI".into(),
        timing_locked: true,
        ..Status::default()
    };
    for key in 1u8..=5 {
        let screen =
            [Screen::Play, Screen::Effects, Screen::Presets, Screen::Devices, Screen::Controller][key as usize - 1];
        c.key(Key::F(key));
        assert_eq!(c.screen(), screen);
        for (w, h) in [(100, 30), (60, 16)] {
            let text = draw(&mut c, w, h, &status);
            assert!(text.contains("Devices"), "tab bar on {screen:?} {w}x{h}");
        }
    }
    c.key(Key::F(4));
    let text = draw(&mut c, 100, 30, &status);
    assert!(
        text.contains("Apply & restart engine")
            && text.contains("default (WASAPI)")
            && text.contains("WASAPI shared mode")
    );
}

#[test]
fn mouse_picks_tabs_engines_instruments_and_volume() {
    let mut c = console();
    typed(&mut c, "e 2");
    let status = Status::default();
    draw(&mut c, 100, 30, &status);

    // Engine list: click the waveguide row.
    let (x, y) = find(&mut c, 100, 30, "Waveguide");
    assert_eq!(
        c.mouse(press(x, y)),
        vec![Action::Select { engine: EngineKind::Waveguide, instrument: "tenor-sax".into() }]
    );
    draw(&mut c, 100, 30, &status);
    // Instrument list: click the flute.
    let (x, y) = find(&mut c, 100, 30, "Flute");
    let actions = c.mouse(press(x, y));
    assert_eq!(actions, vec![Action::Select { engine: EngineKind::Waveguide, instrument: "flute".into() }]);

    // Volume gauge: the far left is 0, the far right is 100.
    draw(&mut c, 100, 30, &status);
    let (label_x, volume_y) = find(&mut c, 100, 30, "Volume");
    let gauge_x = label_x + 11;
    assert_eq!(c.mouse(press(gauge_x, volume_y)), vec![Action::Volume(0)]);
    assert_eq!(c.mouse(Mouse { kind: MouseKind::Drag, col: 97, row: volume_y }), vec![Action::Volume(100)]);
    // The same value again acts on nothing.
    assert!(c.mouse(Mouse { kind: MouseKind::Drag, col: 97, row: volume_y }).is_empty());
    // Wheel over the volume steps it, elsewhere it steps the instrument.
    assert_eq!(
        c.mouse(Mouse { kind: MouseKind::ScrollDown, col: gauge_x + 3, row: volume_y }),
        vec![Action::Volume(95)]
    );
    let (x, y) = find(&mut c, 100, 30, "3  Waveguide");
    let actions = c.mouse(Mouse { kind: MouseKind::ScrollUp, col: x, row: y });
    assert!(matches!(actions.first(), Some(Action::Select { engine: EngineKind::Waveguide, .. })));
    // Hear button.
    let (x, y) = find(&mut c, 100, 30, "hear");
    assert_eq!(c.mouse(press(x, y)), vec![Action::Audition]);
    // Clicking nothing does nothing.
    assert!(c.mouse(press(0, 29)).is_empty());

    // Tabs.
    let (x, y) = find(&mut c, 100, 30, "F4 Devices");
    assert!(c.mouse(press(x + 1, y)).is_empty());
    assert_eq!(c.screen(), Screen::Devices);
    let (x, y) = find(&mut c, 100, 30, "F1 Play");
    c.mouse(press(x, y));
    assert_eq!(c.screen(), Screen::Play);
}

#[test]
fn device_screen_edits_a_draft_and_applies_it() {
    let mut c = console();
    c.set_catalog(catalog());
    c.set_device_settings(DeviceSettings { buffer: 64, ..DeviceSettings::default() });
    c.key(Key::F(4));
    // Row 0 is the audio API: step to ASIO. Its outputs have no default, so the first is chosen.
    c.key(Key::Right);
    c.key(Key::Right);
    c.key(Key::Down);
    assert!(c.key(Key::Right).is_empty());
    // Buffer: 64 -> 96 -> 128.
    c.key(Key::Down);
    c.key(Key::Right);
    c.key(Key::Right);
    let actions = c.key(Key::Enter);
    assert_eq!(
        actions,
        vec![Action::ApplyDevices(DeviceSettings {
            host: "ASIO".into(),
            output: "FlexASIO".into(),
            buffer: 128,
            ..DeviceSettings::default()
        })]
    );
    // Not applied until the host answers; Esc discards the draft.
    c.key(Key::Esc);
    assert_eq!(c.device_settings().host, "");
    c.devices_failed("no such driver");
    assert!(draw(&mut c, 100, 30, &Status::default()).contains("Not applied: no such driver"));
    c.devices_applied(
        DeviceSettings { host: "ASIO".into(), output: "FlexASIO".into(), buffer: 128, ..DeviceSettings::default() },
        "",
    );
    assert_eq!(c.device_settings().buffer, 128);
}

#[test]
fn the_buffer_is_automatic_until_a_size_is_chosen() {
    let mut c = console();
    c.set_device_settings(DeviceSettings::default());
    c.key(Key::F(4));
    find(&mut c, 100, 30, "automatic (smallest that works)");
    for key in [Key::Down, Key::Down, Key::Right] {
        c.key(key);
    }
    let smallest = DeviceSettings { buffer: BUFFERS[0], ..DeviceSettings::default() };
    assert_eq!(c.key(Key::Enter), vec![Action::ApplyDevices(smallest)]);
    let dropouts = Status { sample_rate: 48_000, xruns: 3, ..Status::default() };
    assert!(draw(&mut c, 100, 30, &dropouts).contains("3 dropouts"));
}

#[test]
fn device_screen_mouse_changes_values_and_applies() {
    let mut c = console();
    c.set_catalog(catalog());
    c.set_device_settings(DeviceSettings { buffer: 64, ..DeviceSettings::default() });
    c.key(Key::F(4));
    draw(&mut c, 100, 30, &Status::default());
    // Click the right arrow of the buffer row (64 -> 96).
    let shown = "64 frames, kept as it is";
    let (x, y) = find(&mut c, 100, 30, shown);
    c.mouse(press(x + shown.len() as u16 + 1, y));
    // Wheel on the same row (96 -> 128, then back).
    c.mouse(Mouse { kind: MouseKind::ScrollUp, col: x, row: y });
    c.mouse(Mouse { kind: MouseKind::ScrollDown, col: x, row: y });
    let draft = draw(&mut c, 100, 30, &Status::default());
    assert!(draft.contains("96 frames") && draft.contains("changed, not applied"));
    let (x, y) = find(&mut c, 100, 30, "Apply & restart");
    let actions = c.mouse(press(x, y));
    assert_eq!(actions, vec![Action::ApplyDevices(DeviceSettings { buffer: 96, ..DeviceSettings::default() })]);
    let (x, y) = find(&mut c, 100, 30, "Refresh device list");
    assert_eq!(c.mouse(press(x, y)), vec![Action::RefreshDevices]);
}

#[test]
fn a_saved_device_that_is_gone_stays_selectable() {
    let mut c = console();
    c.set_catalog(catalog());
    c.set_device_settings(DeviceSettings {
        output: "Unplugged DAC".into(),
        midi: "Old port".into(),
        ..DeviceSettings::default()
    });
    c.key(Key::F(4));
    let text = draw(&mut c, 100, 30, &Status::default());
    assert!(text.contains("Unplugged DAC (not found)") && text.contains("Old port (not found)"));
}

#[test]
fn dw_instruments_are_selectable_across_all_three_engines() {
    let mut c = console();
    // Apply & restart engine works even when Devices settings have no pending edits (acts as a reset).
    c.key(Key::F(4));
    assert_eq!(c.key(Key::Enter), vec![Action::ApplyDevices(DeviceSettings::default())]);
    c.step_screen(1);
    assert_eq!(c.screen(), Screen::Controller);
    c.step_screen(1);
    assert_eq!(c.screen(), Screen::Play);
    // Engine 1 (EWI): built-in dw-* synth presets by number (101+) and by name, plus returning to bank programs.
    assert_eq!(
        typed(&mut c, "104"),
        vec![Action::Select { engine: EngineKind::Ewi, instrument: "dw-lyric-reed".into() }]
    );
    assert_eq!(
        typed(&mut c, "dw-sync"),
        vec![Action::Select { engine: EngineKind::Ewi, instrument: "dw-sync-cry".into() }]
    );
    // Cross-engine dw-* jump by prefix, then remembering engine-specific selections across switches.
    assert_eq!(
        typed(&mut c, "dw-duduk"),
        vec![Action::Select { engine: EngineKind::Spectral, instrument: "dw-duduk".into() }]
    );
    assert_eq!(
        typed(&mut c, "dw-shak"),
        vec![Action::Select { engine: EngineKind::Waveguide, instrument: "dw-shakuhachi".into() }]
    );
    // Switching back to Spectral remembers dw-duduk; switching back to EWI remembers dw-sync-cry.
    assert_eq!(
        typed(&mut c, "e 2"),
        vec![Action::Select { engine: EngineKind::Spectral, instrument: "dw-duduk".into() }]
    );
    assert_eq!(
        typed(&mut c, "e 1"),
        vec![Action::Select { engine: EngineKind::Ewi, instrument: "dw-sync-cry".into() }]
    );
    // Choosing bank program 2 clears the preset and loads bank program 2 cleanly.
    assert_eq!(
        typed(&mut c, "2"),
        vec![Action::Program(2), Action::Select { engine: EngineKind::Ewi, instrument: "dw-duduk".into() }]
    );
    // Typing dw-mid jumps directly to Hybrid engine's flagship dw-midnight-sax!
    assert_eq!(
        typed(&mut c, "dw-mid"),
        vec![Action::Select { engine: EngineKind::Hybrid, instrument: "dw-midnight-sax".into() }]
    );
    assert_eq!(
        typed(&mut c, "dw-alto-c"),
        vec![Action::Select { engine: EngineKind::Hybrid, instrument: "dw-alto-cry".into() }]
    );
}

#[test]
fn effects_screen_edits_live_and_resets_to_default() {
    use digiwinds_core::FxMode;

    let mut c = console();
    c.key(Key::F(2));
    assert_eq!(c.screen(), Screen::Effects);
    assert_eq!(c.fx().mode, FxMode::Default);

    // Move to Chorus toggle (row 2) and turn it on: auto-switches to Custom and emits Action::Fx.
    c.key(Key::Down); // row 1: Preset
    c.key(Key::Down); // row 2: Chorus
    let actions = c.key(Key::Right);
    assert_eq!(actions.len(), 1);
    assert_eq!(c.fx().mode, FxMode::Custom);
    assert!(c.fx().chorus_on);
    assert_eq!(actions[0], Action::Fx(c.fx()));

    // Render into a test buffer to ensure no panics and expected headings appear.
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(90, 28)).unwrap();
    term.draw(|f| c.render(f, &Status::default())).unwrap();
    let buf = term.backend().buffer();
    let text: String =
        (0..28).map(|y| (0..90).map(|x| buf[(x, y)].symbol()).collect::<String>()).collect::<Vec<_>>().join("\n");
    assert!(text.contains("Effects"), "missing Effects header");
    assert!(text.contains("Stereo room"), "{text}");

    // 'r' goes back to the sound's own.
    let reset = c.key(Key::Char('r'));
    assert_eq!(c.fx().mode, FxMode::Default);
    assert_eq!(reset, vec![Action::Fx(c.fx())]);

    // Esc returns to Play.
    c.key(Key::Esc);
    assert_eq!(c.screen(), Screen::Play);
}

#[test]
fn instrument_screen_controls_glide_bend_and_renders_live_sensors() {
    use digiwinds_core::GlideMode;

    let row = |input: &str, raw, used, route: &str| Row {
        input: input.into(),
        channel: 1,
        raw,
        low: 0,
        high: raw,
        count: 1,
        mapped: String::new(),
        used,
        route: route.into(),
    };
    let mut c = console();
    c.key(Key::F(5));
    assert_eq!(c.screen(), Screen::Controller);
    assert_eq!(c.controller().glide_mode, GlideMode::AutoCc5);

    // Move to Glide mode (row 1) and step left to Off (instant trills).
    c.key(Key::Down);
    let actions = c.key(Key::Left);
    assert_eq!(c.controller().glide_mode, GlideMode::Off);
    assert_eq!(actions, vec![Action::Controller(c.controller())]);

    // Render with live MIDI sensor telemetry.
    let status = Status {
        breath: 72,
        inputs: vec![
            row("CC 11 expression", 87, false, "breath comes from CC 2"),
            row("Pitch bend", 2048, true, "bend"),
        ],
        midi_events: 99,
        ..Status::default()
    };
    let text = draw(&mut c, 100, 28, &status);
    for shown in ["Pitch bend           2048", "CC 11 expression", "breath comes from CC 2"] {
        assert!(text.contains(shown), "missing {shown}:\n{text}");
    }
    // The calibration tells the player what to do.
    assert_eq!(c.key(Key::Char('c')), vec![Action::Calibrate]);
    let text = draw(&mut c, 100, 28, &Status { calibration: Some("rest".into()), ..Status::default() });
    assert!(text.contains("CALIBRATING 1/2"), "{text}");

    // The tuning is below the controller's settings.
    (0..20).for_each(|_| drop(c.key(Key::Down)));
    c.key(Key::Up);
    let actions = c.key(Key::Right);
    assert_eq!(actions, vec![Action::Tuning(c.tuning())]);
    let text = draw(&mut c, 100, 28, &Status::default());
    assert!(text.contains("Pythagorean"), "{text}");

    // 'r' resets to model defaults.
    let reset = c.key(Key::Char('r'));
    assert_eq!(c.controller().glide_mode, GlideMode::AutoCc5);
    assert_eq!(reset, vec![Action::Controller(c.controller())]);
}

#[test]
fn loaded_sounds_stand_with_their_instrument_and_versions_take_turns() {
    let mut c = console();
    let sound = |engine, id: &str, family: Option<&str>| Listed {
        engine,
        id: id.into(),
        name: format!("My {id}"),
        family: family.map(String::from),
    };
    c.set_sounds(vec![
        sound(EngineKind::Spectral, "clarinet", None),
        sound(EngineKind::Spectral, "flute", None),
        sound(EngineKind::Waveguide, "clarinet", None),
        sound(EngineKind::Waveguide, "flute", None),
        sound(EngineKind::Waveguide, "user:reed", Some("flute")),
        sound(EngineKind::Ewi, "dw-lyric-reed", None),
        sound(EngineKind::Ewi, "user:lead", None),
    ]);
    let select = |engine, id: &str| Action::Select { engine, instrument: id.into() };

    // The bank program gives way to a loaded sound until a program is chosen.
    assert_eq!(typed(&mut c, "102"), vec![select(EngineKind::Ewi, "user:lead")]);
    assert_eq!(typed(&mut c, "3"), vec![Action::Program(3), select(EngineKind::Ewi, "tenor-sax")]);
    assert_eq!(typed(&mut c, "user:lead"), vec![select(EngineKind::Ewi, "user:lead")]);

    typed(&mut c, "e 3");
    assert_eq!(typed(&mut c, "3"), vec![select(EngineKind::Waveguide, "user:reed")]);
    assert_eq!(typed(&mut c, "2"), vec![select(EngineKind::Waveguide, "flute")]);
    assert_eq!(c.key(Key::Down), vec![select(EngineKind::Waveguide, "user:reed")]);
    // A/B goes to the instrument on the other engine, and back to the version played before.
    assert_eq!(typed(&mut c, "e 2"), vec![select(EngineKind::Spectral, "flute")]);
    assert_eq!(typed(&mut c, "e 3"), vec![select(EngineKind::Waveguide, "user:reed")]);
    assert!(!c.sync(EngineKind::Spectral, "user:reed"), "it has no spectral sound");
    // One key goes round the versions.
    assert_eq!(c.key(Key::Char('/')), vec![select(EngineKind::Waveguide, "flute")]);
    assert_eq!(c.key(Key::Char('/')), vec![select(EngineKind::Waveguide, "user:reed")]);
    typed(&mut c, "e 2");
    assert!(c.key(Key::Char('/')).is_empty(), "there is one spectral flute");
    // Another instrument takes its other engines along.
    typed(&mut c, "1");
    assert_eq!(typed(&mut c, "e 3"), vec![select(EngineKind::Waveguide, "clarinet")]);
}

fn presets() -> serde_json::Value {
    let presets = digiwinds_app::presets::Presets::starters();
    presets.view(&Library::factory())
}

fn asked(actions: &[Action]) -> serde_json::Value {
    match actions {
        [Action::Command(message)] => message.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn presets_are_used_by_digit_and_edited_on_their_screen() {
    use serde_json::json;

    let mut c = console();
    c.set_presets(&presets());
    let used = json!({ "id": "preset-1", "changed": true, "now": { "sound": "Lyric Reed", "engine": "Synth" } });
    c.set_preset(&used);
    // Alt and a digit work everywhere, a digit alone where nothing is typed.
    assert_eq!(asked(&c.key(Key::Preset(2))), json!({ "type": "preset.use", "id": "preset-2" }));
    assert!(c.key(Key::Preset(0)).is_empty(), "no preset has that key");
    c.key(Key::F(3));
    assert_eq!(asked(&c.key(Key::Char('6')))["id"], "preset-6");
    let shown = draw(&mut c, 100, 30, &Status::default());
    for text in ["Late-night tenor", "changed since \"Lyric lead\"", "Lyric Reed (Synth)", "From controller", "*"] {
        assert!(shown.contains(text), "{text}: {shown}");
    }
    // The second preset, and its effects: they become the player's own.
    c.key(Key::Down);
    c.key(Key::Right);
    c.key(Key::Down);
    let keep = json!({ "type": "preset.keep", "id": "preset-2", "setting": "effects", "on": false });
    assert_eq!(asked(&c.key(Key::Enter)), keep);
    c.key(Key::Left);
    assert_eq!(asked(&c.key(Key::Char('c'))), json!({ "type": "preset.capture" }));
    assert_eq!(asked(&c.key(Key::Char('m'))), json!({ "type": "preset.learn", "id": "preset-2" }));
    // Its name: every key is text until Enter.
    c.key(Key::Char('n'));
    (0..40).for_each(|_| drop(c.key(Key::Backspace)));
    "Duo 2".chars().for_each(|ch| assert!(c.key(Key::Char(ch)).is_empty()));
    assert_eq!(asked(&c.key(Key::Enter))["values"], json!({ "name": "Duo 2" }));
    c.key(Key::Char('k'));
    assert_eq!(asked(&c.key(Key::Char('0')))["values"], json!({ "key": 0 }));
    assert_eq!(asked(&c.key(Key::Char(']'))), json!({ "type": "preset.move", "id": "preset-2", "to": 2 }));
    // The pointer.
    let (x, y) = find(&mut c, 100, 30, "Glide off");
    assert_eq!(asked(&c.mouse(press(x, y)))["id"], "preset-6");
    c.key(Key::F(1));
    let (x, y) = find(&mut c, 100, 30, "Cinema brass");
    assert_eq!(asked(&c.mouse(press(x, y)))["id"], "preset-4");
    // Waiting for a MIDI button can be given up.
    let mut learning = presets();
    learning["learning"] = "next".into();
    c.set_presets(&learning);
    c.key(Key::F(3));
    assert_eq!(asked(&c.key(Key::Esc)), json!({ "type": "preset.learn", "id": null }));
    assert_eq!(c.screen(), Screen::Presets);
}

#[test]
fn only_characters_of_small_console_fonts_are_drawn() {
    let mut c = console();
    c.set_presets(&presets());
    c.set_catalog(catalog());
    c.set_recording(true);
    let status = Status { sample_rate: 48_000, note: Some(61), timing_locked: true, ..Status::default() };
    for screen in 1..=6 {
        c.key(Key::F(screen.min(5)));
        if screen == 6 {
            c.key(Key::F(1));
            c.key(Key::Char('?'));
        }
        for (w, h) in [(60, 16), (80, 25), (120, 34), (160, 50)] {
            let odd = |ch: &char| !ch.is_ascii() && !theme::GLYPHS.contains(*ch);
            let odd: String = draw(&mut c, w, h, &status).chars().filter(odd).collect();
            assert_eq!(odd, "", "F{screen} {w}x{h}");
        }
    }
}
