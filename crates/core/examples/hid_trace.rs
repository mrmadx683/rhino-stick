//! Offline USBPcap 1.5+ inspection. No HID handles or device commands.
use std::collections::HashSet;
use std::io::{BufReader, Read};

const USBPCAP: u16 = 249;
const LIMIT: usize = 16 * 1024 * 1024;
const SECTION: u32 = 0x0a0d0d0a;

fn word(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn dword(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}

#[derive(Default, Debug)]
struct Evidence {
    packets: usize,
    descriptor_pending: HashSet<u64>,
    identity: Option<(u16, u16)>,
    op5_before_identity: usize,
    commands: [usize; 6],
    unknown: usize,
    saves: usize,
    bulk_bytes: u64,
    op5_pending: HashSet<u64>,
    op5_success: usize,
    op5_error: usize,
}

impl Evidence {
    fn packet(&mut self, b: &[u8], bus: u16, addr: u16) -> Result<(), String> {
        if b.len() < 27 {
            return Err("Short USBPcap header".into());
        }
        if word(b, 17) != bus || word(b, 19) != addr {
            return Ok(());
        }
        self.packets += 1;
        let header = usize::from(word(b, 0));
        let payload = b.get(header..).ok_or("Truncated USBPcap header")?;
        if header < 27 || payload.len() != dword(b, 23) as usize {
            return Err("Invalid USBPcap payload length".into());
        }
        let submitted = b[16] & 1 == 0;
        if b[22] == 3 && b[21] == 4 && submitted {
            self.bulk_bytes += payload.len() as u64;
        }
        if b[22] != 2 || b[21] & 0x7f != 0 {
            return Ok(());
        }
        if header < 28 {
            return Err("Missing USBPcap control stage".into());
        }
        let irp = u64::from_le_bytes(b[2..10].try_into().unwrap());
        // Only associate a device descriptor with a matching standard
        // GET_DESCRIPTOR(Device) submission and successful USB completion.
        if !submitted && b[27] == 3 && self.descriptor_pending.remove(&irp) {
            if dword(b, 10) == 0 && payload.len() >= 18 && payload.starts_with(&[18, 1]) {
                let (vid, pid, rev) = (word(payload, 8), word(payload, 10), word(payload, 12));
                if vid != 0x0738 || !matches!(pid, 0x2215 | 0xa215) {
                    return Err(format!(
                        "Selected address contains a non-X-55 descriptor {vid:04X}:{pid:04X}"
                    ));
                }
                if self.identity.is_some_and(|id| id != (pid, rev)) {
                    return Err(
                        "Device identity changed. Select a shorter capture interval.".into(),
                    );
                }
                self.identity = Some((pid, rev));
            }
            return Ok(());
        }
        if !submitted && b[27] == 3 && self.op5_pending.remove(&irp) {
            if dword(b, 10) == 0 {
                self.op5_success += 1
            } else {
                self.op5_error += 1
            }
        }
        if !submitted || b[27] != 0 {
            return Ok(());
        }
        if self.op5_pending.contains(&irp) || self.descriptor_pending.contains(&irp) {
            return Err("Incomplete capture, request ID reused".into());
        }
        if payload.len() < 8 {
            return Err("Missing setup data".into());
        }
        if payload.starts_with(&[0x80, 6, 0, 1, 0, 0]) && word(payload, 6) >= 18 {
            self.descriptor_pending.insert(irp);
            return Ok(());
        }
        // Class/interface SET_REPORT, feature type, wIndex = MI_02.
        if payload[..2] != [0x21, 9] || payload[3] != 3 || word(payload, 4) != 2 {
            return Ok(());
        }
        let report = &payload[8..];
        if report.len() != usize::from(word(payload, 6))
            || report.len() < 2
            || report[0] != payload[2]
        {
            return Err(
                "Incomplete or mismatched feature report. Use USBPcap 1.5+ with complete payloads"
                    .into(),
            );
        }
        match (report[0], report[1]) {
            (1, 1) => self.saves += 1,
            (11, op @ 1..=5) => {
                self.commands[op as usize] += 1;
                if op == 5 {
                    if self.identity.is_none() {
                        self.op5_before_identity += 1;
                    }
                    if self.commands[5] <= 4 {
                        println!("Command 5 candidate at selected packet {}, length {}, first bytes {:02x?}",
                            self.packets,report.len(),&report[..report.len().min(10)]);
                    }
                    self.op5_pending.insert(irp);
                }
            }
            (11, _) => self.unknown += 1,
            _ => {}
        }
        Ok(())
    }
}

fn read_block(r: &mut impl Read, size: usize) -> Result<Vec<u8>, String> {
    if size > LIMIT {
        return Err("Record exceeds 16 MiB".into());
    }
    let mut data = vec![0; size];
    r.read_exact(&mut data).map_err(|e| e.to_string())?;
    Ok(data)
}

fn next_word(r: &mut impl Read) -> Result<Option<u32>, String> {
    let mut buf = [0; 4];
    if r.read(&mut buf[..1]).map_err(|e| e.to_string())? == 0 {
        return Ok(None);
    }
    r.read_exact(&mut buf[1..]).map_err(|e| e.to_string())?;
    Ok(Some(u32::from_le_bytes(buf)))
}

fn scan(mut r: impl Read, bus: u16, addr: u16) -> Result<Evidence, String> {
    let magic = next_word(&mut r)?.ok_or("Empty file")?;
    let mut result = Evidence::default();
    match magic {
        0xa1b2c3d4 | 0xa1b23c4d => {
            let header = read_block(&mut r, 20)?;
            if word(&header, 16) != USBPCAP {
                return Err("Expected USBPcap link type 249".into());
            }
            while next_word(&mut r)?.is_some() {
                let meta = read_block(&mut r, 12)?;
                if dword(&meta, 4) != dword(&meta, 8) {
                    return Err("Truncated pcap packet".into());
                }
                let packet = read_block(&mut r, dword(&meta, 4) as usize)?;
                result.packet(&packet, bus, addr)?;
            }
        }
        SECTION => {
            let mut interfaces = Vec::new();
            let mut kind = Some(SECTION);
            let mut section = false;
            while let Some(id) = kind {
                let size = next_word(&mut r)?.ok_or("Missing block length")?;
                if size < 12 || size % 4 != 0 {
                    return Err("Invalid pcapng block length".into());
                }
                let block = read_block(&mut r, size as usize - 8)?;
                let end = block.len() - 4;
                if dword(&block, end) != size {
                    return Err("Mismatched block lengths".into());
                }
                let body = &block[..end];
                match id {
                    SECTION => {
                        if section || body.len() < 16 || dword(body, 0) != 0x1a2b3c4d {
                            return Err("Use one little-endian pcapng section".into());
                        }
                        section = true;
                    }
                    1 if body.len() >= 8 => {
                        let link = word(body, 0);
                        if link == USBPCAP && interfaces.contains(&USBPCAP) {
                            return Err("Select a single USBPcap interface".into());
                        }
                        interfaces.push(link);
                    }
                    6 if body.len() >= 20 => {
                        let link = interfaces
                            .get(dword(body, 0) as usize)
                            .ok_or("Unknown capture interface")?;
                        if *link == USBPCAP {
                            let len = dword(body, 12);
                            if len != dword(body, 16) || len as usize > body.len() - 20 {
                                return Err("Truncated pcapng packet".into());
                            }
                            result.packet(&body[20..20 + len as usize], bus, addr)?;
                        }
                    }
                    1 | 2 | 3 | 6 => return Err("Malformed or unsupported pcapng record".into()),
                    _ => {}
                }
                kind = next_word(&mut r)?;
            }
        }
        _ => return Err("Expected little-endian pcap or pcapng".into()),
    }
    if result.packets == 0 {
        return Err("No USBPcap packets for the selected bus and address".into());
    }
    Ok(result)
}

fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args().collect();
    let [_, file, bus, addr] = args.as_slice() else {
        return Err("Expected CAPTURE BUS ADDRESS".into());
    };
    let input = BufReader::new(std::fs::File::open(file).map_err(|e| e.to_string())?);
    let data = scan(
        input,
        bus.parse().map_err(|_| "Invalid bus")?,
        addr.parse().map_err(|_| "Invalid address")?,
    )?;
    match data.identity {
        Some((pid, rev)) => {
            println!("Observed X-55 device descriptor 0738:{pid:04X}, bcdDevice {rev:04X}.")
        }
        None => println!("No matched X-55 device descriptor. Device identity is unverified."),
    }
    if data.op5_before_identity != 0 {
        println!(
            "{} command 5 candidates preceded any verified device descriptor.",
            data.op5_before_identity
        );
    }
    println!(
        "Selected packets {}. Report 11 counts for operations 1 through 5 {:?}, other {}.",
        data.packets,
        &data.commands[1..],
        data.unknown
    );
    println!(
        "Command 5 USB completions {} successful, {} failed, {} unmatched.",
        data.op5_success,
        data.op5_error,
        data.op5_pending.len()
    );
    println!(
        "Bulk OUT 04 bytes submitted {}. Explicit save requests {}.",
        data.bulk_bytes, data.saves
    );
    println!("Check for address reuse and capture gaps. USB completion cannot establish a curve change or temporary storage.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic header markers only. No guessed command 5 table format.
    fn setup(report: u8, op: u8) -> Vec<u8> {
        let mut b = vec![0u8; 28];
        b[0] = 28;
        b[2] = 42;
        b[17] = 1;
        b[19] = 7;
        b[22] = 2;
        b[23] = 72;
        b.extend([0x21, 9, report, 3, 2, 0, 64, 0, report, op]);
        b.resize(100, 0);
        b
    }

    fn identify(pid: u16, rev: u16) -> [Vec<u8>; 2] {
        let mut query = setup(11, 2);
        query.truncate(28);
        query[2] = 10;
        query[23] = 8;
        query.extend([0x80, 6, 0, 1, 0, 0, 18, 0]);
        let mut reply = query[..28].to_vec();
        reply[16] = 1;
        reply[23] = 18;
        reply[27] = 3;
        reply.extend([18, 1, 0, 2, 0, 0, 0, 64, 0x38, 7]);
        reply.extend(pid.to_le_bytes());
        reply.extend(rev.to_le_bytes());
        reply.extend([1, 2, 3, 1]);
        [query, reply]
    }

    #[test]
    fn pairs_usb_device_revision_before_classifying_command() {
        let [q, a] = identify(0x2215, 0x0057);
        let report = setup(11, 5);
        let evidence = scan(&pcap(&[q.clone(), a.clone(), report.clone()])[..], 1, 7).unwrap();
        assert_eq!(evidence.identity, Some((0x2215, 0x0057)));
        assert_eq!(evidence.op5_before_identity, 0);
        let mut mismatch = a.clone();
        mismatch[2] = 25;
        let evidence = scan(&pcap(&[q.clone(), mismatch, report])[..], 1, 7).unwrap();
        assert_eq!(evidence.identity, None);
        assert_eq!(evidence.op5_before_identity, 1);
        let [q2, a2] = identify(0xa215, 0x0077);
        assert!(scan(&pcap(&[q, a, q2, a2])[..], 1, 7).is_err());
        assert!(scan(&pcap(&identify(0x2221, 0x0057))[..], 1, 7).is_err());
    }

    fn pcap(frames: &[Vec<u8>]) -> Vec<u8> {
        let mut file = vec![0; 24];
        file[..4].copy_from_slice(&0xa1b2c3d4u32.to_le_bytes());
        file[20] = 249;
        for packet in frames {
            file.extend([0; 8]);
            file.extend((packet.len() as u32).to_le_bytes().repeat(2));
            file.extend(packet);
        }
        file
    }

    #[test]
    fn separates_transport_status_and_save() {
        for error in [false, true] {
            let mut status = setup(11, 5);
            status.truncate(28);
            status[10] = u8::from(error);
            status[16] = 1;
            status[23] = 0;
            status[27] = 3;
            let mut bulk = vec![0; 27 + 64];
            bulk[0] = 27;
            bulk[17] = 1;
            bulk[19] = 7;
            bulk[21] = 4;
            bulk[22] = 3;
            bulk[23] = 64;
            let file = pcap(&[setup(11, 3), bulk, setup(11, 5), status, setup(1, 1)]);
            let data = scan(&file[..], 1, 7).unwrap();
            assert_eq!(data.commands, [0, 0, 0, 1, 0, 1]);
            assert_eq!((data.bulk_bytes, data.saves), (64, 1));
            assert_eq!(data.op5_success, usize::from(!error));
            assert_eq!(data.op5_error, usize::from(error));
            assert!(data.op5_pending.is_empty());
        }
    }

    #[test]
    fn no_false_match_on_other_interfaces_requests_or_devices() {
        let mut frames = vec![setup(11, 2)];
        for index in [17, 19, 21, 28, 29, 31, 32] {
            let mut other = setup(11, 5);
            other[index] ^= 1;
            frames.push(other);
        }
        let data = scan(&pcap(&frames)[..], 1, 7).unwrap();
        assert_eq!(data.commands, [0, 0, 1, 0, 0, 0]);
        assert!(scan(&pcap(&frames)[..], 3, 7).is_err());
    }

    #[test]
    fn rejects_short_or_inconsistent_records() {
        let file = pcap(&[setup(11, 5)]);
        for n in 0..file.len() {
            assert!(scan(&file[..n], 1, 7).is_err())
        }
        for index in [0, 23, 34, 36] {
            let mut bad = setup(11, 5);
            bad[index] ^= 1;
            assert!(scan(&pcap(&[bad])[..], 1, 7).is_err());
        }
    }

    fn block(id: u32, body: &[u8]) -> Vec<u8> {
        let size = ((12 + body.len()) as u32).to_le_bytes();
        [&id.to_le_bytes()[..], &size, body, &size].concat()
    }

    #[test]
    fn pcapng_filters_non_usb_interfaces_and_reports_unmatched() {
        let mut body = vec![0; 16];
        body[..4].copy_from_slice(&0x1a2b3c4du32.to_le_bytes());
        let mut file = block(SECTION, &body);
        file.extend(block(1, &[1, 0, 0, 0, 0, 0, 0, 0]));
        file.extend(block(1, &[249, 0, 0, 0, 0, 0, 0, 0]));
        let mut epb = vec![0; 20];
        epb[12] = 100;
        epb[16] = 100;
        epb.extend(setup(11, 5));
        file.extend(block(6, &epb));
        epb[0] = 1;
        file.extend(block(6, &epb));
        let data = scan(&file[..], 1, 7).unwrap();
        assert_eq!(
            (data.packets, data.commands[5], data.op5_pending.len()),
            (1, 1, 1)
        );
        file.pop();
        assert!(scan(&file[..], 1, 7).is_err());
    }
}
