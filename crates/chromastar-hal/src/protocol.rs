use crate::error::HalError;

/// Device interface GUID `{86994c74-ad43-4812-b7e7-0c420b5c5fd7}` in Windows
/// little-endian mixed-endian layout.
pub const ACPI_BRIDGE_INTERFACE_GUID_BYTES: [u8; 16] = [
    0x74, 0x4C, 0x99, 0x86, 0x43, 0xAD, 0x12, 0x48, 0xB7, 0xE7, 0x0C, 0x42, 0x0B, 0x5C, 0x5F, 0xD7,
];

/// ACPI `_DSM` GUID `{93f224e4-fbdc-4bbf-add6-db71bdc0afad}` in Windows
/// little-endian mixed-endian layout.
pub const ACPI_DSM_GUID_BYTES: [u8; 16] = [
    0xE4, 0x24, 0xF2, 0x93, 0xDC, 0xFB, 0xBF, 0x4B, 0xAD, 0xD6, 0xDB, 0x71, 0xBD, 0xC0, 0xAF, 0xAD,
];

pub const IOCTL_ACPI_DSM: u32 = 0x0032_2400;
pub const IOCTL_APP_SETTINGS: u32 = 0x0032_240C;

pub const DSM_INPUT_SIZE: usize = 0x420;
pub const DSM_OUTPUT_SIZE: usize = 0x40C;
pub const DSM_PAYLOAD_MAX: usize = 0x100;
pub const APP_SETTINGS_SIZE: usize = 0x1000;
pub const APP_SETTINGS_WRITE_SIZE: usize = 0x1008;

pub const DSM_SIGNATURE: u32 = 0x4D53_445F;

