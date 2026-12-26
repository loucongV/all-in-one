use std::collections::HashSet;
use std::time::Instant;

use sysinfo::{CpuRefreshKind, Disks, MemoryRefreshKind, Networks, RefreshKind, System};

/// Snapshot of the local host's real-time load and resource utilization.
/// Collected natively via `sysinfo` across Windows, macOS, and Linux without spawning shells.
#[derive(Debug, Clone)]
pub struct LocalMachineMetrics {
    pub hostname: String,
    pub os_display: String,
    pub arch: &'static str,
    pub uptime_secs: u64,
    pub cpu_brand: String,
    pub cpu_cores: usize,
    pub cpu_usage_pct: f32,
    pub load_avg: Option<[f64; 3]>,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub swap_total_bytes: u64,
    pub net_rx_bytes_per_sec: f64,
    pub net_tx_bytes_per_sec: f64,
    pub disks: Vec<LocalDiskUsage>,
}

#[derive(Debug, Clone)]
pub struct LocalDiskUsage {
    pub mount: String,
    pub fs_type: String,
    pub used_bytes: u64,
    pub total_bytes: u64,
}

impl LocalDiskUsage {
    pub fn used_ratio(&self) -> f64 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.used_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0)
        }
    }
}

impl LocalMachineMetrics {
    pub fn mem_used_ratio(&self) -> f64 {
        if self.mem_total_bytes == 0 {
            0.0
        } else {
            (self.mem_used_bytes as f64 / self.mem_total_bytes as f64).clamp(0.0, 1.0)
        }
    }
}

const DISK_REFRESH_EVERY_N_SAMPLES: u32 = 8;

/// Stateful sampler keeping previous CPU & network counters so subsequent `sample()` calls
/// yield accurate CPU utilization and real-time network throughput (bytes/sec).
pub struct LocalMetricsSampler {
    sys: System,
    networks: Networks,
    disks: Disks,
    cached_disks: Vec<LocalDiskUsage>,
    disk_sample_tick: u32,
    hostname: String,
    os_display: String,
    cpu_brand: String,
    last_sample: Option<Instant>,
}

impl LocalMetricsSampler {
    pub fn new() -> Self {
        let refresh = RefreshKind::new()
            .with_cpu(CpuRefreshKind::everything())
            .with_memory(MemoryRefreshKind::everything());
        let sys = System::new_with_specifics(refresh);
        let networks = Networks::new_with_refreshed_list();
        let disks = Disks::new_with_refreshed_list();
        let cached_disks = collect_local_disks(&disks);

        let hostname = System::host_name()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "本机".to_owned());

        let os_display = build_os_display();
        let cpu_brand = sys
            .cpus()
            .first()
            .map(|c| compact_cpu_brand(c.brand()))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "CPU".to_owned());

        Self {
            sys,
            networks,
            disks,
            cached_disks,
            disk_sample_tick: 0,
            hostname,
            os_display,
            cpu_brand,
            last_sample: None,
        }
    }

    /// Captures a fresh metrics snapshot. The very first call establishes the baseline for
    /// delta-based CPU/network readings; call again after ~250ms for live throughput.
    pub fn sample(&mut self) -> LocalMachineMetrics {
        let now = Instant::now();
        let elapsed_secs = self
            .last_sample
            .map(|prev| now.duration_since(prev).as_secs_f64())
            .unwrap_or(0.0);

        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        self.disk_sample_tick = self.disk_sample_tick.wrapping_add(1);
        if self.disk_sample_tick.is_multiple_of(DISK_REFRESH_EVERY_N_SAMPLES) {
            self.disks.refresh_list();
            self.cached_disks = collect_local_disks(&self.disks);
        }

        let (net_rx_bytes_per_sec, net_tx_bytes_per_sec) = if elapsed_secs >= 0.05 {
            self.networks.refresh();
            let mut rx_bytes: u64 = 0;
            let mut tx_bytes: u64 = 0;
            for (iface, data) in self.networks.iter() {
                if is_loopback_interface(iface) {
                    continue;
                }
                rx_bytes = rx_bytes.saturating_add(data.received());
                tx_bytes = tx_bytes.saturating_add(data.transmitted());
            }
            (
                rx_bytes as f64 / elapsed_secs,
                tx_bytes as f64 / elapsed_secs,
            )
        } else {
            (0.0, 0.0)
        };

        self.last_sample = Some(now);

        let load_avg = if cfg!(unix) {
            let la = System::load_average();
            Some([la.one, la.five, la.fifteen])
        } else {
            None
        };

        LocalMachineMetrics {
            hostname: self.hostname.clone(),
            os_display: self.os_display.clone(),
            arch: std::env::consts::ARCH,
            uptime_secs: System::uptime(),
            cpu_brand: self.cpu_brand.clone(),
            cpu_cores: self.sys.cpus().len().max(1),
            cpu_usage_pct: self.sys.global_cpu_usage().clamp(0.0, 100.0),
            load_avg,
            mem_used_bytes: self.sys.used_memory(),
            mem_total_bytes: self.sys.total_memory(),
            swap_used_bytes: self.sys.used_swap(),
            swap_total_bytes: self.sys.total_swap(),
            net_rx_bytes_per_sec,
            net_tx_bytes_per_sec,
            disks: self.cached_disks.clone(),
        }
    }
}

