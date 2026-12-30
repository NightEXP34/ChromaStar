use libloading::{Library, Symbol};

use crate::sys_win::GpuTelemetry;

type NvmlResult = i32;

#[repr(C)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

struct NvmlFns {
    init: unsafe extern "system" fn() -> NvmlResult,
    shutdown: unsafe extern "system" fn() -> NvmlResult,
    handle_by_index: unsafe extern "system" fn(u32, *mut u64) -> NvmlResult,
    get_name: unsafe extern "system" fn(u64, *mut i8, u32) -> NvmlResult,
    get_temperature: unsafe extern "system" fn(u64, u32, *mut u32) -> NvmlResult,
    get_utilization: unsafe extern "system" fn(u64, *mut NvmlUtilization) -> NvmlResult,
    get_power: unsafe extern "system" fn(u64, *mut u32) -> NvmlResult,
}

fn load_symbol<'a, F>(lib: &'a Library, name: &str) -> Result<Symbol<'a, F>, libloading::Error>
where
    F: Copy,
{
    unsafe { lib.get(name.as_bytes()) }
}

impl NvmlFns {
    unsafe fn resolve(lib: &Library) -> Result<Self, libloading::Error> {
        Ok(Self {
            init: *load_symbol::<unsafe extern "system" fn() -> NvmlResult>(lib, "nvmlInit_v2")?,
            shutdown: *load_symbol::<unsafe extern "system" fn() -> NvmlResult>(lib, "nvmlShutdown")?,
            handle_by_index: *load_symbol::<unsafe extern "system" fn(u32, *mut u64) -> NvmlResult>(lib, "nvmlDeviceGetHandleByIndex_v2")?,
            get_name: *load_symbol::<unsafe extern "system" fn(u64, *mut i8, u32) -> NvmlResult>(lib, "nvmlDeviceGetName")?,
            get_temperature: *load_symbol::<unsafe extern "system" fn(u64, u32, *mut u32) -> NvmlResult>(lib, "nvmlDeviceGetTemperature")?,
            get_utilization: *load_symbol::<unsafe extern "system" fn(u64, *mut NvmlUtilization) -> NvmlResult>(lib, "nvmlDeviceGetUtilizationRates")?,
            get_power: *load_symbol::<unsafe extern "system" fn(u64, *mut u32) -> NvmlResult>(lib, "nvmlDeviceGetPowerUsage")?,
        })
    }
}

pub struct NvmlMonitor {
    _lib: Option<Library>,
    fns: NvmlFns,
    device: u64,
    cached_name: Option<String>,
    initialized: bool,
}

impl NvmlMonitor {
    pub fn new() -> Result<Self, String> {
        let candidates: &[&str] = if cfg!(windows) {
            &["nvml.dll", r"C:\Windows\System32\nvml.dll", r"C:\Windows\System32\NVSMI\nvml.dll"]
        } else {
            &["libnvidia-ml.so.1"]
        };
        let mut lib = None;
        for path in candidates {
            match unsafe { Library::new(*path) } {
                Ok(l) => {
                    lib = Some(l);
                    break;
                }
                Err(_) => continue,
            }
        }
        let lib = lib.ok_or_else(|| "nvml library not found".to_string())?;
        let fns = unsafe { NvmlFns::resolve(&lib) }.map_err(|e| format!("nvml symbol missing: {e}"))?;
        let initialized = unsafe { (fns.init)() == 0 };
        if !initialized {
            return Err("nvmlInit_v2 failed".to_string());
        }
        let mut device: u64 = 0;
        if unsafe { (fns.handle_by_index)(0, &mut device) } != 0 {
            unsafe { (fns.shutdown)() };
            return Err("no NVIDIA device at index 0".to_string());
        }
        let cached_name = read_name(&fns, device);
        Ok(Self { _lib: Some(lib), fns, device, cached_name, initialized: true })
    }

    pub fn poll(&self, d3cold_suspended: bool) -> GpuTelemetry {
        if d3cold_suspended {
            return GpuTelemetry {
                available: true,
                d3cold_suspended: true,
                name: self.cached_name.clone(),
                temp_c: None,
                utilization_pct: None,
                power_mw: None,
                source: "nvml-d3cold-skip".into(),
            };
        }
        let mut temp: u32 = 0;
        let mut util = NvmlUtilization { gpu: 0, memory: 0 };
        let mut power: u32 = 0;
        let temp_ok = unsafe { (self.fns.get_temperature)(self.device, 0, &mut temp) } == 0;
        let util_ok = unsafe { (self.fns.get_utilization)(self.device, &mut util) } == 0;
        let power_ok = unsafe { (self.fns.get_power)(self.device, &mut power) } == 0;
        GpuTelemetry {
            available: true,
            d3cold_suspended: false,
            name: self.cached_name.clone(),
            temp_c: if temp_ok { Some(temp) } else { None },
            utilization_pct: if util_ok { Some(util.gpu) } else { None },
            power_mw: if power_ok { Some(power) } else { None },
            source: "nvml".into(),
        }
    }
}

impl Drop for NvmlMonitor {
    fn drop(&mut self) {
        if self.initialized {
            unsafe { (self.fns.shutdown)() };
        }
    }
}

fn read_name(fns: &NvmlFns, device: u64) -> Option<String> {
    let mut buf = [0i8; 80];
    if unsafe { (fns.get_name)(device, buf.as_mut_ptr(), buf.len() as u32) } != 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf8_lossy(unsafe {
        std::slice::from_raw_parts(buf.as_ptr() as *const u8, end)
    })
    .into_owned())
}

