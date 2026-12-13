//! Local profile preview. This does not modify the physical game controllers.

use crate::{
    mode_from_buttons, ButtonSet, Inputs, ModeTracker, Profile, Profiles, MAX_BUTTONS,
    MODE_BUTTONS, PHYSICAL_BUTTONS, STICK_HAT,
};

/// One preview slot for every physical control.
pub const VIRTUAL_AXES: usize = crate::AxisSource::ALL.len();

/// One frame of output: normalized axes plus the set of pressed buttons.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// Normalized axis values in profile order.
    pub axes: [f64; VIRTUAL_AXES],
    /// Virtual buttons to publish. Wider than the physical set because a profile
    /// can map one physical button to a different number per profile.
    pub buttons: ButtonSet,
    /// Hat switches in centidegrees (or [`crate::POV_RELEASED`]), passed
    /// straight through to the virtual device's POVs.
    pub pov: [i16; VIRTUAL_POVS],
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            axes: [0.0; VIRTUAL_AXES],
            buttons: ButtonSet::EMPTY,
            pov: [crate::POV_RELEASED; VIRTUAL_POVS],
        }
    }
}

/// Bits used by the mode dial; these are consumed by the engine and never
/// published to games.
///
/// The dial lives on the **throttle** (buttons 32/33/34 = M1/M2/M3), measured by
/// cycling it with `hid-dump watch` while touching nothing else. Those three are
/// offset into the merged mask and masked out, so turning the dial never fires a
/// button in a game. There is no stick-side dial and therefore no mirror: an
/// earlier revision assumed stick 15/16/17 plus a throttle mirror, which made
/// mode switching dead because the watched bits were never pressed.
pub fn mode_button_mask() -> ButtonSet {
    let mut mask = ButtonSet::EMPTY;
    for button in MODE_BUTTONS {
        mask.set(merged_throttle_button(button));
    }
    mask
}

/// Stick buttons occupy the low 17 bits of the merged mask; throttle buttons
/// start above them.
const STICK_BUTTONS: u32 = crate::STICK_BUTTON_COUNT;

/// Merged button number (1-based) for a throttle button.
const fn merged_throttle_button(throttle_button: u32) -> u32 {
    STICK_BUTTONS + throttle_button
}

/// Upper limit for imported button mappings in local previews.
pub const VIRTUAL_BUTTONS: u32 = MAX_BUTTONS;

/// POV hat switches published on the virtual device.
///
/// Only the stick's 8-way hat is a real POV. The throttle's two page-0x05
/// (Simulation) fields look like hats in the descriptor but measure as
/// continuous 0..=15 controls - they are the mini-stick / mouse nipple - so
/// publishing them as POVs would show a bogus direction at rest.
pub const VIRTUAL_POVS: usize = 1;

/// Profile-aware pipeline: tracks the mode dial and turns one sample of the two
/// physical devices into one output frame.
pub struct Engine {
    profiles: Profiles,
    mode: ModeTracker,
    slot: usize,
}

impl Engine {
    /// `stable_required` is how many consecutive identical dial readings are
    /// needed before the profile actually swaps; the physical dial is clean, so
    /// three at a few hundred Hz is comfortably below a human detent.
    pub fn new(profiles: Profiles, stable_required: u32) -> Self {
        Self {
            profiles,
            mode: ModeTracker::new(stable_required),
            slot: 0,
        }
    }

    pub fn profiles(&self) -> &Profiles {
        &self.profiles
    }

    /// Swap in edited profiles without losing the dial lock.
    ///
    /// Rebuilding the engine from scratch would reset the slot to M1 until the
    /// debounce re-locks, which would flash the wrong profile on every edit.
    pub fn replace_profiles(&mut self, profiles: Profiles) {
        self.profiles = profiles;
    }

    pub fn profiles_mut(&mut self) -> &mut Profiles {
        &mut self.profiles
    }

    /// Currently selected slot (0 = M1).
    pub fn slot(&self) -> usize {
        self.slot
    }

