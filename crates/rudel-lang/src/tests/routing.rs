use super::common::*;

#[test]
fn per_pattern_naming_and_mute() {
    // `.p(name)` tags the pattern with an `id`.
    let pat = eval(r#"s("bd").p("drums")"#).expect("eval");
    match &values(&pat, 0, 1)[0] {
        Value::Map(m) => assert_eq!(m.get("id").and_then(|v| v.as_str()), Some("drums")),
        other => panic!("expected control map, got {other:?}"),
    }

    // `$:` is an anonymous per-pattern label that stacks into the result.
    let pat = eval(
        r#"
$: s("bd")
$: note("c4")
"#,
    )
    .expect("eval");
    assert!(!pat.query_arc(Frac::zero(), Frac::one()).is_empty());

    // comments-as-mute: a commented label line drops out of the stack.
    let pat = eval(
        r#"
drums: s("bd sd")
// bass: note("c2 c2 c2 c2")
"#,
    )
    .expect("eval");
    let ids: Vec<String> = pat
        .query_arc(Frac::zero(), Frac::one())
        .into_iter()
        .filter_map(|h| match h.value {
            Value::Map(m) => m
                .get("id")
                .and_then(|v| v.as_str())
                .map(ToString::to_string),
            _ => None,
        })
        .collect();
    assert!(ids.contains(&"drums".to_string()));
    assert!(!ids.contains(&"bass".to_string()));
}

#[test]
fn midi_osc_routing_tags_and_filter() {
    // `.midi()` / `.osc()` tag haps with the `_io` routing control.
    let pat = eval(r#"stack(note("c4").midi(), s("bd").osc(), s("hh"))"#).expect("eval");
    let (midi, osc) = output_targets(&pat);
    assert!(midi && osc, "both midi and osc tags should be detected");

    // The audio slice keeps only the untagged hap (hh), and strips `_io`.
    let audio = filter_output(&pat, "audio", true);
    let audio_vals = audio.query_arc(Frac::zero(), Frac::one());
    assert_eq!(audio_vals.len(), 1);
    for h in &audio_vals {
        if let Value::Map(m) = &h.value {
            assert!(!m.contains_key("_io"), "_io must be stripped");
            assert_eq!(m.get("s").and_then(|v| v.as_str()), Some("hh"));
        }
    }

    // The midi slice keeps only the `.midi()`-tagged hap (note c4).
    let midi_slice = filter_output(&pat, "midi", false);
    let midi_vals = midi_slice.query_arc(Frac::zero(), Frac::one());
    assert_eq!(midi_vals.len(), 1);
    assert!(matches!(&midi_vals[0].value, Value::Map(m) if m.contains_key("note")));

    // The osc slice keeps only the `.osc()`-tagged hap (bd).
    let osc_slice = filter_output(&pat, "osc", false);
    assert_eq!(osc_slice.query_arc(Frac::zero(), Frac::one()).len(), 1);
}

#[test]
fn osc_method_sets_host_and_port() {
    // `.osc("host:port")` also sets the oschost/oscport routing controls.
    let pat = eval(r#"s("bd").osc("10.0.0.2:9000")"#).expect("eval");
    match &values(&pat, 0, 1)[0] {
        Value::Map(m) => {
            assert_eq!(m.get("oschost").and_then(|v| v.as_str()), Some("10.0.0.2"));
            assert_eq!(m.get("oscport").and_then(|v| v.as_f64()), Some(9000.0));
        }
        other => panic!("expected control map, got {other:?}"),
    }
}

/// The options `.midi(...)` left on the first hap, for rudel-midi.
fn midi_options(src: &str) -> rudel_core::ValueMap {
    let pat = eval(src).expect("eval");
    let slice = filter_output(&pat, "midi", false);
    match &values(&slice, 0, 1)[0] {
        Value::Map(m) => {
            // The routing tag is stripped; the options stay for the back-end.
            assert!(!m.contains_key("_io"));
            match m.get("_midi") {
                Some(Value::Map(options)) => options.clone(),
                other => panic!("expected options, got {other:?}"),
            }
        }
        other => panic!("expected control map, got {other:?}"),
    }
}

#[test]
fn midi_method_carries_the_device_and_options() {
    let options = midi_options(r#"note("c4").midi("IAC", {isController: true, noteOffsetMs: 5})"#);
    assert_eq!(options.get("port").and_then(|v| v.as_str()), Some("IAC"));
    assert_eq!(options.get("isController"), Some(&Value::Bool(true)));
    assert_eq!(
        options.get("noteOffsetMs").and_then(Value::as_f64),
        Some(5.0)
    );

    // The older one-object form, with the options given separately winning.
    let options = midi_options(r#"note("c4").midi({port: 1, velocity: 0.5}, {velocity: 0.7})"#);
    assert_eq!(options.get("port").and_then(Value::as_f64), Some(1.0));
    assert_eq!(options.get("velocity").and_then(Value::as_f64), Some(0.7));

    // Double quotes make a pattern, but the text is the device name.
    let options = midi_options(r#"note("c4").midi("IAC Driver Bus 1")"#);
    assert_eq!(
        options.get("port").and_then(|v| v.as_str()),
        Some("IAC Driver Bus 1")
    );

    // A computed pattern for the port is refused, as upstream does.
    let err = eval(r#"note("c4").midi(sine)"#).err().expect("refused");
    assert!(err.contains("does not accept Pattern input"), "{err}");
}

#[test]
fn ccin_reads_the_midi_input_bus() {
    // `ccin(cc)` is a live 0..1 signal of the latest incoming control-change.
    // The bus is process-global and these tests run in parallel, so this uses a
    // CC number no other test touches rather than clearing the whole bus.
    let pat = eval(r#"ccin(74).segment(4)"#).expect("eval");
    // nothing received yet -> 0
    assert!(values(&pat, 0, 1).iter().all(|v| v.as_f64() == Some(0.0)));
    rudel_core::set_cc(1, 74, 0.5);
    assert!(values(&pat, 0, 1).iter().all(|v| v.as_f64() == Some(0.5)));
    // channel-pinned form + use as a control modulator resolves too
    assert!(eval(r#"note("c3").lpf(ccin(1, 1).range(200, 2000))"#).is_ok());
}

#[test]
fn midin_and_midikeys_read_their_own_device() {
    use rudel_core::{Frac, State, TimeSpan, Value, ValueMap};

    // The CC bus is process-global and these tests run in parallel, so this
    // uses a CC number no other test touches rather than clearing the bus.
    rudel_core::clear_midi_notes();
    // `midin(name)` returns a `(cc[, chan]) -> pattern` factory, and asks the
    // host to open that port.
    let (pat, effects) = crate::eval_with_samples(
        "let cc = midin('keystep')\nnote(\"c3\").lpf(cc(91).range(200, 2000))",
    )
    .expect("eval");
    assert_eq!(effects.midi_inputs, vec!["keystep".to_string()]);
    // A CC from another device doesn't move it; one from `keystep` does.
    rudel_core::set_cc_from("other", 1, 91, 1.0);
    let lpf = |p: &rudel_core::Pattern| match &values(p, 0, 1)[0] {
        Value::Map(m) => m.get("cutoff").and_then(Value::as_f64).unwrap(),
        other => panic!("expected a control map, got {other:?}"),
    };
    assert_eq!(lpf(&pat), 200.0);
    rudel_core::set_cc_from("keystep", 1, 91, 1.0);
    assert_eq!(lpf(&pat), 2000.0);

    // A channel narrows it to that channel; a CC on another one is ignored.
    let (chan, _) = crate::eval_with_samples(
        "let cc = midin('keystep')\nnote(\"c3\").lpf(cc(92, 3).range(200, 2000))",
    )
    .expect("eval");
    rudel_core::set_cc_from("keystep", 5, 92, 1.0);
    assert_eq!(lpf(&chan), 200.0);
    rudel_core::set_cc_from("keystep", 3, 92, 1.0);
    assert_eq!(lpf(&chan), 2000.0);

    // `midikeys(name)` returns a `(noteLength?) -> pattern` factory of the
    // notes played on that port. Notes only surface on a scheduler query.
    let (keys, effects) =
        crate::eval_with_samples("let kb = midikeys('keystep')\nkb(0.25).s(\"tri\")")
            .expect("eval");
    assert_eq!(effects.midi_inputs, vec!["keystep".to_string()]);
    rudel_core::push_midi_note("keystep", 60, 0.5);
    // A plain (visualiser) query leaves the queue alone...
    assert!(keys.query_arc(Frac::zero(), Frac::one()).is_empty());
    // ...a scheduler query picks the note up, for the requested length.
    let controls = ValueMap::from([("cyclist".to_string(), Value::Str("cyclist".to_string()))]);
    let haps = keys.query(&State::with_controls(
        TimeSpan::new(Frac::zero(), Frac::new(1, 4)),
        controls,
    ));
    assert_eq!(haps.len(), 1);
    assert_eq!(haps[0].whole.unwrap().end, Frac::new(1, 4));
    match &haps[0].value {
        Value::Map(m) => {
            assert_eq!(m.get("note").and_then(Value::as_f64), Some(60.0));
            assert_eq!(m.get("velocity").and_then(Value::as_f64), Some(0.5));
            assert_eq!(m.get("s").and_then(Value::as_str), Some("tri"));
        }
        other => panic!("expected a control map, got {other:?}"),
    }
    // The note is consumed, so it doesn't repeat on the next block.
    assert!(keys.query_arc(Frac::zero(), Frac::one()).is_empty());
}

#[test]
fn mouse_signals_read_the_pointer_bus() {
    // `mousex`/`mousey` are pattern *values* like `sine`, not calls.
    rudel_core::set_pointer(0.25, 0.75);
    let x = eval(r#"mousex.segment(2)"#).expect("eval");
    let y = eval(r#"mouseY.segment(2)"#).expect("eval");
    assert!(values(&x, 0, 1).iter().all(|v| v.as_f64() == Some(0.25)));
    assert!(values(&y, 0, 1).iter().all(|v| v.as_f64() == Some(0.75)));
    // and compose like any other signal
    assert!(eval(r#"n(mousex.segment(4).range(0,7)).scale("C:minor")"#).is_ok());
}

#[test]
fn key_down_and_when_key_read_the_live_keyboard() {
    rudel_core::clear_keys();
    // A `:`-list is a combination: every key must be held.
    let down = eval(r#"keyDown("ctrl:j")"#).expect("eval");
    let held = |p: &rudel_core::Pattern| values(p, 0, 1)[0].truthy();
    assert!(!held(&down));
    rudel_core::set_keys_held(["Control"]);
    assert!(!held(&down), "one of the pair is not enough");
    rudel_core::set_keys_held(["Control", "j"]);
    assert!(held(&down));

    // `whenKey` applies its callback while the keys are held, and the check is
    // live: the same pattern responds without being re-evaluated.
    let pat = eval(r#"note("c e").whenKey("ctrl:j", p => p.fast(2))"#).expect("eval");
    assert_eq!(values(&pat, 0, 1).len(), 4, "held -> fast(2)");
    rudel_core::clear_keys();
    assert_eq!(values(&pat, 0, 1).len(), 2, "released -> untransformed");
}

#[test]
fn log_and_log_values_write_lines_as_events_play() {
    use rudel_core::{drain_log, query_controls};

    // `logValues()` prints the event's controls; the `_log` key never reaches
    // the back-ends.
    let _log = log_lock();
    drain_log();
    let pat = eval(r#"s("bd sd").logValues()"#).expect("eval");
    let events = query_controls(&pat, 1.0, 0.0, 1.0);
    assert_eq!(events.len(), 2);
    assert!(
        events.iter().all(|e| !e.controls.contains_key("_log")),
        "the log key is consumed by the scheduler"
    );
    assert_eq!(
        drain_log(),
        vec!["[hap] s:bd".to_string(), "[hap] s:sd".to_string()]
    );

    // `log()` adds the whole's span, and nothing is logged until the events
    // are actually scheduled.
    let pat = eval(r#"s("bd").log()"#).expect("eval");
    assert!(drain_log().is_empty(), "building the pattern logs nothing");
    query_controls(&pat, 1.0, 0.0, 1.0);
    assert_eq!(drain_log(), vec!["[hap] 0/1 → 1/1: s:bd".to_string()]);

    // A formatting callback replaces the message.
    let pat = eval(r#"s("bd sd").logValues(v => 'saw ' + v.s)"#).expect("eval");
    query_controls(&pat, 1.0, 0.0, 1.0);
    assert_eq!(
        drain_log(),
        vec!["saw bd".to_string(), "saw sd".to_string()]
    );
}

#[test]
fn on_trigger_time_fires_its_callback_per_event() {
    // The callback survives evaluation (with the engine that runs it) and is
    // fired by the host as each event's onset passes; the tag never leaks to a
    // back-end.
    let result = crate::eval_result(
        "let seen = []\ns(\"bd sd\").onTriggerTime(hap => seen.push(hap.value.s))",
    )
    .expect("eval");
    let mut hooks = result.trigger_hooks;
    assert!(!hooks.is_empty());

    let events = rudel_core::query_controls(&result.pattern, 1.0, 0.0, 1.0);
    assert_eq!(events.len(), 2);
    assert!(
        events
            .iter()
            .all(|e| !e.controls.contains_key(rudel_core::TRIGGER_KEY)),
        "the trigger key is consumed by the scheduler"
    );

    // Firing runs the script's callback without error.
    for hap in result.pattern.query_arc(Frac::zero(), Frac::one()) {
        assert_eq!(hooks.fire(&hap), None, "callback should not raise");
    }

    // A script with no hook carries none, so the host skips the scan.
    let plain = crate::eval_result(r#"s("bd")"#).expect("eval");
    assert!(plain.trigger_hooks.is_empty());
}

#[test]
fn a_failing_trigger_callback_reports_its_error() {
    // Proof the hook was actually *found and run*: a callback that raises
    // comes back as an error. Firing a hap whose id matches nothing is
    // indistinguishable from a callback that simply did nothing.
    let result =
        crate::eval_result(r#"s("bd").onTriggerTime(hap => { throw 'boom' })"#).expect("eval");
    let mut hooks = result.trigger_hooks;
    let haps = result.pattern.query_arc(Frac::zero(), Frac::one());
    let err = hooks.fire(&haps[0]).expect("the callback should raise");
    assert!(err.contains("boom"), "{err}");
    // An untagged hap fires nothing at all.
    let plain = crate::eval(r#"s("bd")"#).expect("eval");
    let haps = plain.query_arc(Frac::zero(), Frac::one());
    assert_eq!(hooks.fire(&haps[0]), None);
}

#[test]
fn a_new_evaluation_forgets_the_previous_callbacks() {
    // The pending list is thread-local and drained at the end of an
    // evaluation, so a script that registers nothing must come back empty even
    // when the evaluation before it registered something.
    let first = crate::eval_result(r#"s("bd").onTriggerTime(hap => hap)"#).expect("eval");
    assert!(!first.trigger_hooks.is_empty());
    // A *failed* evaluation is what makes the reset load-bearing: it registers
    // its callback and then never reaches the drain at the end.
    // It has to fail at *run* time, after the registration has happened; a
    // script that will not parse never registers anything.
    assert!(
        crate::eval_result(
            "s(\"bd\").onTriggerTime(hap => hap)
nope()"
        )
        .is_err()
    );
    let second = crate::eval_result(r#"s("bd")"#).expect("eval");
    assert!(
        second.trigger_hooks.is_empty(),
        "the previous evaluation's callback leaked into this one"
    );
}

#[test]
fn only_a_tagged_control_map_carries_trigger_ids() {
    use crate::triggers::trigger_ids_of;
    use rudel_core::{TRIGGER_KEY, Value, ValueMap};

    let tagged =
        |v: Value| trigger_ids_of(&Value::Map(ValueMap::from([(TRIGGER_KEY.to_string(), v)])));
    assert_eq!(tagged(Value::Int(2)), [2]);
    assert_eq!(tagged(Value::Int(0)), [0]);
    assert_eq!(
        tagged(Value::List(vec![Value::Int(1), Value::Int(3)])),
        [1, 3]
    );
    // Anything that is not a tagged map has no hook.
    assert!(trigger_ids_of(&Value::Int(2)).is_empty());
    assert!(trigger_ids_of(&Value::Str("2".into())).is_empty());
    assert!(
        trigger_ids_of(&Value::Map(ValueMap::from([(
            "s".to_string(),
            Value::Str("bd".into())
        )])))
        .is_empty()
    );
}

#[test]
fn midimaps_register_control_to_cc_tables() {
    use rudel_core::{ValueMap, midimap_ccs};

    // `midimaps({ name: { control: ccn | {ccn, min, max, exp} } })` writes the
    // process-global registry `rudel-midi` reads at schedule time. These tests
    // run in parallel, so this uses map names no other test touches.
    eval(
        r#"midimaps({
             lang_test_map: { lpf: 74 },
             lang_test_ranged: { room: { ccn: 91, min: 0, max: 2, exp: 0.5 } },
           })"#,
    )
    .expect("eval");

    let controls = |pairs: &[(&str, f64)]| -> ValueMap {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), Value::F64(*v)))
            .collect()
    };
    // A bare number is `{ ccn }` over 0..1.
    assert_eq!(
        midimap_ccs("lang_test_map", &controls(&[("cutoff", 0.25)])),
        [(74, 0.25)]
    );
    // The table form carries the range and curve: 0.5/2 = 0.25, ^0.5 = 0.5.
    assert_eq!(
        midimap_ccs("lang_test_ranged", &controls(&[("room", 0.5)])),
        [(91, 0.5)]
    );

    // `.midimap(name)` is a control, so it rides along on the hap that selects
    // the table; the standalone factory form works too.
    let pat = eval(r#"note("c3").lpf(500).midimap("lang_test_map")"#).expect("eval");
    match &values(&pat, 0, 1)[0] {
        Value::Map(m) => assert_eq!(
            m.get("midimap").and_then(Value::as_str),
            Some("lang_test_map")
        ),
        other => panic!("expected control map, got {other:?}"),
    }
    assert!(eval(r#"defaultmidimap({ lpf: 74 })"#).is_ok());

    // The string form names a JSON source the host fetches, recorded as an
    // effect like `samples(...)` rather than registered during eval.
    let (_, effects) = crate::eval_with_samples(r#"midimaps("github:user/repo")"#).expect("eval");
    assert_eq!(effects.midimaps, vec!["github:user/repo".to_string()]);
    // The inline form is applied in-process, so it records no host effect.
    let (_, effects) =
        crate::eval_with_samples(r#"midimaps({ lang_inline_map: { lpf: 74 } })"#).expect("eval");
    assert!(effects.midimaps.is_empty());
    assert_eq!(
        midimap_ccs("lang_inline_map", &controls(&[("cutoff", 1.0)])),
        [(74, 1.0)]
    );
}

#[test]
fn gamepad_reads_the_pad_bus() {
    use rudel_core::gamepad::{PadState, set_gamepad};
    // Slot 7: nothing else here touches it (`gamepad(0)` would adopt any pad).
    let mut buttons = vec![0.0; 17];
    buttons[0] = 1.0; // a
    set_gamepad(
        7,
        PadState {
            axes: vec![1.0, -1.0, 0.0, 0.0],
            buttons,
        },
    );
    let at = |src: &str| values(&eval(src).expect(src), 0, 1)[0].as_f64();
    assert_eq!(at("gamepad(7).x1.segment(1)"), Some(1.0));
    assert_eq!(at("gamepad(7).y1.segment(1)"), Some(0.0));
    assert_eq!(at("gamepad(7).x1_2.segment(1)"), Some(1.0), "bipolar");
    assert_eq!(at("gamepad(7).A.segment(1)"), Some(1.0));
    assert_eq!(at("gamepad(7).buttons[0].value.segment(1)"), Some(1.0));
    assert_eq!(at("gamepad(7).b.segment(1)"), Some(0.0));
    assert_eq!(
        at("gamepad(7).tgla.segment(1)"),
        Some(1.0),
        "the first press flips it"
    );
    assert_eq!(at(r#"gamepad(7).btnseq("a").segment(1)"#), Some(1.0));
    assert_eq!(at(r#"gamepad(7).btnSequence(["b"]).segment(1)"#), Some(0.0));
    assert_eq!(at("pure(buttonMap.start)"), Some(9.0));
    assert!(eval("gamepad(7).raw").is_ok());
    assert!(eval("getGamepadStates(); clearGamepadStates(); s('bd')").is_ok());
    rudel_core::gamepad::remove_gamepad(7);
}

#[test]
fn serial_tags_each_hap_with_its_write() {
    use rudel_core::serial::request;
    let first = |src: &str| {
        let p = eval(src).expect(src);
        request(&p.query_arc(Frac::zero(), Frac::one()).remove(0).value).expect("a serial hap")
    };
    let w = first(r#"s("bd").serial()"#);
    assert_eq!(
        (w.name.as_str(), w.baud, w.bytes.as_slice()),
        ("default", 115_200, &b"s:bd"[..])
    );
    // `pure` holds an object as upstream's does.
    let w = first(r#"pure({action: 'go', speed: 3}).serial(9600, false, true, 'COM3')"#);
    assert_eq!(
        (w.name.as_str(), w.baud, w.bytes.as_slice()),
        ("COM3", 9600, &b"g(s:3)"[..])
    );
}

#[test]
fn mqtt_tags_each_hap_with_its_options() {
    let p = eval(
        r#"s("bd").mqtt(undefined, undefined, 'drums', 'ws://broker:9001/', 'me', 0.2, false)"#,
    )
    .expect("mqtt");
    let hap = p.query_arc(Frac::zero(), Frac::one()).remove(0);
    let msg = rudel_core::mqtt::publish(&hap.value, 1.0, 1.0).expect("an mqtt hap");
    assert_eq!(
        (
            msg.host.as_str(),
            msg.client.as_deref(),
            msg.topic.as_str(),
            msg.latency
        ),
        ("ws://broker:9001/", Some("me"), "drums", 0.2)
    );
    assert_eq!(msg.payload, br#"{"s":"bd"}"#);
}

#[test]
fn serial_flags_read_numbers_and_absence_as_javascript_does() {
    use rudel_core::serial::request;
    let bytes = |src: &str| {
        let p = eval(src).expect(src);
        let hap = p.query_arc(Frac::zero(), Frac::one()).remove(0);
        request(&hap.value).expect("a serial hap").bytes
    };
    // No checksum and whole names, whether left off or given as 0.
    assert_eq!(
        bytes("pure({action: 'go', speed: 3}).serial()"),
        b"go(speed:3)"
    );
    assert_eq!(
        bytes("pure({action: 'go', speed: 3}).serial(9600, 0, 0)"),
        b"go(speed:3)"
    );
    // 1 for single-character ids.
    assert_eq!(
        bytes("pure({action: 'go', speed: 3}).serial(9600, 0, 1)"),
        b"g(s:3)"
    );
}

#[test]
fn mqtt_add_meta_reads_a_number_as_javascript_does() {
    let payload = |src: &str| {
        let p = eval(src).expect(src);
        let hap = p.query_arc(Frac::zero(), Frac::one()).remove(0);
        rudel_core::mqtt::publish(&hap.value, 1.0, 1.0)
            .expect("an mqtt hap")
            .payload
    };
    let without = r#"s("bd").mqtt(undefined, undefined, 'drums', 'ws://b/', 'me', 0, 0)"#;
    assert_eq!(payload(without), br#"{"s":"bd"}"#);
    let with = r#"s("bd").mqtt(undefined, undefined, 'drums', 'ws://b/', 'me', 0, 1)"#;
    assert_ne!(payload(with), br#"{"s":"bd"}"#);
}

#[test]
fn output_targets_name_only_the_outputs_a_pattern_uses() {
    assert_eq!(
        crate::output_targets(&eval("s(\"bd\")").unwrap()),
        (false, false)
    );
    assert_eq!(
        crate::output_targets(&eval("note(60).midi()").unwrap()),
        (true, false)
    );
    assert_eq!(
        crate::output_targets(&eval("s(\"bd\").osc()").unwrap()),
        (false, true)
    );
}

#[test]
fn stack_by_centre_lines_a_short_pattern_up_in_the_middle() {
    let p = eval("stackBy('centre', s(\"a b c d\"), s(\"x\"))").unwrap();
    let x = p
        .query_arc(Frac::zero(), Frac::one())
        .into_iter()
        .find(|h| format!("{:?}", h.value).contains("\"x\""))
        .expect("x plays");
    assert_eq!(x.whole.unwrap().begin, Frac::new(3, 8));
    let p = eval("stackBy('center', s(\"a b c d\"), s(\"x\"))").unwrap();
    assert_eq!(p.query_arc(Frac::zero(), Frac::one()).len(), 5);
}

#[test]
fn on_schedule_gets_the_hap_its_clock_time_and_the_tempo() {
    // The one test that sets the transport: it is process-global.
    crate::triggers::set_transport(10.0, 3.0, 2.0);
    // The callback reports what it was given by raising it.
    let script = r#"s("bd sd").onSchedule((hap, time, cps) => { throw hap.value.s + ' ' + time + ' ' + cps })"#;
    let result = crate::eval_result(script).expect("eval");
    let mut hooks = result.trigger_hooks;
    let said: Vec<String> = result
        .pattern
        .query_arc(Frac::zero(), Frac::one())
        .iter()
        .map(|hap| hooks.fire(hap).expect("the callback raises"))
        .collect();
    // Cycle 3 is at 10 s and a cycle lasts half a second, so cycle 0 was at
    // 8.5 s and its second half a quarter of a second later.
    assert!(said[0].contains("bd 8.5 2"), "{said:?}");
    assert!(said[1].contains("sd 8.75 2"), "{said:?}");

    // Dominant by default, as upstream: the haps reach no output.
    let events = rudel_core::query_controls(&result.pattern, 1.0, 0.0, 1.0);
    assert!(events.is_empty(), "a dominant onSchedule still sounded");
    // `false` leaves the sound alone, and the tags never reach a back-end.
    let quiet = crate::eval_result(r#"s("bd sd").onSchedule(hap => hap, false)"#).expect("eval");
    let events = rudel_core::query_controls(&quiet.pattern, 1.0, 0.0, 1.0);
    assert_eq!(events.len(), 2);
    assert!(
        events
            .iter()
            .all(|e| e.controls.keys().all(|k| !k.starts_with('_')))
    );

    // The same transport, read back by a script.
    let pat = eval("n(getCps() * 100 + getClockTime())").expect("eval");
    match &values(&pat, 0, 1)[0] {
        Value::Map(m) => assert_eq!(m.get("n").and_then(|v| v.as_f64()), Some(210.0)),
        other => panic!("expected control map, got {other:?}"),
    }
}
