use std::collections::VecDeque;
use std::ffi::CString;
use std::sync::Mutex;
use std::time::Duration;

pub const EVERY: Duration = Duration::from_secs(3);
const KEEP_SECONDS: i64 = 30 * 60;
static DISK: Mutex<String> = Mutex::new(String::new());
static HISTORY: Mutex<VecDeque<Sample>> = Mutex::new(VecDeque::new());
static LATEST: Mutex<Option<Load>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub at: i64,
    pub cpu: f32,
    pub memory: f32,
    pub disk: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Load {
    pub cpu_percent: f64,
    pub memory: (u64, u64),
    pub disk: (u64, u64),
}

pub fn share((used, total): (u64, u64)) -> f64 {
    if total == 0 { 0.0 } else { 100.0 * used as f64 / total as f64 }
}

fn keep(history: &mut VecDeque<Sample>, sample: Sample) {
    history.push_back(sample);
    while history.front().is_some_and(|first| first.at <= sample.at - KEEP_SECONDS) {
        history.pop_front();
    }
}

pub fn watch(dir: &str) {
    dir.clone_into(&mut DISK.lock().unwrap_or_else(|e| e.into_inner()));
}

pub fn record(dir: String) {
    watch(&dir);
    std::thread::spawn(move || {
        let mut before = cpu_ticks();
        std::thread::sleep(Duration::from_millis(500));
        loop {
            let dir = DISK.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let now = cpu_ticks();
            let load = load(&dir, busy_percent(before, now));
            before = now;
            *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(load);
            let sample = Sample { at: crate::core::unix_now(), cpu: load.cpu_percent as f32, memory: share(load.memory) as f32, disk: share(load.disk) as f32 };
            keep(&mut HISTORY.lock().unwrap_or_else(|e| e.into_inner()), sample);
            std::thread::sleep(EVERY);
        }
    });
}

pub fn latest() -> Option<Load> {
    *LATEST.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn history() -> Vec<Sample> {
    HISTORY.lock().unwrap_or_else(|e| e.into_inner()).iter().copied().collect()
}

pub fn name() -> String {
    let mut buffer = [0 as libc::c_char; 256];
    if unsafe { libc::gethostname(buffer.as_mut_ptr(), buffer.len() - 1) } != 0 {
        return "This Mac".into();
    }
    let host = unsafe { std::ffi::CStr::from_ptr(buffer.as_ptr()) }.to_string_lossy().into_owned();
    host.trim_end_matches(".local").to_string()
}

fn load(dir: &str, cpu_percent: f64) -> Load {
    Load { cpu_percent, memory: memory(), disk: disk(dir) }
}

/// Ticks are user, system, idle and nice, summed over every core since boot; they wrap.
fn busy_percent(before: [u32; 4], now: [u32; 4]) -> f64 {
    let spent: [u64; 4] = std::array::from_fn(|i| u64::from(now[i].wrapping_sub(before[i])));
    let total: u64 = spent.iter().sum();
    share((total - spent[2], total))
}

#[cfg(target_os = "macos")]
#[allow(deprecated)]
fn cpu_ticks() -> [u32; 4] {
    let mut info: libc::host_cpu_load_info = unsafe { std::mem::zeroed() };
    let mut count = (std::mem::size_of::<libc::host_cpu_load_info>() / std::mem::size_of::<libc::integer_t>()) as libc::mach_msg_type_number_t;
    let got = unsafe { libc::host_statistics(libc::mach_host_self(), libc::HOST_CPU_LOAD_INFO, (&raw mut info).cast(), &mut count) };
    if got == 0 { info.cpu_ticks } else { [0; 4] }
}

#[cfg(not(target_os = "macos"))]
fn cpu_ticks() -> [u32; 4] {
    [0; 4]
}

fn disk(dir: &str) -> (u64, u64) {
    let there = std::path::Path::new(dir).ancestors().find(|path| path.exists()).unwrap_or("/".as_ref());
    let Ok(path) = CString::new(there.as_os_str().as_encoded_bytes()) else { return (0, 0) };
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
    // Activity Monitor's "Memory Used": app memory, wired and compressed.
    let app = u64::from(stats.internal_page_count).saturating_sub(u64::from(stats.purgeable_count));
    let pages = app + u64::from(stats.wire_count) + u64::from(stats.compressor_page_count);
    ((pages * page).min(total), total)
}

#[cfg(not(target_os = "macos"))]
fn memory() -> (u64, u64) {
    (0, 0)
}

fn listeners() -> (String, String) {
    let lsof = |args: &[&str]| {
        let mut command = std::process::Command::new("/usr/sbin/lsof");
        command.args(args);
        crate::env::run_capped(&mut command, Duration::from_secs(8), 1 << 20).map(|(_, out, _)| String::from_utf8_lossy(&out).into_owned()).unwrap_or_default()
    };
    let listening = lsof(&["-nP", "-iTCP", "-sTCP:LISTEN", "-Fpn"]);
    let ids: Vec<&str> = listening.lines().filter_map(|l| l.strip_prefix('p')).collect();
    let folders = if ids.is_empty() { String::new() } else { lsof(&["-a", "-d", "cwd", "-Fpn", "-p", &ids.join(",")]) };
    (listening, folders)
}

pub fn server_folders() -> Vec<std::path::PathBuf> {
    listeners().1.lines().filter_map(|line| line.strip_prefix('n')).map(Into::into).collect()
}

pub fn local_servers(dir: &str) -> Vec<u16> {
    let (listening, folders) = listeners();
    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.into());
    served(&listening, &folders, &dir)
}

