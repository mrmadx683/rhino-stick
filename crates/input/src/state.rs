//! Decoded state of the two physical Rhino devices.
//!
//! The descriptors are read from the devices at runtime, so this module works
//! from `Field` metadata rather than hard-coded bit offsets: the same code
//! handles a firmware that adds a report ID or reorders fields.

use crate::descriptor::{decode_input, Field};

/// Current state of the stick.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StickState {
    /// Generic Desktop X, 0..=65535, centre ~32768.
    pub x: i32,
    /// Generic Desktop Y, 0..=65535, centre ~32768.
    pub y: i32,
    /// Rz (twist), 0..=4095.
    pub twist: i32,
    /// Hat switch, 0 = released, 1..=8 clockwise from north.
    pub hat: i32,
    /// Button bitmask, bit `i` = HID button `i + 1`.
    pub buttons: u64,
}

impl StickState {
    pub fn decode(fields: &[Field], report: &[u8]) -> Self {
        let mut state = Self::default();
        for (index, value) in decode_input(fields, report) {
            let field = &fields[index];
            let value = value as i32;
            match (field.usage_page, field.usage) {
                (0x01, 0x30) => state.x = value,
                (0x01, 0x31) => state.y = value,
                (0x01, 0x35) => state.twist = value,
                (0x01, 0x39) => state.hat = value,
                (0x09, button) => state.set_button(button, value),
                _ => {}
            }
        }
        state
    }

    fn set_button(&mut self, button: u32, value: i32) {
        if (1..=64).contains(&button) && value != 0 {
            self.buttons |= 1u64 << (button - 1);
        }
    }
}

/// Current state of the throttle assembly.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ThrottleState {
    /// Left throttle quadrant (Generic Desktop X), 0..=1023.
    pub quadrant_left: i32,
    /// Right throttle quadrant (Generic Desktop Y), 0..=1023.
    pub quadrant_right: i32,
    /// The four 8-bit controls on the base, in HID usage order:
    /// `[Z, Rx, Rz, Ry]`. Two rotaries and two others (slider(s)).
    pub aux: [i32; 4],
    /// The two 4-bit Simulation (usage page 0x05) fields on the throttle handle:
    /// the mini-stick / mouse nipple. Despite the descriptor presenting them as
    /// 4-bit hats, they measure as continuous 0..=15 values, so they are treated
    /// as analog controls rather than POV directions.
    pub hats: [i32; 2],
    /// Button bitmask, bit `i` = HID button `i + 1`.
    pub buttons: u64,
}

impl ThrottleState {
    pub fn decode(fields: &[Field], report: &[u8]) -> Self {
        let mut state = Self::default();
        for (index, value) in decode_input(fields, report) {
            let field = &fields[index];
            let value = value as i32;
            match (field.usage_page, field.usage) {
                (0x01, 0x30) => state.quadrant_left = value,
                (0x01, 0x31) => state.quadrant_right = value,
                (0x01, 0x32) => state.aux[0] = value,
                (0x01, 0x33) => state.aux[1] = value,
                (0x01, 0x35) => state.aux[2] = value,
                (0x01, 0x34) => state.aux[3] = value,
                (0x05, 0x24) => state.hats[0] = value,
                (0x05, 0x26) => state.hats[1] = value,
                (0x09, button) if (1..=64).contains(&button) && value != 0 => {
                    state.buttons |= 1u64 << (button - 1);
                }
                _ => {}
            }
        }
        state
    }
}

/// Stick buttons occupy the low 14 bits, throttle buttons bits 14..=48.
///
/// The stick's descriptor declares 17 button bits, but 15/16/17 are
/// manufacturing headroom rather than wired controls (bit 63 reads high at
/// rest), so they are masked off here and never reach the merged state.
const STICK_BUTTONS: u32 = rhino_core::STICK_BUTTON_COUNT;
const THROTTLE_BUTTONS: u32 = rhino_core::THROTTLE_BUTTON_COUNT;
const STICK_BUTTON_MASK: u64 = (1u64 << STICK_BUTTONS) - 1;
const THROTTLE_BUTTON_MASK: u64 = ((1u64 << THROTTLE_BUTTONS) - 1) << STICK_BUTTONS;

