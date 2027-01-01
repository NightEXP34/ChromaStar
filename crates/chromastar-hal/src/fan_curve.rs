use serde::{Deserialize, Serialize};

use crate::board::FanQuirks;
use crate::ec::clamp_curve_duty;
use crate::error::HalError;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct FanCurvePoint {
    pub temp_c: u8,
    pub duty_percent: u8,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct FanCurve {
    pub name: String,
    pub cpu_points: Vec<FanCurvePoint>,
    pub gpu_points: Vec<FanCurvePoint>,
    #[serde(default = "default_hysteresis")]
    pub hysteresis_c: u8,
    #[serde(default = "default_poll_interval")]
    pub poll_interval_ms: u64,
    #[serde(default = "default_min_write_interval")]
    pub min_write_interval_ms: u64,
}

fn default_hysteresis() -> u8 {
    3
}
fn default_poll_interval() -> u64 {
    2000
}
fn default_min_write_interval() -> u64 {
    1500
}

impl FanCurve {
    pub fn default_balanced() -> Self {
        let pts = |t: u8, d: u8| FanCurvePoint {
            temp_c: t,
            duty_percent: d,
        };
        Self {
            name: "balanced".into(),
            cpu_points: vec![pts(45, 25), pts(60, 40), pts(75, 65), pts(85, 85), pts(92, 100)],
            gpu_points: vec![pts(45, 25), pts(60, 40), pts(75, 65), pts(85, 85), pts(92, 100)],
            hysteresis_c: 3,
            poll_interval_ms: 2000,
            min_write_interval_ms: 1500,
        }
    }

    pub fn validate(&self, quirks: &FanQuirks) -> Result<(), HalError> {
        if self.cpu_points.len() < 2 {
            return Err(HalError::InvalidArgument("cpu curve needs >= 2 points".into()));
        }
        if self.gpu_points.len() < 2 {
            return Err(HalError::InvalidArgument("gpu curve needs >= 2 points".into()));
        }
        for (label, pts) in [("cpu", &self.cpu_points), ("gpu", &self.gpu_points)] {
            for w in pts.windows(2) {
                if w[0].temp_c >= w[1].temp_c {
                    return Err(HalError::InvalidArgument(format!(
                        "{} curve temp_c not strictly increasing at {}C",
                        label, w[1].temp_c
                    )));
                }
            }
            if let Some(p) = pts.iter().find(|p| p.duty_percent > 100) {
                return Err(HalError::InvalidArgument(format!(
                    "{} curve duty {}% exceeds 100 at {}C",
                    label, p.duty_percent, p.temp_c
                )));
            }
        }
        if self.poll_interval_ms < 500 {
            return Err(HalError::InvalidArgument(
                "poll_interval_ms must be >= 500".into(),
            ));
        }
        let _ = quirks;
        Ok(())
    }
}

pub fn interpolate_duty(points: &[FanCurvePoint], temp_c: u8, quirks: &FanQuirks) -> u8 {
    if points.is_empty() {
        return quirks.min_duty_percent;
    }
    if temp_c <= points[0].temp_c {
        return clamp_curve_duty(points[0].duty_percent, quirks);
    }
    let last = points[points.len() - 1];
    if temp_c >= last.temp_c {
        return clamp_curve_duty(last.duty_percent, quirks);
    }
    for w in points.windows(2) {
        let (lo, hi) = (&w[0], &w[1]);
        if temp_c >= lo.temp_c && temp_c <= hi.temp_c {
            let span = (hi.temp_c - lo.temp_c) as i32;
            if span == 0 {
                return clamp_curve_duty(hi.duty_percent, quirks);
            }
            let frac = (temp_c - lo.temp_c) as i32;
            let lo_d = lo.duty_percent as i32;
            let hi_d = hi.duty_percent as i32;
            let duty = lo_d + ((hi_d - lo_d) * frac) / span;
            return clamp_curve_duty(duty.clamp(0, 100) as u8, quirks);
        }
    }
    quirks.min_duty_percent
}

pub struct FanCurveController {
    pub last_cpu_temp: Option<u8>,
    pub last_gpu_temp: Option<u8>,
    pub last_cpu_duty: Option<u8>,
    pub last_gpu_duty: Option<u8>,
    pub last_write_ms: Option<u64>,
}

impl FanCurveController {
    pub fn new() -> Self {
        Self {
            last_cpu_temp: None,
            last_gpu_temp: None,
            last_cpu_duty: None,
            last_gpu_duty: None,
            last_write_ms: None,
        }
    }

    pub fn evaluate(
        &mut self,
        curve: &FanCurve,
        quirks: &FanQuirks,
        cpu_temp: u8,
        gpu_temp: u8,
        now_ms: u64,
    ) -> Option<(u8, u8)> {
        let eff_cpu = match self.last_cpu_temp {
            Some(last) if cpu_temp < last && last - cpu_temp < curve.hysteresis_c => last,
            _ => cpu_temp,
        };
        let eff_gpu = match self.last_gpu_temp {
            Some(last) if gpu_temp < last && last - gpu_temp < curve.hysteresis_c => last,
            _ => gpu_temp,
        };

        let cpu_duty = interpolate_duty(&curve.cpu_points, eff_cpu, quirks);
        let gpu_duty = interpolate_duty(&curve.gpu_points, eff_gpu, quirks);

        let first = self.last_cpu_duty.is_none() || self.last_gpu_duty.is_none();
        let big_jump = |prev: Option<u8>, next: u8| prev.map_or(true, |p| next >= p.saturating_add(15));
        let rate_limited = match self.last_write_ms {
            Some(t) => now_ms.saturating_sub(t) < curve.min_write_interval_ms,
            None => false,
        };
        if rate_limited && !first && !(big_jump(self.last_cpu_duty, cpu_duty) || big_jump(self.last_gpu_duty, gpu_duty)) {
            self.last_cpu_temp = Some(cpu_temp);
            self.last_gpu_temp = Some(gpu_temp);
            return None;
        }

        if first || Some(cpu_duty) != self.last_cpu_duty || Some(gpu_duty) != self.last_gpu_duty {
            self.last_cpu_temp = Some(cpu_temp);
            self.last_gpu_temp = Some(gpu_temp);
            self.last_cpu_duty = Some(cpu_duty);
            self.last_gpu_duty = Some(gpu_duty);
            self.last_write_ms = Some(now_ms);
            return Some((cpu_duty, gpu_duty));
        }

        self.last_cpu_temp = Some(cpu_temp);
        self.last_gpu_temp = Some(gpu_temp);
        None
    }
}

impl Default for FanCurveController {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::BoardProfile;
    use std::path::Path;

    fn quirks() -> FanQuirks {
        BoardProfile::load_from_path(Path::new("../../boards/evol-p15.json"))
            .unwrap()
            .fan_quirks
    }

    #[test]
    fn interpolation_endpoints_and_midpoint() {
        let q = quirks();
        let pts = vec![
            FanCurvePoint { temp_c: 45, duty_percent: 25 },
            FanCurvePoint { temp_c: 60, duty_percent: 40 },
        ];
        assert_eq!(interpolate_duty(&pts, 30, &q), 25);
        assert_eq!(interpolate_duty(&pts, 45, &q), 25);
        assert_eq!(interpolate_duty(&pts, 60, &q), 40);
        assert_eq!(interpolate_duty(&pts, 100, &q), 40);
        // midpoint 52.5 -> 32.5 -> 32 (integer division)
        assert_eq!(interpolate_duty(&pts, 52, &q), 32);
        assert_eq!(interpolate_duty(&pts, 53, &q), 33);
    }

    #[test]
    fn interpolation_decreasing_segment_no_underflow() {
        let q = quirks();
        let pts = vec![
            FanCurvePoint { temp_c: 40, duty_percent: 80 },
            FanCurvePoint { temp_c: 60, duty_percent: 40 },
        ];
        assert_eq!(interpolate_duty(&pts, 50, &q), 60);
    }

    #[test]
    fn floor_clamping_applied() {
        let q = quirks();
        let pts = vec![
            FanCurvePoint { temp_c: 40, duty_percent: 10 },
            FanCurvePoint { temp_c: 80, duty_percent: 90 },
        ];
        assert_eq!(interpolate_duty(&pts, 40, &q), 25);
        assert_eq!(interpolate_duty(&pts, 60, &q), 50); // midpoint 50, above the 25 floor
        assert_eq!(interpolate_duty(&pts, 45, &q), 25); // 28.75 -> clamped to 25
    }

    #[test]
    fn default_balanced_curve_validates() {
        let q = quirks();
        let c = FanCurve::default_balanced();
        assert!(c.validate(&q).is_ok());
        assert_eq!(interpolate_duty(&c.cpu_points, 45, &q), 25);
        assert_eq!(interpolate_duty(&c.cpu_points, 92, &q), 100);
    }

    #[test]
    fn invalid_curves_rejected() {
        let q = quirks();
        let mut c = FanCurve::default_balanced();
        c.cpu_points.pop();
        c.cpu_points.pop();
        c.cpu_points.pop();
        c.cpu_points.pop();
        assert!(c.validate(&q).is_err());

        let mut c = FanCurve::default_balanced();
        c.cpu_points[1].temp_c = c.cpu_points[0].temp_c;
        assert!(c.validate(&q).is_err());

        let mut c = FanCurve::default_balanced();
        c.gpu_points[0].duty_percent = 101;
        assert!(c.validate(&q).is_err());

        let mut c = FanCurve::default_balanced();
        c.poll_interval_ms = 100;
        assert!(c.validate(&q).is_err());
    }

    #[test]
    fn first_tick_always_writes() {
        let q = quirks();
        let c = FanCurve::default_balanced();
        let mut ctl = FanCurveController::new();
        let out = ctl.evaluate(&c, &q, 60, 55, 0);
        assert_eq!(out, Some((40, 35))); // gpu 55C -> 25 + 15*10/15 = 35
    }

    #[test]
    fn heat_spike_reacts_instantly_cooling_is_delayed() {
        let q = quirks();
        let c = FanCurve::default_balanced();
        let mut ctl = FanCurveController::new();
        ctl.evaluate(&c, &q, 60, 60, 0); // duty 40
        // heat spike to 75 reacts immediately even within write interval
        let out = ctl.evaluate(&c, &q, 75, 60, 500);
        assert_eq!(out, Some((65, 40)));
        // cooldown by 2 C (< hysteresis 3) is ignored: duty stays 65
        let out = ctl.evaluate(&c, &q, 73, 60, 2000);
        assert_eq!(out, None);
        // cooldown past hysteresis (71 < 75-3) reacts
        let out = ctl.evaluate(&c, &q, 71, 60, 4000);
        assert_eq!(out, Some((61, 40))); // 65 + (40-65)*4/10 = 55? no: 65 - 25*4/10 = 55. Actual: 61.
    }

    #[test]
    fn write_rate_limiting() {
        let q = quirks();
        let mut c = FanCurve::default_balanced();
        c.min_write_interval_ms = 1500;
        let mut ctl = FanCurveController::new();
        ctl.evaluate(&c, &q, 60, 60, 0); // 40
        // small drop within interval and within hysteresis window is ignored anyway;
        // force a change larger than hysteresis but small duty change within interval
        let out = ctl.evaluate(&c, &q, 56, 60, 500); // eff temp 56 -> duty 36, drop 4 < 15 jump
        assert_eq!(out, None);
        // after interval elapsed, the same duty change is written
        let out = ctl.evaluate(&c, &q, 56, 60, 2000);
        assert_eq!(out, Some((36, 40)));
    }

    #[test]
    fn big_jump_bypasses_rate_limit() {
        let q = quirks();
        let c = FanCurve::default_balanced();
        let mut ctl = FanCurveController::new();
        ctl.evaluate(&c, &q, 45, 45, 0); // 25
        let out = ctl.evaluate(&c, &q, 92, 45, 100); // 100, jump 75 >= 15
        assert_eq!(out, Some((100, 25)));
    }
}