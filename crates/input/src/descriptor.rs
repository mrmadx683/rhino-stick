//! HID report-descriptor parser.
//!
//! We only need enough of the grammar to place input fields at correct bit
//! offsets and give them human names: main items (input/output/feature),
//! the global state that sizes them, and local usages.

use std::collections::HashMap;

/// One variable (or one array slot) in an input report.
#[derive(Debug, Clone)]
pub struct Field {
    pub report_id: u8,
    pub bit_offset: u32,
    pub bit_size: u32,
    pub logical_min: i64,
    pub logical_max: i64,
    pub physical: Option<String>,
    pub usage_page: u16,
    pub usage: u32,
    pub is_signed: bool,
    pub is_array: bool,
}

impl Field {
    pub fn usage_label(&self) -> String {
        let base = match self.usage_page {
            0x01 => generic_desktop(self.usage),
            0x02 => format!("Sim {:#04x}", self.usage),
            0x09 => format!("Button {}", self.usage),
            0x0c => format!("Consumer {:#06x}", self.usage),
            page => format!("Usage {page:04x}:{:04x}", self.usage),
        };
        if self.is_array {
            format!("{base} (array)")
        } else {
            base
        }
    }
}

fn generic_desktop(usage: u32) -> String {
    let name = match usage {
        0x01 => "Pointer",
        0x02 => "Mouse",
        0x04 => "Joystick",
        0x05 => "Game pad",
        0x06 => "Keyboard",
        0x07 => "Keypad",
        0x08 => "Multi-axis",
        0x30 => "X",
        0x31 => "Y",
        0x32 => "Z",
        0x33 => "Rx",
        0x34 => "Ry",
        0x35 => "Rz",
        0x36 => "Slider",
        0x37 => "Dial",
        0x38 => "Wheel",
        0x39 => "Hat switch",
        0x80 => "System control",
        other => return format!("GD {other:#04x}"),
    };
    name.to_string()
}

#[derive(Clone, Default)]
struct Globals {
    usage_page: u16,
    logical_min: i64,
    logical_max: i64,
    physical_min: i64,
    physical_max: i64,
    report_size: u32,
    report_count: u32,
    report_id: u8,
}

#[derive(Default)]
struct Locals {
    /// Usages, each possibly carrying its own page in the high half.
    usages: Vec<(u16, u32)>,
    usage_min: Option<u32>,
    usage_max: Option<u32>,
}