    pub fn profile(&self) -> &Profile {
        self.profiles.slot(self.slot)
    }

    /// Feed the merged physical button mask. Returns the new slot when a dial
    /// change has been committed, so the caller can log or persist it.
    pub fn observe_buttons(&mut self, buttons: u64) -> Option<usize> {
        let slot = self.mode.update(mode_from_buttons(buttons))? as usize;
        self.slot = slot;
        Some(slot)
    }

    /// Current dial slot as inferred from the last sample, if known.
    pub fn dial_slot(&self) -> Option<u8> {
        self.mode.position()
    }

    /// Produce one output frame from one sample of the physical devices.
    pub fn frame(&self, inputs: &Inputs) -> Frame {
        let profile = self.profile();
        let mut frame = Frame::default();

        for (slot, binding) in profile.axes.iter().take(VIRTUAL_AXES).enumerate() {
            if !binding.config.enabled {
                continue;
            }
            let raw = binding.source.sample(inputs);
            frame.axes[slot] = binding.config.process(raw);
        }

        // Only the stick hat is a genuine POV; see `VIRTUAL_POVS`. The throttle's
        // two Simulation fields are analog and are published as axes instead.
        frame.pov[0] = inputs.hats[STICK_HAT];

        frame.buttons = if profile.buttons.is_empty() {
            // Identity mapping, minus the dial buttons.
            ButtonSet::from_low64(inputs.buttons).and(mode_button_mask().complement())
        } else {
            let mut mask = ButtonSet::EMPTY;
            for mapping in &profile.buttons {
                // `to` is the virtual button (up to VIRTUAL_BUTTONS); `from`
                // indexes the merged physical mask, which only spans 52 buttons.
                if mapping.to == 0
                    || mapping.to > VIRTUAL_BUTTONS
                    || mapping.from == 0
                    || mapping.from > PHYSICAL_BUTTONS
                {
                    continue;
                }
                if inputs.buttons & (1u64 << (mapping.from - 1)) != 0 {
                    mask.set(mapping.to);
                }
            }
            // The dial itself must never reach games, even if a profile maps it.
            mask.and(mode_button_mask().complement())
        };

        frame
    }
}