pub fn build_dsm_input(command: u32, payload: &[u8]) -> Result<[u8; DSM_INPUT_SIZE], HalError> {
    if payload.len() > DSM_PAYLOAD_MAX {
        return Err(HalError::InvalidArgument(format!(
            "dsm payload {} bytes exceeds max {}",
            payload.len(),
            DSM_PAYLOAD_MAX
        )));
    }
    let mut buf = [0u8; DSM_INPUT_SIZE];
    buf[0x00..0x10].copy_from_slice(&ACPI_DSM_GUID_BYTES);
    buf[0x10..0x14].copy_from_slice(&0u32.to_le_bytes());
    buf[0x14..0x18].copy_from_slice(&DSM_SIGNATURE.to_le_bytes());
    buf[0x18..0x1C].copy_from_slice(&command.to_le_bytes());
    buf[0x1C..0x1E].copy_from_slice(&0x0104u16.to_le_bytes());
    buf[0x1E..0x22].copy_from_slice(&0x0100_0002u32.to_le_bytes());
    buf[0x22..0x22 + payload.len()].copy_from_slice(payload);
    Ok(buf)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcpiArg {
    Integer(u32),
    Buffer(Vec<u8>),
    Unknown { arg_type: u16, data: Vec<u8> },
}

pub fn parse_acpi_eval_output(buf: &[u8]) -> Result<Vec<AcpiArg>, HalError> {
    if buf.len() < 0x0C {
        return Err(HalError::Protocol(
            "output buffer shorter than ACPI_EVAL_OUTPUT_BUFFER header".into(),
        ));
    }
    let count = u32::from_le_bytes(buf[0x08..0x0C].try_into().unwrap()) as usize;
    let mut args = Vec::new();
    let mut pos = 0x0Cusize;
    for _ in 0..count {
        if pos + 4 > buf.len() {
            return Err(HalError::Protocol("truncated argument header".into()));
        }
        let arg_type = u16::from_le_bytes(buf[pos..pos + 2].try_into().unwrap());
        let data_len = u16::from_le_bytes(buf[pos + 2..pos + 4].try_into().unwrap()) as usize;
        let stride = 4 + data_len.max(4);
        if pos + stride > buf.len() {
            return Err(HalError::Protocol("truncated argument data".into()));
        }
        let data = buf[pos + 4..pos + 4 + data_len].to_vec();
        args.push(match arg_type {
            0 => {
                if data_len < 4 {
                    return Err(HalError::Protocol("integer argument shorter than 4 bytes".into()));
                }
                AcpiArg::Integer(u32::from_le_bytes(data[0..4].try_into().unwrap()))
            }
            2 => AcpiArg::Buffer(data),
            t => AcpiArg::Unknown {
                arg_type: t,
                data,
            },
        });
        pos += stride;
    }
    Ok(args)
}

pub fn build_app_settings_read_in() -> [u8; 12] {
    let mut buf = [0u8; 12];
    buf[0..4].copy_from_slice(&0u32.to_le_bytes());
    buf[4..8].copy_from_slice(&0u32.to_le_bytes());
    buf[8..12].copy_from_slice(&0x1000_0000u32.to_le_bytes());
    buf
}

pub fn build_app_settings_write_in(
    page: u16,
    offset: u16,
    data: &[u8],
) -> Result<[u8; APP_SETTINGS_WRITE_SIZE], HalError> {
    let start = ((page as usize) << 8) + offset as usize;
    if start + data.len() > APP_SETTINGS_SIZE {
        return Err(HalError::InvalidArgument(format!(
            "app settings write out of bounds: page {} offset {} len {} (limit {})",
            page,
            offset,
            data.len(),
            APP_SETTINGS_SIZE
        )));
    }
    let mut buf = [0u8; APP_SETTINGS_WRITE_SIZE];
    buf[0..4].copy_from_slice(&1u32.to_le_bytes());
    buf[4..6].copy_from_slice(&(start as u16).to_le_bytes());
    buf[6..8].copy_from_slice(&(data.len() as u16).to_le_bytes());
    buf[8..8 + data.len()].copy_from_slice(data);
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_guid_byte_order() {
        assert_eq!(
            ACPI_BRIDGE_INTERFACE_GUID_BYTES,
            [0x74, 0x4C, 0x99, 0x86, 0x43, 0xAD, 0x12, 0x48, 0xB7, 0xE7, 0x0C, 0x42, 0x0B, 0x5C,
             0x5F, 0xD7]
        );
    }

    #[test]
    fn dsm_guid_byte_order() {
        assert_eq!(
            ACPI_DSM_GUID_BYTES,
            [0xE4, 0x24, 0xF2, 0x93, 0xDC, 0xFB, 0xBF, 0x4B, 0xAD, 0xD6, 0xDB, 0x71, 0xBD, 0xC0,
             0xAF, 0xAD]
        );
    }

    #[test]
    fn dsm_input_exact_layout() {
        let payload = [0xAAu8; 8];
        let buf = build_dsm_input(0x0C, &payload).unwrap();
        assert_eq!(buf.len(), 1056);
        assert_eq!(&buf[0x00..0x10], &ACPI_DSM_GUID_BYTES);
        assert_eq!(u32::from_le_bytes(buf[0x10..0x14].try_into().unwrap()), 0);
        assert_eq!(u32::from_le_bytes(buf[0x14..0x18].try_into().unwrap()), 0x4D53_445F);
        assert_eq!(u32::from_le_bytes(buf[0x18..0x1C].try_into().unwrap()), 0x0C);
        assert_eq!(u16::from_le_bytes(buf[0x1C..0x1E].try_into().unwrap()), 0x0104);
        assert_eq!(u32::from_le_bytes(buf[0x1E..0x22].try_into().unwrap()), 0x0100_0002);
        assert_eq!(&buf[0x22..0x2A], &payload);
        assert!(buf[0x2A..].iter().all(|&b| b == 0));
    }

    #[test]
    fn dsm_input_empty_payload() {
        let buf = build_dsm_input(0x79, &[]).unwrap();
        assert_eq!(u32::from_le_bytes(buf[0x18..0x1C].try_into().unwrap()), 0x79);
        assert!(buf[0x22..].iter().all(|&b| b == 0));
    }

    #[test]
    fn dsm_input_rejects_oversized_payload() {
        assert!(build_dsm_input(0x0C, &[0u8; 257]).is_err());
        assert!(build_dsm_input(0x0C, &[0u8; 256]).is_ok());
    }

    #[test]
    fn parse_integer_and_buffer_args() {
        let mut buf = vec![0u8; 0x0C];
        buf[0x08..0x0C].copy_from_slice(&2u32.to_le_bytes());
        // Integer arg: type 0, len 4, value 42
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&4u16.to_le_bytes());
        buf.extend_from_slice(&42u32.to_le_bytes());
        // Buffer arg: type 2, len 3, data 1,2,3 (stride 4+4=8, one pad byte)
        buf.extend_from_slice(&2u16.to_le_bytes());
        buf.extend_from_slice(&3u16.to_le_bytes());
        buf.extend_from_slice(&[1, 2, 3, 0]);
        let args = parse_acpi_eval_output(&buf).unwrap();
        assert_eq!(args.len(), 2);
        assert_eq!(args[0], AcpiArg::Integer(42));
        assert_eq!(args[1], AcpiArg::Buffer(vec![1, 2, 3]));
    }

    #[test]
    fn parse_unknown_arg_type() {
        let mut buf = vec![0u8; 0x0C];
        buf[0x08..0x0C].copy_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&7u16.to_le_bytes());
        buf.extend_from_slice(&2u16.to_le_bytes());
        buf.extend_from_slice(&[9, 8, 0, 0]);
        let args = parse_acpi_eval_output(&buf).unwrap();
        assert_eq!(
            args[0],
            AcpiArg::Unknown {
                arg_type: 7,
                data: vec![9, 8]
            }
        );
    }

    #[test]
    fn parse_rejects_truncated_output() {
        assert!(parse_acpi_eval_output(&[0u8; 4]).is_err());
        // count=1 but no argument data follows
        let mut buf = vec![0u8; 0x0C];
        buf[0x08..0x0C].copy_from_slice(&1u32.to_le_bytes());
        assert!(parse_acpi_eval_output(&buf).is_err());
        // header claims 8 bytes but only 5 present
        let mut buf = vec![0u8; 0x0C];
        buf[0x08..0x0C].copy_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&[2u8, 0, 8u8, 0, 1]);
        assert!(parse_acpi_eval_output(&buf).is_err());
    }

    #[test]
    fn app_settings_read_in_layout() {
        let buf = build_app_settings_read_in();
        assert_eq!(u32::from_le_bytes(buf[0..4].try_into().unwrap()), 0);
        assert_eq!(u32::from_le_bytes(buf[4..8].try_into().unwrap()), 0);
        assert_eq!(u32::from_le_bytes(buf[8..12].try_into().unwrap()), 0x1000_0000);
    }

    #[test]
    fn app_settings_write_in_layout() {
        let data = [0x5Au8; 16];
        let buf = build_app_settings_write_in(0, 0x100, &data).unwrap();
        assert_eq!(buf.len(), 0x1008);
        assert_eq!(u32::from_le_bytes(buf[0..4].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(buf[4..6].try_into().unwrap()), 0x100);
        assert_eq!(u16::from_le_bytes(buf[6..8].try_into().unwrap()), 16);
        assert_eq!(&buf[8..24], &data);
        assert!(buf[24..].iter().all(|&b| b == 0));
    }

    #[test]
    fn app_settings_write_page_offset_encoding() {
        let data = [1u8, 2, 3];
        let buf = build_app_settings_write_in(1, 0x24, &data).unwrap();
        assert_eq!(u16::from_le_bytes(buf[4..6].try_into().unwrap()), 0x0124);
        assert_eq!(u16::from_le_bytes(buf[6..8].try_into().unwrap()), 3);
        assert_eq!(&buf[8..11], &data);
    }

    #[test]
    fn app_settings_write_bounds() {
        assert!(build_app_settings_write_in(0, 0x0FF0, &[0u8; 16]).is_ok());
        assert!(build_app_settings_write_in(0, 0x0FF1, &[0u8; 16]).is_err());
        assert!(build_app_settings_write_in(0x0F, 0xFE, &[0u8; 2]).is_ok());
        assert!(build_app_settings_write_in(0x10, 0x00, &[0u8; 1]).is_err());
    }
}