/// Parse an input report descriptor into fields in report order.
pub fn parse_descriptor(data: &[u8]) -> Vec<Field> {
    let mut fields = Vec::new();
    let mut globals = Globals::default();
    let mut stack: Vec<Globals> = Vec::new();
    let mut locals = Locals::default();
    // Bit cursor per (report type, report id); only input (0) is emitted.
    let mut offsets: HashMap<(u8, u8), u32> = HashMap::new();

    let mut i = 0usize;
    while i < data.len() {
        let prefix = data[i];

        if prefix == 0xfe {
            // Long item: prefix, data-size, tag, data.
            if i + 3 > data.len() {
                break;
            }
            let size = data[i + 1] as usize;
            i += 3 + size;
            continue;
        }

        let size = match prefix & 0x03 {
            0 => 0usize,
            1 => 1,
            2 => 2,
            _ => 4,
        };
        if i + 1 + size > data.len() {
            break;
        }
        let kind = (prefix >> 2) & 0x03;
        let tag = (prefix >> 4) & 0x0f;
        let payload = &data[i + 1..i + 1 + size];
        let raw = bytes_to_u32(payload);
        let signed = bytes_to_signed(payload);
        i += 1 + size;

        match kind {
            // Main items
            0 => {
                match tag {
                    0x08 => {
                        // Input
                        let constant = raw & 0x01 != 0;
                        let variable = raw & 0x02 != 0;
                        let cursor = offsets.entry((0, globals.report_id)).or_insert(0);

                        if !constant && globals.report_size > 0 {
                            if variable {
                                for slot in 0..globals.report_count {
                                    let (page, usage) = locals.usage_at(slot, globals.usage_page);
                                    fields.push(Field {
                                        report_id: globals.report_id,
                                        bit_offset: *cursor,
                                        bit_size: globals.report_size,
                                        logical_min: globals.logical_min,
                                        logical_max: globals.logical_max,
                                        physical: physical_label(&globals),
                                        usage_page: page,
                                        usage,
                                        is_signed: globals.logical_min < 0,
                                        is_array: false,
                                    });
                                    *cursor += globals.report_size;
                                }
                            } else {
                                let (page, usage) = locals.usage_at(0, globals.usage_page);
                                let bits = globals.report_size * globals.report_count.max(1);
                                fields.push(Field {
                                    report_id: globals.report_id,
                                    bit_offset: *cursor,
                                    bit_size: bits.min(64),
                                    logical_min: globals.logical_min,
                                    logical_max: globals.logical_max,
                                    physical: physical_label(&globals),
                                    usage_page: page,
                                    usage,
                                    is_signed: globals.logical_min < 0,
                                    is_array: true,
                                });
                                *cursor += bits;
                            }
                        } else {
                            *cursor += globals.report_size * globals.report_count;
                        }
                        locals = Locals::default();
                    }
                    0x09 | 0x0b => {
                        // Output / Feature: advance their own cursor so input
                        // offsets stay independent, then forget the locals.
                        let key = (if tag == 0x09 { 1 } else { 2 }, globals.report_id);
                        let cursor = offsets.entry(key).or_insert(0);
                        *cursor += globals.report_size * globals.report_count;
                        locals = Locals::default();
                    }
                    0x0a | 0x0c => {
                        // Collection / End Collection.
                        locals = Locals::default();
                    }
                    _ => {
                        locals = Locals::default();
                    }
                }
            }
            // Global items
            1 => match tag {
                0x00 => globals.usage_page = raw as u16,
                0x01 => globals.logical_min = signed,
                0x02 => globals.logical_max = signed,
                0x03 => globals.physical_min = signed,
                0x04 => globals.physical_max = signed,
                0x07 => globals.report_size = raw,
                0x08 => globals.report_id = raw as u8,
                0x09 => globals.report_count = raw,
                0x0a => stack.push(globals.clone()),
                0x0b => {
                    if let Some(prev) = stack.pop() {
                        globals = prev;
                    }
                }
                _ => {}
            },
            // Local items
            2 => match tag {
                0x00 => {
                    // A 4-byte usage item encodes its own page.
                    if size == 4 {
                        locals.usages.push(((raw >> 16) as u16, raw & 0xffff));
                    } else {
                        locals.usages.push((globals.usage_page, raw));
                    }
                }
                0x01 => locals.usage_min = Some(raw),
                0x02 => locals.usage_max = Some(raw),
                _ => {}
            },
            _ => {}
        }
    }

    fields
}

impl Locals {
    /// Usage for variable slot `slot`, honouring usage ranges (buttons).
    fn usage_at(&self, slot: u32, default_page: u16) -> (u16, u32) {
        if let Some(&(page, usage)) = self.usages.get(slot as usize) {
            return (page, usage);
        }
        if let (Some(min), Some(max)) = (self.usage_min, self.usage_max) {
            let usage = (min + slot).min(max);
            return (default_page, usage);
        }
        if let Some(&(page, usage)) = self.usages.first() {
            return (page, usage);
        }
        (default_page, 0)
    }
}

fn physical_label(g: &Globals) -> Option<String> {
    if g.physical_max > g.physical_min && (g.physical_min != 0 || g.physical_max != 0) {
        Some(format!("{}..{}", g.physical_min, g.physical_max))
    } else {
        None
    }
}

fn bytes_to_u32(bytes: &[u8]) -> u32 {
    match bytes.len() {
        1 => bytes[0] as u32,
        2 => u16::from_le_bytes([bytes[0], bytes[1]]) as u32,
        4 => u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        _ => 0,
    }
}