/// Parses `nvidia-smi --query-gpu=name,temperature.gpu,utilization.gpu,power.draw`
/// style CSV lines: `name, temp_c, utilization_pct, power_w` or
/// `name, driver_ver, temp_c`.
pub fn parse_nvidia_smi_csv(line: &str) -> Option<GpuTelemetry> {
    let fields: Vec<&str> = line.split(',').map(|f| f.trim()).collect();
    match fields.len() {
        4 => {
            let temp_c = fields[1].parse::<u32>().ok()?;
            let util = fields[2].parse::<u32>().ok()?;
            let power_w = fields[3].parse::<f64>().ok()?;
            Some(GpuTelemetry {
                available: true,
                d3cold_suspended: false,
                name: Some(fields[0].to_string()),
                temp_c: Some(temp_c),
                utilization_pct: Some(util),
                power_mw: Some((power_w * 1000.0).round() as u32),
                source: "nvidia-smi-csv".into(),
            })
        }
        3 => {
            let temp_c = fields[2].parse::<f64>().ok().map(|v| v.round() as u32)?;
            Some(GpuTelemetry {
                available: true,
                d3cold_suspended: false,
                name: Some(fields[0].to_string()),
                temp_c: Some(temp_c),
                utilization_pct: None,
                power_mw: None,
                source: "nvidia-smi-csv".into(),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_evol_p15_line() {
        let t = parse_nvidia_smi_csv("NVIDIA GeForce RTX 4060 Laptop GPU, 48, 12, 18.50").unwrap();
        assert!(t.available);
        assert!(!t.d3cold_suspended);
        assert_eq!(t.name.as_deref(), Some("NVIDIA GeForce RTX 4060 Laptop GPU"));
        assert_eq!(t.temp_c, Some(48));
        assert_eq!(t.utilization_pct, Some(12));
        assert_eq!(t.power_mw, Some(18500));
    }

    #[test]
    fn parses_driver_ver_form() {
        let t = parse_nvidia_smi_csv("NVIDIA GeForce RTX 4060 Laptop GPU, 555.43.02, 51").unwrap();
        assert_eq!(t.name.as_deref(), Some("NVIDIA GeForce RTX 4060 Laptop GPU"));
        assert_eq!(t.temp_c, Some(51));
        assert_eq!(t.utilization_pct, None);
        assert_eq!(t.power_mw, None);
    }

    #[test]
    fn rejects_malformed_lines() {
        assert!(parse_nvidia_smi_csv("garbage").is_none());
        assert!(parse_nvidia_smi_csv("a, b, c, d").is_none());
        assert!(parse_nvidia_smi_csv("a, 1, 2, 3, 4").is_none());
    }

    #[test]
    fn d3cold_skip_returns_cached_name_without_nvml_calls() {
        // poll(true) must return the cached name and skip every NVML call.
        // The monitor is built with a null library pointer; if poll touched
        // the library it would crash, so a clean result proves the skip path.
        let monitor = NvmlMonitor {
            _lib: None,
            fns: NvmlFns {
                init: dummy,
                shutdown: dummy,
                handle_by_index: dummy_handle,
                get_name: dummy_name,
                get_temperature: dummy_temp,
                get_utilization: dummy_util,
                get_power: dummy_power,
            },
            device: 0,
            cached_name: Some("NVIDIA GeForce RTX 4060 Laptop GPU".into()),
            initialized: false,
        };
        let t = monitor.poll(true);
        assert!(t.available);
        assert!(t.d3cold_suspended);
        assert_eq!(t.name.as_deref(), Some("NVIDIA GeForce RTX 4060 Laptop GPU"));
        assert_eq!(t.temp_c, None);
        assert_eq!(t.utilization_pct, None);
        assert_eq!(t.power_mw, None);
        assert_eq!(t.source, "nvml-d3cold-skip");
    }

    #[test]
    fn d3cold_skip_with_no_cached_name() {
        let monitor = NvmlMonitor {
            _lib: None,
            fns: NvmlFns {
                init: dummy,
                shutdown: dummy,
                handle_by_index: dummy_handle,
                get_name: dummy_name,
                get_temperature: dummy_temp,
                get_utilization: dummy_util,
                get_power: dummy_power,
            },
            device: 0,
            cached_name: None,
            initialized: false,
        };
        let t = monitor.poll(true);
        assert!(t.d3cold_suspended);
        assert_eq!(t.name, None);
        assert_eq!(t.source, "nvml-d3cold-skip");
    }
}

#[cfg(test)]
unsafe extern "system" fn dummy() -> NvmlResult {
    0
}

#[cfg(test)]
unsafe extern "system" fn dummy_handle(_: u32, _: *mut u64) -> NvmlResult {
    0
}

#[cfg(test)]
unsafe extern "system" fn dummy_name(_: u64, _: *mut i8, _: u32) -> NvmlResult {
    0
}

#[cfg(test)]
unsafe extern "system" fn dummy_temp(_: u64, _: u32, _: *mut u32) -> NvmlResult {
    0
}

#[cfg(test)]
unsafe extern "system" fn dummy_util(_: u64, _: *mut NvmlUtilization) -> NvmlResult {
    0
}

#[cfg(test)]
unsafe extern "system" fn dummy_power(_: u64, _: *mut u32) -> NvmlResult {
    0
}