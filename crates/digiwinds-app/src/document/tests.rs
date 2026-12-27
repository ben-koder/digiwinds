use digiwinds_core::instrument::CLARINET;

use super::*;
use crate::library::Library;

fn of(id: &str) -> SoundDocument {
    let library = Library::factory();
    let sound = library.find(id).unwrap().1;
    SoundDocument::new("user:x", &sound.name, Some(&sound.instrument), sound.ref_note, &sound.model).unwrap()
}

#[test]
fn origin_credits_and_license_travel_with_copies_and_change_no_sound() {
    let library = Library::factory();
    let factory = library.find("waveguide:clarinet").unwrap().1;
    let mut doc = SoundDocument::copy_of(factory, "user:mine", "Mine").unwrap();
    assert_eq!(doc.about.origin.as_deref(), Some("DigiWinds sound waveguide:clarinet"));
    doc.about.set("credits", "Fitted to recordings of the University of Iowa").unwrap();
    doc.about.set("license", "CC-BY-4.0").unwrap();
    let read = parse(&doc.to_json()).unwrap();
    assert_eq!(read, doc);
    let copy = SoundDocument::copy_of(&read.into_sound(Origin::File("mine.json".into())), "user:two", "Two").unwrap();
    assert_eq!(
        (&copy.about, copy.hash()),
        (&doc.about, SoundDocument { about: About::default(), ..doc.clone() }.hash())
    );

    // Documents from before have none; wrong ones say what is wrong.
    assert_eq!(parse(&clarinet().to_json()).unwrap().about, About::default());
    let mut wrong = doc.to_value();
    wrong["license"] = json!(4);
    wrong["credits"] = json!("x".repeat(1001));
    let paths: Vec<String> = from_value(wrong).unwrap_err().0.into_iter().map(|i| i.path).collect();
    assert_eq!(paths, ["credits", "license"]);
}

fn clarinet() -> SoundDocument {
    of("clarinet")
}

#[test]
fn every_factory_sound_round_trips_exactly() {
    for sound in Library::factory().iter() {
        let doc = of(&sound.id);
        let back = parse(&doc.to_json()).unwrap_or_else(|e| panic!("{}: {e}", sound.id));
        assert_eq!(back, doc, "{}", sound.id);
        assert_eq!(back.model, unlabelled(&sound.model), "{}", sound.id);
        assert_eq!(back.hash(), model_hash(&sound.model), "{}", sound.id);
    }
}

/// A field left out of a table would keep the value of the blank it was read into. Setting every
/// parameter to its lowest and then its highest value must therefore change every number.
#[test]
fn the_parameter_tables_cover_every_field() {
    fn ends<T: Clone + std::fmt::Debug>(table: &'static [ParamDesc<T>], base: &T) -> Vec<(String, String)> {
        let [mut low, mut high] = [base.clone(), base.clone()];
        for p in table {
            (p.set)(&mut low, p.min);
            (p.set)(&mut high, p.max);
        }
        let split = |v: &T| format!("{v:?}").split(", ").map(String::from).collect::<Vec<_>>();
        split(&low).into_iter().zip(split(&high)).collect()
    }
    let unchanged = |pairs: Vec<(String, String)>| {
        pairs
            .into_iter()
            .filter(|(a, b)| a == b && !["id:", "name:", "exciter:"].iter().any(|k| a.contains(k)))
            .map(|p| p.0)
            .collect::<Vec<_>>()
    };
    assert_eq!(unchanged(ends(SPECTRAL_PARAMS, &blank_spectral())), [""; 0]);
    assert_eq!(unchanged(ends(WAVEGUIDE_PARAMS, &blank_waveguide(Exciter::Reed))), [""; 0]);
    assert_eq!(unchanged(ends(EXT_PARAMS, &SynthExt::NONE)), [""; 0]);
    assert_eq!(unchanged(ends(LAYER_PARAMS, &Layer::OFF)), [""; 0]);
    assert_eq!(unchanged(ends(ROUTE_PARAMS, &Route::NONE)), [""; 0]);
    // A synth's layers and routes likewise.
    let synth = SynthProfile { layers: [Layer::OFF; LAYERS], routes: [Route::NONE; ROUTES], ..SynthProfile::INIT };
    let own = unchanged(ends(SYNTH_PARAMS, &synth));
    let parts = format!("SynthProfile {{ layers: {:?}, routes: {:?}", synth.layers, synth.routes);
    assert!(own.iter().all(|field| parts.contains(field.as_str())), "{own:?}");
    // The hybrid's branches are covered by their own tables.
    let mut hybrid = DW_MIDNIGHT_SAX;
    (hybrid.wg, hybrid.sp) = (blank_waveguide(Exciter::Reed), blank_spectral());
    let own = unchanged(ends(HYBRID_PARAMS, &hybrid));
    let branches = format!("{:?} {:?}", hybrid.wg, hybrid.sp);
    assert!(own.iter().all(|field| branches.contains(field.trim_start_matches("wg: WgProfile { "))), "{own:?}");
}