fn bytes_to_signed(bytes: &[u8]) -> i64 {
    match bytes.len() {
        1 => bytes[0] as i8 as i64,
        2 => i16::from_le_bytes([bytes[0], bytes[1]]) as i64,
        4 => i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as i64,
        _ => 0,
    }
}

/// Extract every input field present in `frame`, returning `(field index, value)`.
pub fn decode_input(fields: &[Field], frame: &[u8]) -> Vec<(usize, i64)> {
    if frame.is_empty() {
        return Vec::new();
    }
    let uses_ids = fields.iter().any(|f| f.report_id != 0);
    let (id, payload) = if uses_ids {
        (frame[0], &frame[1..])
    } else {
        (0u8, frame)
    };

    let mut out = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        if field.report_id != id {
            continue;
        }
        let Some(bits) = get_bits(payload, field.bit_offset, field.bit_size) else {
            continue;
        };
        let value = if field.is_signed {
            sign_extend(bits, field.bit_size)
        } else {
            bits as i64
        };
        out.push((index, value));
    }
    out
}

fn get_bits(data: &[u8], offset: u32, len: u32) -> Option<u64> {
    if len == 0 || len > 64 {
        return None;
    }
    let mut value = 0u64;
    for k in 0..len {
        let bit = offset + k;
        let byte = *data.get((bit / 8) as usize)?;
        let set = (byte >> (bit % 8)) & 1;
        value |= (set as u64) << k;
    }
    Some(value)
}

fn sign_extend(bits: u64, len: u32) -> i64 {
    if len == 0 || len >= 64 {
        return bits as i64;
    }
    let sign = 1u64 << (len - 1);
    if bits & sign != 0 {
        (bits | (!0u64 << len)) as i64
    } else {
        bits as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_buttons_and_axis() {
        // Usage Page (Generic Desktop), Usage (Joystick), Collection (Application),
        //   Usage (X), Logical Min (-512), Logical Max (511), Report Size (10),
        //   Report Count (1), Input (Data,Var,Abs),
        //   Report Size (6), Report Count (1), Input (Const,Var,Abs),
        //   Usage Min (1), Usage Max (3)... simplified to 3 explicit buttons.
        let d = [
            0x05, 0x01, 0x09, 0x04, 0xa1, 0x01, 0x09, 0x30, 0x16, 0x00, 0xfe, 0x26, 0xff, 0x01,
            0x75, 0x0a, 0x95, 0x01, 0x81, 0x02, 0x75, 0x06, 0x95, 0x01, 0x81, 0x03, 0x05, 0x09,
            0x15, 0x00, 0x25, 0x01, 0x19, 0x01, 0x29, 0x03, 0x75, 0x01, 0x95, 0x03, 0x81, 0x02,
            0xc0,
        ];
        let fields = parse_descriptor(&d);
        assert_eq!(fields.len(), 4, "one axis plus three buttons");
        assert_eq!(fields[0].bit_size, 10);
        assert_eq!(fields[0].logical_min, -512);
        assert_eq!(fields[1].bit_offset, 16);
        assert_eq!(fields[1].bit_size, 1);
        assert_eq!(fields[1].usage_label(), "Button 1");
        assert_eq!(fields[3].usage_label(), "Button 3");

        // Axis at max (511) across two bytes; buttons 1 and 3 down.
        let frame = [0xff, 0x01, 0b101];
        let decoded = decode_input(&fields, &frame);
        assert_eq!(decoded[0].1, 511);
        assert_eq!(decoded[2].1, 0);
        assert_eq!(decoded[3].1, 1);
    }

    #[test]
    fn sign_extension() {
        assert_eq!(sign_extend(0b1000, 4), -8);
        assert_eq!(sign_extend(0b0111, 4), 7);
        assert_eq!(sign_extend(0x1ff, 10), 511);
        assert_eq!(sign_extend(0x3ff, 10), -1);
    }
}
