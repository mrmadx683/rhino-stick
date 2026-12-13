//! End-to-end check of the default per-mode button remapping, driven through the
//! same Engine + Profile data the GUI and CLI use. This exists because "does the
//! remap work?" depends on three layers agreeing (mapping table, engine select,
//! output write) and a unit test in one crate cannot see that.

use rhino_core::{Engine, Inputs, Profiles, STICK_BUTTON_COUNT};

/// Merged button number for a throttle button.
fn merged(throttle_button: u32) -> u32 {
    STICK_BUTTON_COUNT + throttle_button
}

/// Pressed virtual buttons for one physical button, in each dial position.
fn published_for(physical_throttle_button: u32) -> [Vec<u32>; 3] {
    let profiles = Profiles::default_rhino();
    let mut out: [Vec<u32>; 3] = Default::default();
    for (slot, results) in out.iter_mut().enumerate() {
        let mut engine = Engine::new(profiles.clone(), 1);
        // Drive the dial to `slot`: throttle 32/33/34 select M1/M2/M3.
        let dial_button = 32 + slot as u32;
        for _ in 0..5 {
            engine.observe_buttons(1u64 << (merged(dial_button) - 1));
        }
        assert_eq!(
            engine.slot(),
            slot,
            "dial should have settled on M{}",
            slot + 1
        );

        let mut inputs = Inputs::default();
        inputs.buttons = 1u64 << (merged(physical_throttle_button) - 1);
        *results = engine.frame(&inputs).buttons.iter().collect();
    }
    out
}

#[test]
fn throttle_23_publishes_a_different_number_in_each_mode() {
    let [m1, m2, m3] = published_for(23);
    assert_eq!(m1, vec![merged(23)], "M1 keeps the physical number");
    assert_eq!(m2, vec![63], "M2 publishes 63");
    assert_eq!(m3, vec![83], "M3 publishes 83");
}

#[test]
fn throttle_21_is_remapped_too() {
    // Reported in-game as "still 21 in every mode" while the feed was stopped.
    let [m1, m2, m3] = published_for(21);
    assert_eq!(m1, vec![merged(21)]);
    assert_eq!(m2, vec![61]);
    assert_eq!(m3, vec![81]);
}

#[test]
fn a_button_outside_the_range_is_identical_in_every_mode() {
    // Throttle 19 sits just below the remapped window (20..=31 in practice).
    let [m1, m2, m3] = published_for(19);
    assert_eq!(m1, vec![merged(19)]);
    assert_eq!(m2, vec![merged(19)]);
    assert_eq!(m3, vec![merged(19)]);
}

#[test]
fn the_range_boundaries_are_20_and_31() {
    // 20..=33 was requested; throttle 32/33 are the MODE dial and are excluded,
    // so the effective window ends at 31.
    for edge in [20u32, 31] {
        let [m1, m2, m3] = published_for(edge);
        assert_eq!(m1, vec![merged(edge)], "throttle {edge} is identity in M1");
        assert_ne!(m2, m1, "throttle {edge} must change in M2");
        assert_ne!(m3, m1, "throttle {edge} must change in M3");
    }
    for outside in [19u32, 34] {
        let [m1, m2, m3] = published_for(outside);
        assert_eq!(m1, m2, "throttle {outside} must not change between modes");
        assert_eq!(m1, m3, "throttle {outside} must not change between modes");
    }
}

#[test]
fn the_dial_itself_is_never_published() {
    // Throttle 32/33/34 are the mode dial: they select a profile and must not
    // reach games in any mode.
    for dial in [32u32, 33, 34] {
        let [m1, m2, m3] = published_for(dial);
        assert!(
            m1.is_empty() && m2.is_empty() && m3.is_empty(),
            "dial {dial} leaked"
        );
    }
}
