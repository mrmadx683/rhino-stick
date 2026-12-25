//! Read-only USB configuration descriptor parser for endpoint inventory.
#[derive(Debug, PartialEq)]
pub struct Endpoint {
    pub interface: u8,
    pub alternate: u8,
    pub class: u8,
    pub address: u8,
    pub transfer: u8,
    pub packet_bytes: u16,
    pub interval: u8,
}

pub fn endpoints(config: &[u8]) -> Result<Vec<Endpoint>, &'static str> {
    if config.len() < 9
        || config[0] != 9
        || config[1] != 2
        || usize::from(u16::from_le_bytes([config[2], config[3]])) != config.len()
    {
        return Err("Invalid USB configuration length");
    }
    let mut interface = None;
    let mut remaining = 0;
    let mut result = Vec::new();
    let mut data = &config[9..];
    while !data.is_empty() {
        let len = usize::from(data[0]);
        if len < 2 || len > data.len() {
            return Err("Malformed USB descriptor");
        }
        let d = &data[..len];
        match d[1] {
            4 if len >= 9 && remaining == 0 => {
                interface = Some((d[2], d[3], d[5]));
                remaining = d[4];
            }
            5 if len >= 7 && remaining > 0 => {
                let (interface, alternate, class) = interface.ok_or("Missing interface")?;
                result.push(Endpoint {
                    interface,
                    alternate,
                    class,
                    address: d[2],
                    transfer: d[3] & 3,
                    packet_bytes: u16::from_le_bytes([d[4], d[5]]) & 0x7ff,
                    interval: d[6],
                });
                remaining -= 1;
            }
            4 | 5 => return Err("Invalid interface or endpoint count"),
            _ => {}
        }
        data = &data[len..];
    }
    if remaining != 0 {
        return Err("Truncated endpoint list");
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bulk_out_and_invalid_descriptors() {
        let mut config = [
            9, 2, 25, 0, 1, 1, 0, 128, 50, 9, 4, 1, 0, 1, 255, 0, 0, 0, 7, 5, 3, 2, 64, 0, 0,
        ];
        let e = endpoints(&config).unwrap().remove(0);
        assert_eq!(
            (e.interface, e.address, e.transfer, e.packet_bytes),
            (1, 3, 2, 64)
        );
        assert!(endpoints(&config[..23]).is_err());
        config[13] = 2;
        assert!(endpoints(&config).is_err());
        config[9] = 0;
        assert!(endpoints(&config).is_err());
    }
}
