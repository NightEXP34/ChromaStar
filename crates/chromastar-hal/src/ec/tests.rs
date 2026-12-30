#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::board::{BoardGateStatus, BoardProfile};
    use crate::ec::{
        clamp_curve_duty, parse_telemetry_package, sanitize_manual_duty, validate_and_patch_mux_nvram,
        ClevoEc, FanMode, MuxMode, PowerProfile, RgbEffect,
    };
    use crate::error::HalError;
    use crate::protocol::AcpiArg;
    use crate::transport::{AcpiBridgeTransport, MockTransport};

    fn profile() -> BoardProfile {
        BoardProfile::load_from_path(Path::new("../../boards/evol-p15.json")).unwrap()
    }

    fn verified_ec() -> (ClevoEc<MockTransport>, BoardProfile) {
        let p = profile();
        let ec = ClevoEc::new(MockTransport::new(), p.clone(), BoardGateStatus::Verified);
        (ec, p)
    }

    fn gated_ec() -> ClevoEc<MockTransport> {
        let p = profile();
        ClevoEc::new(MockTransport::new(), p, BoardGateStatus::ReadOnlyGated)
    }

    fn telemetry_buf() -> Vec<u8> {
        let mut buf = vec![0u8; 256];
        buf[2] = 0x03;
        buf[3] = 0x82; // raw tach 898 -> CPU 2401 RPM
        buf[0x10] = 89; // 35%
        buf[0x12] = 52;
        buf[4] = 0x04;
        buf[5] = 0x03; // raw tach 1027 -> GPU1 2100 RPM
        buf[0x13] = 76; // 30%
        buf[0x15] = 46;
        buf[6] = 0x04;
        buf[7] = 0x38; // raw tach 1080 -> GPU2 1996 RPM
        buf[0x16] = 71; // 28%
        buf[0x18] = 44;
        buf[0x24] = 0x07;
        buf[0x25] = 0x0C; // raw tach 1804 -> Sys 1195 RPM
        buf[0x26] = 51; // 20%
        buf[0x28] = 40;
        buf
    }

    #[test]
    fn telemetry_parsing() {
        let p = profile();
        let snap = parse_telemetry_package(&telemetry_buf(), &p.fan_quirks, None).unwrap();
        assert_eq!(snap.cpu.rpm, 2401);
        assert_eq!(snap.cpu.duty_percent, 35);
        assert_eq!(snap.cpu.temp_c, 52);
        assert_eq!(snap.gpu1.rpm, 2100);
        assert_eq!(snap.gpu1.duty_percent, 30);
        assert_eq!(snap.gpu1.temp_c, 46);
        assert_eq!(snap.gpu2.rpm, 1997);
        assert_eq!(snap.gpu2.duty_percent, 28);
        assert_eq!(snap.sys.rpm, 1195);
        assert_eq!(snap.sys.duty_percent, 20);
        assert_eq!(snap.sys.temp_c, 40);
        assert!(!snap.cpu_temp_filtered);
    }

    #[test]
    fn telemetry_resume_glitch_fallback() {
        let p = profile();
        let mut buf = telemetry_buf();
        buf[0x12] = 1; // resume glitch value
        let snap = parse_telemetry_package(&buf, &p.fan_quirks, Some(61)).unwrap();
        assert_eq!(snap.cpu.temp_c, 61);
        assert!(snap.cpu_temp_filtered);
        let snap = parse_telemetry_package(&buf, &p.fan_quirks, None).unwrap();
        assert_eq!(snap.cpu.temp_c, 0);
        assert!(snap.cpu_temp_filtered);
    }

    #[test]
    fn telemetry_short_buffer_errors() {
        let p = profile();
        assert!(parse_telemetry_package(&[0u8; 10], &p.fan_quirks, None).is_err());
    }

    #[test]
    fn duty_clamping() {
        let p = profile();
        let q = &p.fan_quirks;
        assert_eq!(clamp_curve_duty(10, q), 25);
        assert_eq!(clamp_curve_duty(25, q), 25);
        assert_eq!(clamp_curve_duty(80, q), 80);
        assert_eq!(clamp_curve_duty(150, q), 100);
        assert_eq!(sanitize_manual_duty(13, q), 25);
        assert_eq!(sanitize_manual_duty(24, q), 25);
        assert_eq!(sanitize_manual_duty(12, q), 12);
        assert_eq!(sanitize_manual_duty(200, q), 100);
    }

    #[test]
    fn power_profile_forces_auto_when_no_curve() {
        let (mut ec, _) = verified_ec();
        ec.set_power_profile(PowerProfile::Performance).unwrap();
        ec.set_power_profile(PowerProfile::Balanced).unwrap();
        let calls = ec.transport.recorded_calls();
        // 0x79 sub 0x19 for profile, then 0x79 sub 0x01 auto for each
        assert_eq!(calls[0], (0x79, vec![2, 0, 0, 0x19]));
        assert_eq!(calls[1], (0x79, vec![0, 0, 0, 0x01]));
        assert_eq!(calls[2], (0x79, vec![3, 0, 0, 0x19]));
        assert_eq!(calls[3], (0x79, vec![0, 0, 0, 0x01]));
        assert_eq!(ec.last_power_profile(), Some(PowerProfile::Balanced));
    }

    #[test]
    fn power_profile_does_not_force_with_curve_active() {
        let (mut ec, _) = verified_ec();
        ec.fan_curve_active = true;
        ec.set_power_profile(PowerProfile::Performance).unwrap();
        let calls = ec.transport.recorded_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0], (0x79, vec![2, 0, 0, 0x19]));
    }

    #[test]
    fn power_profile_does_not_force_with_override() {
        let (mut ec, _) = verified_ec();
        ec.fan_override = true;
        ec.set_power_profile(PowerProfile::Balanced).unwrap();
        assert_eq!(ec.transport.recorded_calls().len(), 1);
    }

    #[test]
    fn thermal_handoff_and_hysteresis() {
        let (mut ec, _) = verified_ec();
        assert!(!ec.evaluate_thermal_safety(95).unwrap()); // not strictly > 95
        assert!(ec.evaluate_thermal_safety(96).unwrap());
        let calls = ec.transport.recorded_calls();
        assert_eq!(calls[0], (0x79, vec![0, 0, 0, 0x01]));
        // stays in handoff at 92 C (not < 90)
        assert!(!ec.evaluate_thermal_safety(92).unwrap());
        assert!(ec.fan_curve_state().thermal_handoff_active);
        // resumes below 90
        assert!(!ec.evaluate_thermal_safety(89).unwrap());
        assert!(!ec.fan_curve_state().thermal_handoff_active);
    }

    #[test]
    fn three_io_failures_force_auto() {
        let (mut ec, _) = verified_ec();
        ec.transport.fail_next_calls = 3;
        assert!(ec.read_telemetry(None).is_err());
        assert!(!ec.record_io_failure().unwrap());
        assert!(ec.read_telemetry(None).is_err());
        assert!(!ec.record_io_failure().unwrap());
        assert!(ec.read_telemetry(None).is_err());
        assert!(ec.record_io_failure().unwrap());
        let calls = ec.transport.recorded_calls();
        assert_eq!(calls[3], (0x79, vec![0, 0, 0, 0x01]));
        assert!(ec.fan_curve_state().thermal_handoff_active);
    }

    #[test]
    fn drop_recovers_fan_auto_when_curve_active() {
        let mut ec = verified_ec().0;
        ec.fan_curve_active = true;
        drop(ec);
        // transport is gone with the struct; verify via a shared recorder instead
    }

    #[test]
    fn drop_recovery_observable() {
        use std::sync::{Arc, Mutex};
        struct RecordingTransport(Arc<Mutex<Vec<(u32, Vec<u8>)>>>);
        impl AcpiBridgeTransport for RecordingTransport {
            fn dsm_call(&mut self, command: u32, payload: &[u8]) -> Result<Vec<AcpiArg>, HalError> {
                self.0.lock().unwrap().push((command, payload.to_vec()));
                Ok(Vec::new())
            }
            fn read_app_settings(&mut self, _p: u16, _o: u16, _l: usize) -> Result<Vec<u8>, HalError> {
                Ok(Vec::new())
            }
            fn write_app_settings(&mut self, _p: u16, _o: u16, _d: &[u8]) -> Result<(), HalError> {
                Ok(())
            }
        }
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut ec = ClevoEc::new(RecordingTransport(log.clone()), profile(), BoardGateStatus::Verified);
        ec.fan_curve_active = true;
        drop(ec);
        let calls = log.lock().unwrap();
        assert_eq!(calls.as_slice(), &[(0x79, vec![0u8, 0, 0, 0x01])]);
    }

    #[test]
    fn gating_blocks_writes_allows_reads() {
        let mut ec = gated_ec();
        assert!(ec.set_power_profile(PowerProfile::Silent).is_err());
        assert!(ec.set_fan_mode(FanMode::Max).is_err());
        assert!(ec.set_flexi_charger(true, 50, 80).is_err());
        assert!(ec.set_rgb_brightness(128).is_err());
        assert!(ec.set_gpu_mux_dchu(MuxMode::MsHybrid).is_err());
        let snap = ec.read_telemetry(None).unwrap();
        assert_eq!(snap.cpu.rpm, 2401);
    }

    #[test]
    fn read_telemetry_via_mock_default() {
        let mut ec = verified_ec().0;
        let snap = ec.read_telemetry(None).unwrap();
        assert_eq!(snap.cpu.rpm, 2401);
        assert_eq!(snap.cpu.duty_percent, 35);
        assert_eq!(snap.cpu.temp_c, 52);
        assert_eq!(snap.gpu1.rpm, 2100);
        assert_eq!(snap.gpu1.duty_percent, 30);
        assert_eq!(snap.gpu1.temp_c, 46);
    }

    #[test]
    fn flexi_charger_payload_and_validation() {
        let (mut ec, _) = verified_ec();
        ec.set_flexi_charger(true, 50, 80).unwrap();
        let calls = ec.transport.recorded_calls();
        assert_eq!(calls[0].0, 0x04);
        assert_eq!(calls[0].1.len(), 256);
        assert_eq!(&calls[0].1[0..4], &[0x1F, 1, 50, 80]);
        assert!(ec.set_flexi_charger(true, 80, 80).is_err());
        assert!(ec.set_flexi_charger(true, 50, 101).is_err());
    }

    #[test]
    fn keyboard_settings_dchu_and_appsettings() {
        let (mut ec, _) = verified_ec();
        ec.set_keyboard_settings(true, false, true).unwrap();
        let calls = ec.transport.recorded_calls();
        assert_eq!(calls[0].0, 0x04);
        assert_eq!(&calls[0].1[0..4], &[0x19, 1, 1, 1]);
        let stored = &ec.transport.app_settings[(1 << 8) + 0x24..(1 << 8) + 0x27];
        assert_eq!(stored, &[1, 1, 1]);
    }

    #[test]
    fn rgb_brightness_and_effects() {
        let (mut ec, _) = verified_ec();
        ec.set_rgb_brightness(0x40).unwrap();
        ec.set_rgb_effect(RgbEffect::Wave).unwrap();
        ec.set_rgb_effect(RgbEffect::Cycle).unwrap();
        let calls = ec.transport.recorded_calls();
        assert_eq!(calls[0], (0x67, 0xF400_0040u32.to_le_bytes().to_vec()));
        assert_eq!(calls[1], (0x67, 0xB000_0000u32.to_le_bytes().to_vec()));
        assert_eq!(calls[2], (0x67, 0x3301_0000u32.to_le_bytes().to_vec()));
    }

    #[test]
    fn mux_dchu_payload() {
        let (mut ec, _) = verified_ec();
        ec.set_gpu_mux_dchu(MuxMode::DgpuOnly).unwrap();
        let calls = ec.transport.recorded_calls();
        assert_eq!(calls[0].0, 0x04);
        assert_eq!(&calls[0].1[0..2], &[0x16, 2]);
    }

    #[test]
    fn mux_nvram_validation() {
        let p = profile();
        let spec = &p.mux_nvram;
        let mut setup = vec![0u8; spec.expected_size as usize];
        setup[spec.offset as usize] = spec.mshybrid_value;
        let patched = validate_and_patch_mux_nvram(&setup, MuxMode::MsHybrid, 10, spec).unwrap();
        assert_eq!(patched[spec.offset as usize], 3);
        assert_eq!(patched.len(), 1204);
        assert!(matches!(
            validate_and_patch_mux_nvram(&setup, MuxMode::DgpuOnly, 9, spec),
            Err(HalError::BatteryTooLow(9, 10))
        ));
        assert!(matches!(
            validate_and_patch_mux_nvram(&vec![0u8; 1203], MuxMode::DgpuOnly, 50, spec),
            Err(HalError::NvramValidation(_))
        ));
        // Unverified offset content (e.g. 0x00) must be rejected.
        let mut bad = vec![0u8; spec.expected_size as usize];
        bad[spec.offset as usize] = 0x00;
        assert!(matches!(
            validate_and_patch_mux_nvram(&bad, MuxMode::MsHybrid, 50, spec),
            Err(HalError::NvramValidation(_))
        ));
    }

    #[test]
    fn parses_real_evol_p15_0x0c_snapshot() {
        let p = profile();
        let mut buf = vec![0u8; 256];
        buf[..32].copy_from_slice(&[
            0x00, 0x00, 0x01, 0xF5, 0x02, 0x02, 0x00, 0x00, 0xA3, 0x3D, 0x2C, 0x02, 0x01, 0x00,
            0x00, 0x00, 0x8B, 0x35, 0x56, 0x8B, 0x3C, 0x43, 0x00, 0x3C, 0x00, 0x01, 0x00, 0x00,
            0x00, 0x00, 0x03, 0x00,
        ]);
        let snap = parse_telemetry_package(&buf, &p.fan_quirks, None).unwrap();
        assert_eq!(snap.cpu.rpm, 4304);
        assert_eq!(snap.cpu.duty_percent, 55);
        assert_eq!(snap.cpu.temp_c, 86);
        assert_eq!(snap.gpu1.rpm, 4195);
        assert_eq!(snap.gpu1.duty_percent, 55);
        assert_eq!(snap.gpu1.temp_c, 67);
        assert_eq!(snap.gpu2.rpm, 0);
        assert_eq!(snap.gpu2.duty_percent, 0);
        assert_eq!(snap.gpu2.temp_c, 0);
        assert_eq!(snap.sys.rpm, 0);
        assert_eq!(snap.sys.duty_percent, 0);
        assert_eq!(snap.sys.temp_c, 0);
    }

    #[test]
    fn set_rgb_color_payload() {
        let (mut ec, _) = verified_ec();
        ec.set_rgb_color(0x12, 0x34, 0x56).unwrap();
        let calls = ec.transport.recorded_calls();
        assert_eq!(calls[0], (0x67, 0xF056_1234u32.to_le_bytes().to_vec()));
    }

    #[test]
    fn set_kb_sleep_timer_payload() {
        let (mut ec, _) = verified_ec();
        ec.set_kb_sleep_timer(30).unwrap();
        ec.set_kb_sleep_timer(0).unwrap();
        let calls = ec.transport.recorded_calls();
        assert_eq!(calls[0], (0x79, 0x1800_1E00u32.to_le_bytes().to_vec()));
        assert_eq!(calls[1], (0x79, 0x1800_0000u32.to_le_bytes().to_vec()));
    }

    #[test]
    fn set_white_kb_brightness_payload() {
        let (mut ec, _) = verified_ec();
        ec.set_white_kb_brightness(0x80).unwrap();
        let calls = ec.transport.recorded_calls();
        assert_eq!(calls[0], (0x27, 0x80u32.to_le_bytes().to_vec()));
    }

    #[test]
    fn set_anti_dust_payload() {
        let (mut ec, _) = verified_ec();
        ec.set_anti_dust(true).unwrap();
        ec.set_anti_dust(false).unwrap();
        let calls = ec.transport.recorded_calls();
        assert_eq!(calls[0], (0x79, vec![1, 0, 0, 0x29]));
        assert_eq!(calls[1], (0x79, vec![0, 0, 0, 0x29]));
    }

    #[test]
    fn new_setters_gated_when_unverified() {
        let mut ec = gated_ec();
        assert!(ec.set_rgb_color(1, 2, 3).is_err());
        assert!(ec.set_kb_sleep_timer(10).is_err());
        assert!(ec.set_white_kb_brightness(50).is_err());
        assert!(ec.set_anti_dust(true).is_err());
    }

    #[test]
    fn power_profile_from_str() {
        assert_eq!("silent".parse::<PowerProfile>().unwrap(), PowerProfile::Silent);
        assert_eq!("Performance".parse::<PowerProfile>().unwrap(), PowerProfile::Performance);
        assert!("turbo".parse::<PowerProfile>().is_err());
    }
}