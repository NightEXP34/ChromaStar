pub mod board;
pub mod ec;
pub mod error;
pub mod fan_curve;
pub mod nvml;
pub mod privacy;
pub mod protocol;
pub mod sys_win;
pub mod transport;

#[cfg(test)]
mod sys_win_tests {
    use super::sys_win::parse_smbios_raw_table;

    fn str_area(strings: &[&str]) -> Vec<u8> {
        if strings.is_empty() {
            return vec![0, 0];
        }
        let mut v = Vec::new();
        for s in strings {
            v.extend_from_slice(s.as_bytes());
            v.push(0);
        }
        v.push(0); // double NUL terminator
        v
    }

    fn structure(r#type: u8, formatted_after_header: &[u8], strings: &[&str]) -> Vec<u8> {
        let mut v = vec![r#type, (4 + formatted_after_header.len()) as u8];
        v.extend_from_slice(&0u16.to_le_bytes()); // handle
        v.extend_from_slice(formatted_after_header);
        v.extend_from_slice(&str_area(strings));
        v
    }

    fn synthetic_table() -> Vec<u8> {
        // Type 0 BIOS: vendor at pos+4, version at pos+5
        let bios = structure(0, &[1, 2], &["INSYDE Corp.", "1.07.03RCOLO2"]);
        // Type 1 System: manufacturer at pos+4, product at pos+5
        let system = structure(1, &[1, 2], &["COLORFUL", "P15 23"]);
        // Type 2 BaseBoard: product at pos+5
        let board = structure(2, &[1, 2], &["COLORFUL", "P15 23"]);
        let mut table = bios;
        table.extend_from_slice(&system);
        table.extend_from_slice(&board);
        let mut raw = vec![1, 2, 3, 0]; // Used20, Major, Minor, DmiRevision
        raw.extend_from_slice(&(table.len() as u32).to_le_bytes());
        raw.extend_from_slice(&table);
        raw
    }

    #[test]
    fn parses_real_evol_p15_smbios() {
        let info = parse_smbios_raw_table(&synthetic_table()).unwrap();
        assert_eq!(info.bios_vendor, "INSYDE Corp.");
        assert_eq!(info.system_product, "P15 23");
        assert_eq!(info.baseboard_product, "P15 23");
    }

    #[test]
    fn rejects_short_header() {
        assert!(parse_smbios_raw_table(&[0, 1, 2]).is_err());
    }

    #[test]
    fn rejects_length_overflow() {
        let mut raw = vec![1, 2, 3, 0];
        raw.extend_from_slice(&9999u32.to_le_bytes());
        raw.extend_from_slice(&[0u8; 10]);
        assert!(parse_smbios_raw_table(&raw).is_err());
    }

    #[test]
    fn empty_string_area_yields_empty_fields() {
        let t = structure(1, &[0, 0], &[]);
        let mut raw = vec![1, 2, 3, 0];
        raw.extend_from_slice(&(t.len() as u32).to_le_bytes());
        raw.extend_from_slice(&t);
        let info = parse_smbios_raw_table(&raw).unwrap();
        assert_eq!(info.system_product, "");
    }
}