#[test]
fn factory_values_are_inside_the_ranges() {
    let mut outside = std::collections::BTreeMap::new();
    for sound in Library::factory().iter() {
        let mut model = sound.model.clone();
        for (section, values) in sections(&sound.model) {
            for (key, value) in values {
                let key = match section {
                    "parameters" => key.to_string(),
                    branch => format!("{branch}.{key}"),
                };
                if let Err(e) = set_parameter(&mut model, &key, value) {
                    outside.entry(key).or_insert_with(Vec::new).push(format!("{} {e}", sound.id));
                }
            }
        }
    }
    assert!(outside.is_empty(), "{outside:#?}");
}

/// Each parameter alone at the ends of its range: no panic, nothing that is not finite.
#[test]
fn every_parameter_survives_the_ends_of_its_range() {
    fn check<T>(table: &'static [ParamDesc<T>], prefix: &str, id: &str) {
        let base = of(id).model;
        for p in table {
            for value in [p.min, p.max] {
                let mut model = base.clone();
                set_parameter(&mut model, &format!("{prefix}{}", p.key), value).unwrap();
                let mut renderer = Renderer::new(22_050.0, Voice::prepare(&model, 22_050.0));
                for (key, pitch) in [(1u16, 34.0f32), (2, 96.0)] {
                    renderer.apply(Played::Breath(1.0));
                    renderer.apply(Played::KeyDown { key, pitch, velocity: None });
                    for _ in 0..1100 {
                        renderer.next_frame();
                    }
                }
                assert_eq!(renderer.faults(), 0, "{id}: {prefix}{} = {value}", p.key);
            }
        }
    }
    check(SPECTRAL_PARAMS, "", "clarinet");
    for id in ["waveguide:clarinet", "waveguide:flute", "waveguide:trumpet", "waveguide:dw-bowed-viola"] {
        check(WAVEGUIDE_PARAMS, "", id);
    }
    check(HYBRID_PARAMS, "", "hybrid:dw-midnight-sax");
    check(WAVEGUIDE_PARAMS, "waveguide.", "hybrid:dw-midnight-sax");
    check(SPECTRAL_PARAMS, "spectral.", "hybrid:dw-midnight-sax");
    check(EXT_PARAMS, "", "ewi:dw-lyric-reed");
    for id in ["synth:dw-sync-cry", "synth:dw-ember-brass"] {
        check(SYNTH_PARAMS, "", id);
        check(LAYER_PARAMS, "layer1.", id);
        check(ROUTE_PARAMS, "route1.", id);
    }
}

