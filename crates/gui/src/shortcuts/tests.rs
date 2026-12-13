use super::*;

fn binding(key: &str) -> Chord {
    Chord {
        key: key.into(),
        ctrl: true,
        shift: false,
        alt: false,
    }
}

#[test]
fn blocked_release_does_not_strand_modifiers_or_start_another_chord() {
    let mut dispatcher = Dispatcher::default();
    assert!(dispatcher.transition(&[17, 16, 18, 71], |_, _| true));
    let mut log = Vec::new();
    assert!(!dispatcher.transition(&[72], |key, pressed| {
        log.push((key, pressed));
        key != 71
    }));
    assert_eq!(log, [(71, false), (18, false), (16, false), (17, false)]);
    assert_eq!(dispatcher.down, [71]);
    assert!(dispatcher.transition(&[], |key, pressed| key == 71 && !pressed));
    assert!(dispatcher.down.is_empty());
}

#[test]
fn tap_expires_even_if_the_throttle_never_reports_a_release() {
    let mut s = mapped();
    s.tap_only = true;
    let mut d = Dispatcher::default();
    d.edges(&mut s, 0, Some(0), Some(10), true);
    let b = 1 << 33;
    assert_eq!(d.edges(&mut s, b, Some(0), Some(10), false), [17, 71]);
    d.taps[0].1 = Instant::now();
    assert!(d.edges(&mut s, b, Some(0), Some(10), false).is_empty());
    d.edges(&mut s, 0, Some(0), Some(10), false);
    assert_eq!(d.edges(&mut s, b, Some(0), Some(10), false), [17, 71]);
    assert!(d.edges(&mut s, b, Some(0), None, false).is_empty());
    assert!(d.edges(&mut s, b, Some(0), Some(10), false).is_empty());
}
fn mapped() -> State {
    let mut table: Table = vec![Default::default(); N];
    table[33] = [Some(binding("G")), Some(binding("H")), Some(binding("J"))];
    table[34][0] = Some(binding("B"));
    State {
        enabled: true,
        table,
        ..Default::default()
    }
}

#[test]
fn every_mode_uses_the_same_physical_button() {
    for (slot, key) in [71, 72, 74].into_iter().enumerate() {
        let mut s = mapped();
        let mut d = Dispatcher::default();
        d.edges(&mut s, 0, Some(slot), Some(10), true);
        assert_eq!(
            d.edges(&mut s, 1 << 33, Some(slot), Some(10), false),
            [17, key]
        );
        assert_eq!(s.target, Some(10));
        assert!(d.edges(&mut s, 0, Some(slot), Some(10), false).is_empty());
    }
}

#[test]
fn no_retrigger_on_focus_or_mode_changes() {
    let mut s = mapped();
    let mut d = Dispatcher::default();
    let b = 1 << 33;
    assert!(d.edges(&mut s, b, Some(0), Some(1), true).is_empty());
    d.edges(&mut s, 0, Some(0), Some(1), false);
    assert_eq!(d.edges(&mut s, b, Some(0), Some(1), false), [17, 71]);
    assert!(d.edges(&mut s, b, None, Some(1), false).is_empty());
    assert!(d.edges(&mut s, b, Some(1), Some(1), false).is_empty());
    d.edges(&mut s, 0, Some(1), Some(1), false);
    assert_eq!(d.edges(&mut s, b, Some(1), Some(1), false), [17, 72]);
    assert!(d.edges(&mut s, b, Some(1), None, false).is_empty());
    d.edges(&mut s, 0, Some(1), Some(2), false);
    assert!(d.edges(&mut s, b, Some(1), Some(2), false).is_empty());
    assert!(d.edges(&mut s, b, Some(1), Some(1), false).is_empty());
}

#[test]
fn quick_taps_and_shared_modifiers_have_balanced_events() {
    let mut s = mapped();
    let mut d = Dispatcher::default();
    let a = 1 << 33;
    let b = 1 << 34;
    let mut log = Vec::new();
    for mask in [0, a, a, a | b, b, 0, b, 0] {
        let keys = d.edges(&mut s, mask, Some(0), Some(5), false);
        assert!(d.transition(&keys, |k, on| {
            log.push((k, on));
            true
        }));
    }
    assert_eq!(
        log,
        [
            (17, true),
            (71, true),
            (66, true),
            (71, false),
            (66, false),
            (17, false),
            (17, true),
            (66, true),
            (66, false),
            (17, false)
        ]
    );
}

#[test]
fn no_dial_keys_and_all_hat_directions_are_addressable() {
    let mut input = Inputs {
        buttons: DIAL,
        ..Default::default()
    };
    assert_eq!(control_mask(&input), 0);
    for n in 1..=8 {
        input.hats[0] = rhino_core::hat_to_centidegrees(n);
        assert_eq!(control_mask(&input), 1 << (48 + n));
    }
}

#[test]
fn paused_output_only_selects_and_never_injects() {
    let mut s = mapped();
    s.enabled = false;
    let mut d = Dispatcher::default();
    d.edges(&mut s, 0, Some(1), None, true);
    assert!(d.edges(&mut s, 1 << 33, Some(1), None, false).is_empty());
    assert_eq!(s.last_press, Some((33, Some(1))));
    assert_eq!(s.target, None);
}

#[test]
fn validates_key_names_and_rejects_reserved_chords() {
    for (key, vk) in [
        (Key::F12, 123),
        (Key::F, 70),
        (Key::Num3, 51),
        (Key::ArrowUp, 38),
        (Key::Space, 32),
        (Key::Minus, 189),
    ] {
        assert_eq!(binding(key.name()).code(), Some(vk));
    }
    let mut reserved = binding("F4");
    reserved.alt = true;
    assert!(reserved.code().is_none());
    assert!(binding("bogus").code().is_none());
}
