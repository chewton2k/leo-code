use std::ffi::CString;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Load {
    pub cpu_percent: f64,
    pub memory: (u64, u64),
    pub disk: (u64, u64),
}

pub fn name() -> String {
    let mut buffer = [0 as libc::c_char; 256];
    if unsafe { libc::gethostname(buffer.as_mut_ptr(), buffer.len() - 1) } != 0 {
        return "This Mac".into();
    }
    let host = unsafe { std::ffi::CStr::from_ptr(buffer.as_ptr()) }.to_string_lossy().into_owned();
    host.trim_end_matches(".local").to_string()
}

pub fn load(dir: &str) -> Load {
    Load { cpu_percent: cpu_percent(), memory: memory(), disk: disk(dir) }
}

fn cpu_percent() -> f64 {
    let mut averages = [0f64; 3];
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    if unsafe { libc::getloadavg(averages.as_mut_ptr(), 3) } < 1 {
        return 0.0;
    }
    (averages[0] / cores as f64 * 100.0).min(100.0)
}

fn disk(dir: &str) -> (u64, u64) {
    let Ok(path) = CString::new(dir) else { return (0, 0) };
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return (0, 0);
    }
    let block = stat.f_frsize as u64;
    let total = stat.f_blocks as u64 * block;
    (total.saturating_sub(stat.f_bavail as u64 * block), total)
}

#[cfg(target_os = "macos")]
#[allow(deprecated)]
fn memory() -> (u64, u64) {
    let mut total = 0u64;
    let mut size = std::mem::size_of::<u64>();
    let read = unsafe { libc::sysctlbyname(c"hw.memsize".as_ptr(), (&raw mut total).cast(), &mut size, std::ptr::null_mut(), 0) };
    let mut stats: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    let mut count = (std::mem::size_of::<libc::vm_statistics64>() / std::mem::size_of::<libc::integer_t>()) as libc::mach_msg_type_number_t;
    let got = unsafe { libc::host_statistics64(libc::mach_host_self(), libc::HOST_VM_INFO64, (&raw mut stats).cast(), &mut count) };
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(0) as u64;
    if read != 0 || got != 0 {
        return (0, total);
    }
    let pages = u64::from(stats.active_count) + u64::from(stats.wire_count) + u64::from(stats.compressor_page_count);
    ((pages * page).min(total), total)
}

#[cfg(not(target_os = "macos"))]
fn memory() -> (u64, u64) {
    (0, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_load_of_this_machine_is_plausible() {
        let load = load(std::env::temp_dir().to_str().unwrap());
        assert!((0.0..=100.0).contains(&load.cpu_percent));
        assert!(load.disk.1 > 0 && load.disk.0 <= load.disk.1);
        assert!(load.memory.0 <= load.memory.1);
        if cfg!(target_os = "macos") {
            assert!(load.memory.0 > 0);
        }
        assert!(!name().is_empty());
    }
}