#[test]
fn a_synth_document_is_written_in_words_and_says_what_is_wrong() {
    let doc = of("synth:dw-sync-cry");
    let v = doc.to_value();
    assert_eq!((&v["layers"][0]["kind"], &v["layers"][0]["filter"]), (&json!("wave"), &json!("ladder12")));
    let route = json!({ "from": "breath", "to": "layer1.sync", "amount": 21.0, "curve": 1.4 });
    assert_eq!(v["modulation"][0], route);

    // What a route leaves out means what it always meant.
    let mut full = v.clone();
    full["modulation"][0]["via"] = json!("none");
    full["modulation"][0]["threshold"] = json!(0.0);
    assert_eq!(from_value(full).unwrap(), doc);

    let mut wrong = v.clone();
    wrong["layers"][0]["filter"] = json!("ladder36");
    wrong["layers"][1]["cutoff_hz"] = json!(90_000.0);
    wrong["modulation"][0]["from"] = json!("wind");
    wrong["modulation"][1].as_object_mut().unwrap().remove("amount");
    wrong["parameters"]["reverb"] = json!(1.0);
    let paths: Vec<String> = from_value(wrong).unwrap_err().0.into_iter().map(|i| i.path).collect();
    let expected =
        ["parameters.reverb", "layers[0].filter", "layers[1].cutoff_hz", "modulation[0].from", "modulation[1].amount"];
    assert_eq!(paths, expected);
    let mut wrong = v;
    wrong["layers"] = json!([{}, {}, {}, {}, {}]);
    assert!(from_value(wrong).unwrap_err().0.iter().any(|i| i.path == "layers"));
}

/// The editor adds a layer or a route by setting it, and always offers one free route.
#[test]
fn a_synth_grows_by_editing() {
    let mut model = of("synth:dw-sync-cry").model;
    let keys = |model: &Model| parameters(model).into_iter().map(|p| p.key).collect::<Vec<_>>();
    let before = keys(&model);
    assert!(before.contains(&"layer3.kind".into()) && !before.contains(&"layer3.cutoff_hz".into()));
    let routes = |keys: &[String]| keys.iter().filter(|k| k.ends_with(".amount")).count();
    set_parameter(&mut model, "layer3.kind", 4.0).unwrap();
    let free = format!("route{}", routes(&before));
    let choice = |key: &str, name: &str| {
        let p = parameters(&model).into_iter().find(|p| p.key.ends_with(key)).unwrap();
        (p.choices.iter().position(|c| *c == name).unwrap() as f32, p.integer)
    };
    let (from, to) = (choice(".from", "breath"), choice(".to", "layer3.level"));
    assert!(from.1 && to.1);
    set_parameter(&mut model, &format!("{free}.from"), from.0).unwrap();
    set_parameter(&mut model, &format!("{free}.to"), to.0).unwrap();
    set_parameter(&mut model, &format!("{free}.amount"), 0.1).unwrap();
    let after = keys(&model);
    assert!(after.contains(&"layer3.cutoff_hz".into()));
    assert_eq!(routes(&after), routes(&before) + 1);
    let saved = SoundDocument::new("user:x", "X", None, 60, &model).unwrap();
    assert_eq!(parse(&saved.to_json()).unwrap(), saved);
    assert!(set_parameter(&mut model, "layer5.level", 1.0).is_err());
    assert!(set_parameter(&mut model, "layer1.kind", 1.5).is_err());
}

#[test]
fn a_document_without_the_optional_parameters_loads() {
    for id in ["waveguide:flute", "hybrid:trumpet"] {
        let mut v = of(id).to_value();
        let section = if id.starts_with("hybrid") { "waveguide" } else { "parameters" };
        let values = v[section].as_object_mut().unwrap();
        let before = values.len();
        values.retain(|key, _| !crate::params::optional(key));
        assert_eq!(before - values.len(), 23, "{id}");
        if section == "waveguide" {
            assert!(v["parameters"].as_object_mut().unwrap().remove("lock").is_some());
        }
        let loaded = from_value(v).unwrap().to_value();
        let value = |key: &str| loaded[section][key].clone();
        assert_eq!([value("buzz"), value("trim_60"), value("even_high_db")], [json!(0.8), json!(0.0), json!(0.0)]);
        assert_eq!(loaded["parameters"]["lock"], if section == "waveguide" { json!(0.0) } else { Value::Null });
    }
}