impl Default for LocalMetricsSampler {
    fn default() -> Self {
        Self::new()
    }
}

fn build_os_display() -> String {
    if let Some(long) = System::long_os_version()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        return long;
    }
    match (System::name(), System::os_version()) {
        (Some(name), Some(ver)) if !name.trim().is_empty() && !ver.trim().is_empty() => {
            format!("{} {}", name.trim(), ver.trim())
        }
        (Some(name), _) if !name.trim().is_empty() => name.trim().to_owned(),
        _ => std::env::consts::OS.to_owned(),
    }
}

fn compact_cpu_brand(raw: &str) -> String {
    let cleaned = raw
        .replace("(R)", "")
        .replace("(TM)", "")
        .replace("CPU", "")
        .replace("Processor", "");
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_loopback_interface(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "lo"
        || lower == "lo0"
        || lower.starts_with("loopback")
        || lower.contains("pseudo-interface")
}

fn is_virtual_mount(mount: &str, fs_type: &str) -> bool {
    let fs_lower = fs_type.to_ascii_lowercase();
    if matches!(
        fs_lower.as_str(),
        "tmpfs"
            | "devtmpfs"
            | "squashfs"
            | "overlay"
            | "proc"
            | "sysfs"
            | "cgroup"
            | "cgroup2"
            | "autofs"
            | "devfs"
            | "efivarfs"
    ) {
        return true;
    }
    if mount.starts_with("/snap/")
        || mount.starts_with("/run/")
        || mount.starts_with("/sys/")
        || mount.starts_with("/proc/")
        || mount.starts_with("/dev")
        || mount.starts_with("/System/Volumes/")
        || mount.starts_with("/mnt/wsl")
    {
        return true;
    }
    false
}

fn collect_local_disks(disks: &Disks) -> Vec<LocalDiskUsage> {
    let mut seen_mounts = HashSet::new();
    let mut out = Vec::new();
    for disk in disks.iter() {
        let total = disk.total_space();
        if total == 0 {
            continue;
        }
        let mount = disk.mount_point().to_string_lossy().trim().to_owned();
        if mount.is_empty() {
            continue;
        }
        let fs_type = disk.file_system().to_string_lossy().trim().to_owned();
        if is_virtual_mount(&mount, &fs_type) {
            continue;
        }
        if !seen_mounts.insert(mount.clone()) {
            continue;
        }
        let avail = disk.available_space().min(total);
        out.push(LocalDiskUsage {
            mount,
            fs_type,
            used_bytes: total.saturating_sub(avail),
            total_bytes: total,
        });
    }
    // Keep primary system mount ("/" or "C:\") first, then sort by total capacity descending.
    out.sort_by(|a, b| {
        let a_primary = a.mount == "/" || a.mount.eq_ignore_ascii_case("C:\\");
        let b_primary = b.mount == "/" || b.mount.eq_ignore_ascii_case("C:\\");
        b_primary
            .cmp(&a_primary)
            .then_with(|| b.total_bytes.cmp(&a.total_bytes))
            .then_with(|| a.mount.cmp(&b.mount))
    });
    out.truncate(4);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampler_collects_valid_local_machine_snapshot() {
        let mut sampler = LocalMetricsSampler::new();
        let snap = sampler.sample();
        assert!(!snap.hostname.is_empty());
        assert!(!snap.os_display.is_empty());
        assert!(snap.cpu_cores >= 1);
        assert!(snap.mem_total_bytes > 0);
        assert!((0.0..=100.0).contains(&snap.cpu_usage_pct));
    }

    #[test]
    fn compacts_cpu_brand_and_filters_loopback_and_virtual_mounts() {
        assert_eq!(
            compact_cpu_brand("Intel(R) Core(TM) i9-14900K CPU @ 3.20GHz"),
            "Intel Core i9-14900K @ 3.20GHz"
        );
        assert!(is_loopback_interface("lo"));
        assert!(is_loopback_interface("lo0"));
        assert!(is_loopback_interface("Loopback Pseudo-Interface 1"));
        assert!(!is_loopback_interface("Ethernet"));
        assert!(is_virtual_mount("/snap/core22/1", "squashfs"));
        assert!(is_virtual_mount("/run/user/1000", "tmpfs"));
        assert!(!is_virtual_mount("/", "ext4"));
        assert!(!is_virtual_mount("C:\\", "NTFS"));
    }
}