#[cfg(test)]
// Test fixtures build an `Inputs::default()` then set the few fields each case
// cares about; that reads better than a struct literal with six `..` fills, so
// this module opts out of the field-reassign lint.
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;
    use crate::{AxisSource, Profiles};

    fn engine() -> Engine {
        Engine::new(Profiles::default_rhino(), 2)
    }

    #[test]
    fn replacing_profiles_keeps_the_dial_slot() {
        let mut engine = engine();
        // M2 = throttle 33.
        let m2 = 1u64 << (merged_throttle_button(33) - 1);
        engine.observe_buttons(m2);
        engine.observe_buttons(m2);
        assert_eq!(engine.slot(), 1);

        let mut profiles = Profiles::default_rhino();
        profiles.m2.name = "edited".to_string();
        engine.replace_profiles(profiles);
        assert_eq!(engine.slot(), 1, "an edit must not reset the dial");
        assert_eq!(engine.profile().name, "edited");
    }

    #[test]
    fn stick_center_is_neutral_and_edges_are_full() {
        let engine = engine();
        let mut inputs = Inputs::default();
        // Every control at its measured rest value.
        inputs.stick = [32560, 32815, 2200];
        inputs.aux = [128, 127, 123, 109];
        let frame = engine.frame(&inputs);
        for axis in frame.axes.iter().take(3) {
            assert!(axis.abs() < 1e-9, "centre should be neutral, got {axis}");
        }

        let mut inputs = Inputs::default();
        inputs.stick = [65535, 0, 4095];
        let frame = engine.frame(&inputs);
        assert!((frame.axes[0] - 1.0).abs() < 1e-6, "X full right");
        assert!((frame.axes[1] + 1.0).abs() < 1e-6, "Y full back");
        assert!((frame.axes[2] - 1.0).abs() < 1e-6, "twist full");
    }

    #[test]
    fn throttle_idle_is_min_and_full_throw_is_max() {
        let engine = engine();
        let mut inputs = Inputs::default();
        inputs.throttle = [183, 183];
        let idle = engine.frame(&inputs);
        assert!(idle.axes[3] < -0.5, "idle sits near -1: {}", idle.axes[3]);

        inputs.throttle = [1023, 1023];
        let full = engine.frame(&inputs);
        assert!(full.axes[3] > 0.99 && full.axes[4] > 0.99);
    }

    #[test]
    fn dial_buttons_switch_profile_only_after_debounce() {
        let mut engine = engine();
        // M1 held (throttle 32).
        let m1 = 1u64 << (merged_throttle_button(32) - 1);
        assert_eq!(engine.observe_buttons(m1), None);
        assert_eq!(engine.observe_buttons(m1), Some(0));
        assert_eq!(engine.slot(), 0);

        // A single stray M3 reading must not swap.
        let m3 = 1u64 << (merged_throttle_button(34) - 1);
        assert_eq!(engine.observe_buttons(m3), None);
        assert_eq!(engine.observe_buttons(m1), None);
        assert_eq!(engine.slot(), 0);

        // Sustained M3 does.
        assert_eq!(engine.observe_buttons(m3), None);
        assert_eq!(engine.observe_buttons(m3), Some(2));
        assert_eq!(engine.slot(), 2);
    }

    #[test]
    fn mode_buttons_are_not_published() {
        let engine = engine();
        // Dial to M2 (throttle 33 -> merged 50) plus trigger (stick 1 -> bit 0).
        let dial_bit = merged_throttle_button(33) - 1;
        let mut inputs = Inputs::default();
        inputs.buttons = (1 << dial_bit) | (1 << 0);
        let frame = engine.frame(&inputs);
        assert!(
            !frame.buttons.is_set(merged_throttle_button(33)),
            "dial must be swallowed"
        );
        assert!(frame.buttons.is_set(1), "trigger passes through");

        // A plain throttle button (throttle 10) is untouched.
        let mut inputs = Inputs::default();
        inputs.buttons = 1 << (merged_throttle_button(10) - 1);
        let frame = engine.frame(&inputs);
        assert!(
            frame.buttons.is_set(merged_throttle_button(10)),
            "throttle button passes through"
        );
    }

    #[test]
    fn all_three_dial_positions_are_swallowed() {
        // Throttle 32/33/34 = merged 49/50/51. Any of them reaching games would
        // fire a button every time the profile changes.
        let engine = engine();
        for dial in [32u32, 33, 34] {
            let merged = merged_throttle_button(dial);
            let mut inputs = Inputs::default();
            inputs.buttons = (1 << (merged - 1)) | (1 << 0);
            let frame = engine.frame(&inputs);
            assert!(
                !frame.buttons.is_set(merged),
                "dial button {dial} must be swallowed"
            );
            assert!(frame.buttons.is_set(1), "trigger still passes through");
        }
    }

    #[test]
    fn other_throttle_buttons_are_not_swallowed() {
        // Only the three dial buttons are masked; neighbours (throttle 31 and
        // 35) must reach games untouched.
        let engine = engine();
        for button in [31u32, 35] {
            let merged = merged_throttle_button(button);
            let mut inputs = Inputs::default();
            inputs.buttons = 1 << (merged - 1);
            let frame = engine.frame(&inputs);
            assert!(
                frame.buttons.is_set(merged),
                "throttle button {button} must pass through"
            );
        }
    }

    #[test]
    fn only_the_stick_hat_is_published_as_a_pov() {
        let engine = engine();
        let mut inputs = Inputs::default();
        // Stick hat at 135 degrees (raw HID value 4 -> 13500 centidegrees).
        inputs.hats = [crate::hat_to_centidegrees(4)];
        let frame = engine.frame(&inputs);
        assert_eq!(frame.pov[0], 13500);
    }

    #[test]
    fn stick_hat_at_rest_is_neutral() {
        // Measured: the stick hat reports 0 when centred, and its declared
        // logical range is 1..=8, so 0 must not become "pressed forward".
        let engine = engine();
        let mut inputs = Inputs::default();
        inputs.hats = [crate::hat_to_centidegrees(0)];
        let frame = engine.frame(&inputs);
        assert_eq!(frame.pov[0], crate::POV_RELEASED, "centred hat is neutral");
    }

    #[test]
    fn explicit_mapping_replaces_identity() {
        let mut profiles = Profiles::default_rhino();
        profiles.m1.buttons = vec![crate::ButtonMapping { from: 1, to: 5 }];
        let engine = Engine::new(profiles, 2);
        let mut inputs = Inputs::default();
        inputs.buttons = (1 << 0) | (1 << 1);
        let frame = engine.frame(&inputs);
        // An explicit mapping replaces the identity map entirely: only button 5.
        assert_eq!(frame.buttons.iter().collect::<Vec<_>>(), vec![5]);
    }

    #[test]
    fn per_mode_mapping_publishes_different_numbers_for_one_button() {
        // The HOTAS trick: physical button 23 becomes virtual 23 in M1 but
        // virtual 70 in M2, so a game can bind the two modes separately.
        let mut profiles = Profiles::default_rhino();
        profiles.m1.buttons = vec![crate::ButtonMapping { from: 23, to: 23 }];
        profiles.m2.buttons = vec![crate::ButtonMapping { from: 23, to: 70 }];
        let mut engine = Engine::new(profiles, 1);

        let mut inputs = Inputs::default();
        inputs.buttons = 1 << (23 - 1);

        engine.observe_buttons(1u64 << (merged_throttle_button(32) - 1)); // dial to M1
        for _ in 0..4 {
            engine.observe_buttons(1u64 << (merged_throttle_button(32) - 1));
        }
        assert_eq!(engine.slot(), 0);
        let m1 = engine.frame(&inputs).buttons;
        assert!(m1.is_set(23), "M1 publishes button 23");
        assert!(!m1.is_set(70));

        for _ in 0..4 {
            engine.observe_buttons(1u64 << (merged_throttle_button(33) - 1)); // dial to M2
        }
        assert_eq!(engine.slot(), 1);
        let m2 = engine.frame(&inputs).buttons;
        assert!(m2.is_set(70), "M2 publishes the same button as 70");
        assert!(!m2.is_set(23));
    }

    #[test]
    fn buttons_above_64_are_representable() {
        // The whole point of ButtonSet: a published set is not limited to u64.
        let mut set = ButtonSet::EMPTY;
        set.set(128);
        set.set(65);
        assert!(set.is_set(128) && set.is_set(65));
        assert!(!set.is_set(64));
        assert_eq!(set.iter().collect::<Vec<_>>(), vec![65, 128]);
    }

    #[test]
    fn out_of_range_button_mapping_is_ignored_not_panic() {
        // A hand-edited profile with `from` past the physical button count must
        // be skipped rather than read out of bounds or invent a button.
        let mut profiles = Profiles::default_rhino();
        profiles.m1.buttons = vec![crate::ButtonMapping { from: 100, to: 5 }];
        let engine = Engine::new(profiles, 2);
        let mut inputs = Inputs::default();
        inputs.buttons = u64::MAX; // everything pressed
        let frame = engine.frame(&inputs);
        assert!(
            !frame.buttons.is_set(5),
            "out-of-range mapping must not fire"
        );
    }

    #[test]
    fn disabled_axis_stays_centred() {
        let mut profiles = Profiles::default_rhino();
        let binding = profiles
            .m1
            .axes
            .iter_mut()
            .find(|b| b.source == AxisSource::AuxZ)
            .unwrap();
        binding.config.enabled = false;
        let engine = Engine::new(profiles, 2);
        let mut inputs = Inputs::default();
        inputs.aux = [255, 0, 0, 0];
        let frame = engine.frame(&inputs);
        assert_eq!(frame.axes[5], 0.0);
    }
}