#[test]
fn errors_name_the_field() {
    let broken = |id: &str, change: &dyn Fn(&mut Value)| {
        let mut v = of(id).to_value();
        change(&mut v);
        from_value(v).unwrap_err().0.into_iter().map(|i| i.path).collect::<Vec<_>>()
    };
    let spectral = |change: &dyn Fn(&mut Value)| broken("clarinet", change);
    assert_eq!(spectral(&|v| v["parameters"]["slop"] = json!(1.0)), ["parameters.slop"]);
    assert_eq!(spectral(&|v| v["parameters"]["slope"] = json!(1e9)), ["parameters.slope"]);
    assert_eq!(spectral(&|v| v["parameters"]["kappa"] = json!("warm")), ["parameters.kappa"]);
    assert_eq!(spectral(&|v| v["parameters"]["register_break"] = json!(70.5)), ["parameters.register_break"]);
    assert_eq!(
        spectral(&|v| {
            v["parameters"].as_object_mut().unwrap().remove("gain");
        }),
        ["parameters.gain"]
    );
    assert_eq!(spectral(&|v| v["version"] = json!(2)), ["version"]);
    assert_eq!(spectral(&|v| v["id"] = json!("user:../../etc")), ["id"]);
    // An id without `user:` names the engine it is for.
    assert_eq!(spectral(&|v| v["id"] = json!("waveguide:clarinet")), ["id"]);
    assert_eq!(broken("waveguide:flute", &|v| v["id"] = json!("flute")), ["id"]);
    assert_eq!(spectral(&|v| v["extra"] = json!(1)), ["extra"]);
    assert_eq!(spectral(&|v| v["model"]["type"] = json!("granular")), ["model.type"]);
    assert_eq!(broken("waveguide:flute", &|v| v["model"]["exciter"] = json!("kazoo")), ["model.exciter"]);
    assert_eq!(broken("hybrid:dw-midnight-sax", &|v| v["waveguide"]["loss"] = json!(2)), ["waveguide.loss"]);
    assert_eq!(broken("ewi:dw-lyric-reed", &|v| v["patch"][0] = json!(0)), ["patch"]);
}

#[test]
fn the_hash_follows_content_not_layout() {
    let doc = clarinet();
    let compact = parse(&doc.to_value().to_string()).unwrap();
    assert_eq!(compact.hash(), doc.hash());
    let mut edited = doc.clone();
    set_parameter(&mut edited.model, "slope", 1.25).unwrap();
    assert_ne!(edited.hash(), doc.hash());
}

#[test]
fn an_interrupted_save_leaves_the_saved_revision() {
    let dir = std::env::temp_dir().join(format!("dw-doc-{}", std::process::id()));
    let path = dir.join("my-clarinet.json");
    save(&clarinet(), &path).unwrap();
    // What a crash mid-write leaves behind: a partial temporary file beside the target.
    std::fs::write(dir.join(".my-clarinet.json.999.tmp"), "{\"format\":").unwrap();
    assert_eq!(load(&path).unwrap(), clarinet());
    let mut library = Library::default();
    assert!(library.load_dir(&dir).is_empty());
    assert_eq!(library.iter().count(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn extreme_playing_stays_bounded() {
    exercise(&Model::Spectral(Box::new(CLARINET)), 44_100.0).unwrap();
}

#[test]
fn every_factory_sound_passes_the_exercise() {
    for sound in Library::factory().iter() {
        exercise(&sound.model, 44_100.0).unwrap_or_else(|e| panic!("{}: {e}", sound.id));
    }
}

#[test]
fn a_choice_can_be_typed_by_name() {
    assert_eq!(parse_value("layer1.filter", "ladder12"), Ok(2.0));
    assert_eq!(parse_value("route3.to", "level"), Ok(1.0));
    assert_eq!(parse_value("lfo1_shape", "0"), Ok(0.0));
    assert!(parse_value("layer1.filter", "ladder").unwrap_err().contains("ladder24"));
    assert!(parse_value("slope", "steep").unwrap_err().contains("not a number"));
}