fn served(listening: &str, folders: &str, dir: &std::path::Path) -> Vec<u16> {
    let fields = |out: &str| {
        let mut id = "";
        out.lines()
            .filter_map(|line| {
                if let Some(next) = line.strip_prefix('p') {
                    id = next;
                }
                Some((id.to_string(), line.strip_prefix('n')?.to_string()))
            })
            .collect::<Vec<_>>()
    };
    let inside: std::collections::HashSet<String> = fields(folders).into_iter().filter(|(_, path)| std::path::Path::new(path).starts_with(dir)).map(|(id, _)| id).collect();
    let mut ports: Vec<u16> = fields(listening)
        .into_iter()
        .filter(|(id, _)| inside.contains(id))
        .filter_map(|(_, address)| address.rsplit(':').next()?.parse().ok())
        .collect();
    ports.sort_unstable();
    ports.dedup();
    ports
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_servers_started_inside_the_folder_are_listed() {
        let listening = "p10\nn*:5173\nn[::1]:5173\np20\nn127.0.0.1:8000\np30\nn*:7000\n";
        let folders = "p10\nfcwd\nn/work/app\np20\nfcwd\nn/work/app/api\np30\nfcwd\nn/work/application\n";
        assert_eq!(super::served(listening, folders, std::path::Path::new("/work/app")), [5173, 8000]);
    }

    use super::*;

    #[test]
    fn a_folder_that_is_gone_shows_the_disk_it_was_on() {
        assert!(disk("/gone-for-leo/app").1 > 0);
    }

    #[test]
    fn history_keeps_half_an_hour() {
        let mut history = VecDeque::new();
        for at in [0, 10, KEEP_SECONDS, KEEP_SECONDS + 5] {
            keep(&mut history, Sample { at, cpu: 1.0, memory: 2.0, disk: 3.0 });
        }
        assert_eq!(history.iter().map(|s| s.at).collect::<Vec<_>>(), [10, KEEP_SECONDS, KEEP_SECONDS + 5]);
        assert_eq!(share((1, 4)), 25.0);
        assert_eq!(share((1, 0)), 0.0);
    }

    #[test]
    fn cpu_is_the_share_of_ticks_not_spent_idle() {
        assert_eq!(busy_percent([0; 4], [30, 10, 60, 0]), 40.0);
        assert_eq!(busy_percent([u32::MAX, 0, 0, 0], [9, 0, 30, 0]), 25.0);
        assert_eq!(busy_percent([5; 4], [5; 4]), 0.0);
    }

    #[test]
    fn the_load_of_this_machine_is_plausible() {
        let before = cpu_ticks();
        std::thread::sleep(Duration::from_millis(100));
        let load = load(std::env::temp_dir().to_str().unwrap(), busy_percent(before, cpu_ticks()));
        assert!((0.0..=100.0).contains(&load.cpu_percent));
        assert!(load.disk.1 > 0 && load.disk.0 <= load.disk.1);
        assert!(load.memory.0 <= load.memory.1);
        if cfg!(target_os = "macos") {
            assert!(load.memory.0 > 0);
        }
        assert!(!name().is_empty());
    }
}