/// Fold one input report into the engine's combined input state.
///
/// Both the CLI and the GUI go through this, so the button numbering used by
/// profiles is defined in exactly one place: stick 1..=14 become bits 0..=13
/// and throttle 1..=35 become bits 14..=48.
pub fn merge_report(
    kind: crate::DeviceKind,
    report: &[u8],
    descriptors: &crate::Descriptors,
    inputs: &mut rhino_core::Inputs,
) {
    match kind {
        crate::DeviceKind::Stick if !descriptors.stick.is_empty() => {
            let stick = StickState::decode(&descriptors.stick, report);
            inputs.stick = [stick.x, stick.y, stick.twist];
            inputs.hats[0] = rhino_core::hat_to_centidegrees(stick.hat);
            inputs.buttons =
                (inputs.buttons & !STICK_BUTTON_MASK) | (stick.buttons & STICK_BUTTON_MASK);
        }
        crate::DeviceKind::Throttle if !descriptors.throttle.is_empty() => {
            let throttle = ThrottleState::decode(&descriptors.throttle, report);
            inputs.throttle = [throttle.quadrant_left, throttle.quadrant_right];
            inputs.aux = throttle.aux;
            // The two page-0x05 fields are the mini-stick / mouse nipple: they
            // measure as continuous analog, so they feed axis sources rather
            // than POV slots. (Publishing them as POVs is what made POV 2/3 sit
            // at "Northwest": their resting value of 8 mapped to 31500 degrees.)
            inputs.nipple = [throttle.hats[0], throttle.hats[1]];
            inputs.buttons = (inputs.buttons & !THROTTLE_BUTTON_MASK)
                | (throttle.buttons << STICK_BUTTONS & THROTTLE_BUTTON_MASK);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn field(usage_page: u16, usage: u32, bit_offset: u32, bit_size: u32) -> Field {
        Field {
            report_id: 0,
            bit_offset,
            bit_size,
            logical_min: 0,
            logical_max: (1i64 << bit_size) - 1,
            physical: None,
            usage_page,
            usage,
            is_signed: false,
            is_array: false,
        }
    }

    #[test]
    fn decodes_stick_layout() {
        let fields = vec![
            field(0x01, 0x30, 0, 16),
            field(0x01, 0x31, 16, 16),
            field(0x01, 0x35, 32, 12),
            field(0x01, 0x39, 44, 4),
            field(0x09, 1, 48, 1),
            field(0x09, 3, 50, 1),
        ];
        // X=0x8000, Y=0x0001, twist=0xabc, hat=5, buttons 1 and 3 down.
        let report = [0x00, 0x80, 0x01, 0x00, 0xbc, 0x5a, 0b101, 0x00];
        let state = StickState::decode(&fields, &report);
        assert_eq!(state.x, 0x8000);
        assert_eq!(state.y, 1);
        assert_eq!(state.twist, 0xabc);
        assert_eq!(state.hat, 5);
        assert_eq!(state.buttons, 0b101);
    }

    #[test]
    fn decodes_throttle_layout() {
        let fields = vec![
            field(0x01, 0x30, 0, 10),
            field(0x01, 0x31, 10, 10),
            field(0x01, 0x32, 24, 8),
            field(0x01, 0x33, 32, 8),
            field(0x01, 0x35, 40, 8),
            field(0x01, 0x34, 48, 8),
            field(0x05, 0x24, 56, 4),
            field(0x05, 0x26, 60, 4),
            field(0x09, 32, 64, 1),
        ];
        let mut report = [0u8; 9];
        report[0] = 0xff;
        report[1] = 0x03; // X = 1023
        report[2] = 0x00;
        report[3] = 0x80; // Z = 128
        report[4] = 0x7f; // Rx = 127
        report[5] = 0x7b; // Rz = 123
        report[6] = 0x6d; // Ry = 109
        report[7] = 0x08; // hat 0 = 8
        report[8] = 0x09; // button 32 + hat 1 high nibble = 0
        let state = ThrottleState::decode(&fields, &report);
        assert_eq!(state.quadrant_left, 1023);
        assert_eq!(state.aux, [128, 127, 123, 109]);
        assert_eq!(state.hats[0], 8);
        assert_eq!(state.buttons, 1 << 31);
    }
}
