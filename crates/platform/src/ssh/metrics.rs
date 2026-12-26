//! Lightweight, read-only SSH host telemetry collector for CPU, Memory, Disk,
//! Network, NVIDIA GPUs (`nvidia-smi`), Huawei Ascend NPUs (`npu-smi`), and
//! active top processes.
//!
//! Uses a single POSIX `sh -s` round-trip over the existing OpenSSH + askpass
//! boundary so no remote agent needs to be installed and no secrets cross argv.

use super::{ASKPASS_ID, Auth, Host};
use crate::ExecutionEnv;
use anyhow::{Result, ensure};
use std::collections::HashSet;
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::time::timeout;

const COLLECT_TIMEOUT: Duration = Duration::from_secs(12);
const SAMPLE_INTERVAL_SECS: f64 = 0.5;
const MAX_STDOUT_BYTES: u64 = 256 * 1024;
const MAX_STDERR_BYTES: u64 = 4096;

/// Single read-only POSIX `sh` script fed over stdin to `sh -s`.
/// Takes two snapshots separated by 0.5s for accurate CPU %, Network RX/TX, and Disk I/O.
/// Output sections are fenced by explicit markers so login MOTDs never break parsing.
const COLLECT_SCRIPT: &str = r#"
printf '===AIO_SYS===\n'
uname -sr 2>/dev/null || true
if [ -r /etc/os-release ]; then
  sed -n 's/^PRETTY_NAME=//p' /etc/os-release 2>/dev/null | head -n 1 | tr -d '"'
else
  printf '\n'
fi
if [ -r /proc/uptime ]; then
  awk '{print $1}' /proc/uptime 2>/dev/null
else
  printf '\n'
fi
if [ -r /proc/loadavg ]; then
  awk '{print $1, $2, $3}' /proc/loadavg 2>/dev/null
else
  printf '\n'
fi
nproc 2>/dev/null || getconf _NPROCESSORS_ONLN 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || printf '\n'

printf '===AIO_SNAP1===\n'
if [ -r /proc/stat ]; then
  grep '^cpu ' /proc/stat 2>/dev/null || true
fi
printf '%s\n' '---NET---'
if [ -r /proc/net/dev ]; then
  cat /proc/net/dev 2>/dev/null || true
fi
printf '%s\n' '---DISKIO---'
if [ -r /proc/diskstats ]; then
  cat /proc/diskstats 2>/dev/null || true
fi

if sleep 0.5 2>/dev/null; then
  printf 'INTERVAL 0.5\n'
else
  sleep 1
  printf 'INTERVAL 1\n'
fi

printf '===AIO_SNAP2===\n'
if [ -r /proc/stat ]; then
  grep '^cpu ' /proc/stat 2>/dev/null || true
elif command -v top >/dev/null 2>&1; then
  top -l 1 -n 0 2>/dev/null | grep -i 'CPU usage' | head -n 1 || true
fi
printf '%s\n' '---NET---'
if [ -r /proc/net/dev ]; then
  cat /proc/net/dev 2>/dev/null || true
fi
printf '%s\n' '---DISKIO---'
if [ -r /proc/diskstats ]; then
  cat /proc/diskstats 2>/dev/null || true
fi

printf '===AIO_MEM===\n'
if [ -r /proc/meminfo ]; then
  awk '/^(MemTotal|MemAvailable|MemFree|Buffers|Cached|SReclaimable|SwapTotal|SwapFree):/{print $1, $2}' /proc/meminfo 2>/dev/null
elif command -v vm_stat >/dev/null 2>&1 && command -v sysctl >/dev/null 2>&1; then
  printf 'MACOS_MEMSIZE %s\n' "$(sysctl -n hw.memsize 2>/dev/null || echo 0)"
  vm_stat 2>/dev/null
fi

printf '===AIO_DF===\n'
df -kP 2>/dev/null || true

printf '===AIO_NVIDIA===\n'
NVSMI=""
if command -v nvidia-smi >/dev/null 2>&1; then
  NVSMI="nvidia-smi"
elif [ -x /usr/bin/nvidia-smi ]; then
  NVSMI="/usr/bin/nvidia-smi"
elif [ -x /usr/local/nvidia/bin/nvidia-smi ]; then
  NVSMI="/usr/local/nvidia/bin/nvidia-smi"
fi
if [ -n "$NVSMI" ]; then
  "$NVSMI" --query-gpu=index,name,utilization.gpu,memory.used,memory.total,temperature.gpu,power.draw,power.limit --format=csv,noheader,nounits 2>/dev/null || true
fi

printf '===AIO_ASCEND===\n'
NPUSMI=""
if command -v npu-smi >/dev/null 2>&1; then
  NPUSMI="npu-smi"
elif [ -x /usr/local/sbin/npu-smi ]; then
  NPUSMI="/usr/local/sbin/npu-smi"
elif [ -x /usr/local/bin/npu-smi ]; then
  NPUSMI="/usr/local/bin/npu-smi"
elif [ -x /usr/local/Ascend/driver/tools/npu-smi ]; then
  NPUSMI="/usr/local/Ascend/driver/tools/npu-smi"
fi
if [ -n "$NPUSMI" ]; then
  "$NPUSMI" info 2>/dev/null || true
fi

printf '===AIO_PROC_CPU===\n'
ps -eo pid=,user=,stat=,pcpu=,rss=,comm= --sort=-pcpu 2>/dev/null | head -n 5 || ps -eo pid=,user=,stat=,pcpu=,rss=,comm= -r 2>/dev/null | head -n 5 || true

printf '===AIO_PROC_MEM===\n'
ps -eo pid=,user=,stat=,pcpu=,rss=,comm= --sort=-rss 2>/dev/null | head -n 5 || ps -eo pid=,user=,stat=,pcpu=,rss=,comm= -m 2>/dev/null | head -n 5 || true

printf '===AIO_END===\n'
"#;

#[derive(Debug, Clone, PartialEq)]
pub struct HostMetrics {
    pub os_name: Option<String>,
    pub uptime_secs: Option<u64>,
    pub cpu: Option<CpuMetrics>,
    pub memory: Option<MemoryMetrics>,
    pub disks: Vec<DiskMount>,
    pub disk_io: Option<DiskIoMetrics>,
    pub network: Option<NetworkMetrics>,
    pub nvidia_gpus: Vec<NvidiaGpuMetrics>,
    pub ascend_npus: Vec<AscendNpuMetrics>,
    pub top_cpu_processes: Vec<ProcessMetric>,
    pub top_mem_processes: Vec<ProcessMetric>,
    pub collected_at_epoch: i64,
}

impl HostMetrics {
    pub fn storage_totals_kib(&self) -> Option<(u64, u64)> {
        if self.disks.is_empty() {
            return None;
        }
        let used: u64 = self.disks.iter().map(|d| d.used_kib).sum();
        let total: u64 = self.disks.iter().map(|d| d.total_kib).sum();
        (total > 0).then_some((used, total))
    }

    pub fn storage_percent(&self) -> Option<f32> {
        let (used, total) = self.storage_totals_kib()?;
        Some(((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CpuMetrics {
    pub usage_percent: Option<f32>,
    pub cores: Option<u32>,
    pub load_avg: Option<(f32, f32, f32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryMetrics {
    pub used_mib: u64,
    pub total_mib: u64,
    pub swap_used_mib: u64,
    pub swap_total_mib: u64,
}

impl MemoryMetrics {
    pub fn usage_percent(&self) -> f32 {
        if self.total_mib == 0 {
            0.0
        } else {
            ((self.used_mib as f64 / self.total_mib as f64) * 100.0).clamp(0.0, 100.0) as f32
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskMount {
    pub mount_point: String,
    pub used_kib: u64,
    pub total_kib: u64,
}

impl DiskMount {
    pub fn usage_percent(&self) -> f32 {
        if self.total_kib == 0 {
            0.0
        } else {
            ((self.used_kib as f64 / self.total_kib as f64) * 100.0).clamp(0.0, 100.0) as f32
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiskIoMetrics {
    pub read_bytes_per_sec: f64,
    pub write_bytes_per_sec: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NetworkMetrics {
    pub rx_bytes_per_sec: f64,
    pub tx_bytes_per_sec: f64,
    pub active_interfaces: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProcessMetric {
    pub pid: u32,
    pub user: String,
    pub state: String,
    pub cpu_percent: f32,
    pub rss_kib: u64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NvidiaGpuMetrics {
    pub index: u32,
    pub name: String,
    pub utilization_percent: Option<f32>,
    pub memory_used_mib: Option<u64>,
    pub memory_total_mib: Option<u64>,
    pub temperature_c: Option<u32>,
    pub power_draw_w: Option<f32>,
    pub power_limit_w: Option<f32>,
}

impl NvidiaGpuMetrics {
    pub fn memory_percent(&self) -> Option<f32> {
        let used = self.memory_used_mib?;
        let total = self.memory_total_mib?;
        if total == 0 {
            return None;
        }
        Some(((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AscendMemoryKind {
    Hbm,
    Ddr,
}

impl AscendMemoryKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Hbm => "HBM",
            Self::Ddr => "显存",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AscendNpuMetrics {
    pub npu_id: u32,
    pub chip_id: u32,
    pub name: String,
    pub health: String,
    pub aicore_percent: Option<f32>,
    pub memory_used_mib: Option<u64>,
    pub memory_total_mib: Option<u64>,
    pub memory_kind: AscendMemoryKind,
    pub temperature_c: Option<u32>,
    pub power_w: Option<f32>,
}

impl AscendNpuMetrics {
    pub fn memory_percent(&self) -> Option<f32> {
        let used = self.memory_used_mib?;
        let total = self.memory_total_mib?;
        if total == 0 {
            return None;
        }
        Some(((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32)
    }

    pub fn is_healthy(&self) -> bool {
        self.health.eq_ignore_ascii_case("ok")
    }
}

/// Typed error returned by [`Host::collect_metrics`] so callers can distinguish permanent
/// authentication / host-key failures from transient network or timeout errors without
/// matching localized display prose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetricsCollectError {
    MissingCredentials(String),
    HostKeyUntrusted(String),
    AuthFailed(String),
    ConnectionRefused(String),
    Timeout(String),
    UnsupportedShell(String),
    Other(String),
}

impl MetricsCollectError {
    /// Returns `true` when automatic background retries cannot succeed until the user
    /// fixes credentials or trusts the host key.
    pub fn is_permanent_auth_failure(&self) -> bool {
        matches!(
            self,
            Self::MissingCredentials(_) | Self::HostKeyUntrusted(_) | Self::AuthFailed(_)
        )
    }
}

impl std::fmt::Display for MetricsCollectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingCredentials(m)
            | Self::HostKeyUntrusted(m)
            | Self::AuthFailed(m)
            | Self::ConnectionRefused(m)
            | Self::Timeout(m)
            | Self::UnsupportedShell(m)
            | Self::Other(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for MetricsCollectError {}

impl Host {
    /// Returns whether this host profile has enough non-interactive credentials
    /// (saved password/passphrase, passwordless key, or SSH Agent) to collect metrics.
    pub fn can_collect_metrics_silently(&self) -> bool {
        !(self.auth == Auth::Password && self.credential.is_none())
    }

    /// Runs a single read-only SSH command to collect system, CPU, Memory, Disk,
    /// Network, NVIDIA GPU, Huawei Ascend NPU, and active process metrics.
    pub async fn collect_metrics(&self) -> std::result::Result<HostMetrics, MetricsCollectError> {
        self.validate()
            .map_err(|e| MetricsCollectError::Other(format!("{e:#}")))?;
        if !self.can_collect_metrics_silently() {
            return Err(MetricsCollectError::MissingCredentials(
                "未保存登录密码，请编辑主机保存密码或改用免密私钥后采集指标".into(),
            ));
        }

        let invocation = self
            .connection_options(None)
            .map_err(|e| MetricsCollectError::Other(format!("{e:#}")))?;
        let mut cmd = match &self.env {
            ExecutionEnv::Local => Command::new("ssh"),
            ExecutionEnv::Wsl { distro } => {
                let mut cmd = Command::new("wsl.exe");
                cmd.args(["-d", distro, "--exec", "ssh"]);
                cmd
            }
        };
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        cmd.env_remove(ASKPASS_ID)
            .env_remove("SSH_ASKPASS")
            .env("SSH_ASKPASS_REQUIRE", "never");
        cmd.args(invocation.args);
        if let Some(reference) = invocation.askpass_id {
            let exe = std::env::current_exe()
                .map_err(|e| MetricsCollectError::Other(format!("无法获取当前程序路径: {e}")))?;
            cmd.env(ASKPASS_ID, reference)
                .env("SSH_ASKPASS", exe)
                .env("SSH_ASKPASS_REQUIRE", "force");
        } else {
            cmd.arg("-oBatchMode=yes");
        }
        cmd.args([
            "-oConnectTimeout=8",
            "-oStrictHostKeyChecking=yes",
            "-T",
            "--",
            &self.address,
            "sh -s",
        ]);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd
            .spawn()
            .map_err(|e| MetricsCollectError::Other(format!("无法启动 SSH 指标采集进程: {e}")))?;
        let stdin_pipe = child.stdin.take();
        let stdout_pipe = child
            .stdout
            .take()
            .ok_or_else(|| MetricsCollectError::Other("缺少 SSH 标准输出通道".into()))?;
        let stderr_pipe = child
            .stderr
            .take()
            .ok_or_else(|| MetricsCollectError::Other("缺少 SSH 错误输出通道".into()))?;

        // Drive stdin write + stdout/stderr drain + child wait directly inside COLLECT_TIMEOUT
        // via `tokio::join!` (no detached `tokio::spawn` tasks) so a timeout drops all four
        // futures, closes every pipe, and terminates the child cleanly via `kill_on_drop(true)`.
        let run = async move {
            let write_stdin = async move {
                if let Some(mut stdin) = stdin_pipe {
                    let _ = stdin.write_all(COLLECT_SCRIPT.as_bytes()).await;
                    let _ = stdin.shutdown().await;
                    // Drop immediately to send EOF so remote `sh -s` exits after running the script.
                    drop(stdin);
                }
            };
            let read_stdout = async move {
                let mut buf = Vec::new();
                let _ = stdout_pipe
                    .take(MAX_STDOUT_BYTES)
                    .read_to_end(&mut buf)
                    .await;
                String::from_utf8_lossy(&buf).into_owned()
            };
            let read_stderr = async move {
                let mut buf = Vec::new();
                let _ = stderr_pipe
                    .take(MAX_STDERR_BYTES)
                    .read_to_end(&mut buf)
                    .await;
                String::from_utf8_lossy(&buf).into_owned()
            };
            let wait_child = async move {
                child
                    .wait()
                    .await
                    .map_err(|e| MetricsCollectError::Other(format!("等待 SSH 采集进程失败: {e}")))
            };
            let ((), stdout, stderr, status_res) =
                tokio::join!(write_stdin, read_stdout, read_stderr, wait_child);
            Ok::<_, MetricsCollectError>((status_res?, stdout, stderr))
        };

        let (status, stdout, stderr) = timeout(COLLECT_TIMEOUT, run)
            .await
            .map_err(|_| MetricsCollectError::Timeout("采集主机指标超时（12s）".into()))??;

        if !status.success() && !stdout.contains("===AIO_END===") {
            return Err(classify_ssh_error(&stderr));
        }

        parse_metrics_output(&stdout)
            .map_err(|e| MetricsCollectError::UnsupportedShell(format!("{e:#}")))
    }
}

fn classify_ssh_error(stderr: &str) -> MetricsCollectError {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("host key verification failed") {
        return MetricsCollectError::HostKeyUntrusted(
            "主机指纹未信任，请先通过终端确认一次指纹".into(),
        );
    }
    if lower.contains("permission denied") || lower.contains("authentication failed") {
        return MetricsCollectError::AuthFailed(
            "SSH 认证失败，请检查保存的密码、私钥或 Agent 状态".into(),
        );
    }
    if lower.contains("connection refused") {
        return MetricsCollectError::ConnectionRefused(
            "目标主机拒绝连接，请检查 SSH 端口".into(),
        );
    }
    if lower.contains("timed out") || lower.contains("no route to host") {
        return MetricsCollectError::Timeout("连接主机超时或网络不可达".into());
    }
    let trimmed = stderr.trim();
    if trimmed.is_empty() {
        MetricsCollectError::Other("SSH 采集命令执行失败".into())
    } else {
        let first_line = trimmed.lines().next().unwrap_or(trimmed);
        MetricsCollectError::Other(format!("采集失败 · {first_line}"))
    }
}

pub fn parse_metrics_output(raw: &str) -> Result<HostMetrics> {
    let sys_sec = extract_section(raw, "===AIO_SYS===");
    let snap1_sec = extract_section(raw, "===AIO_SNAP1===");
    let snap2_sec = extract_section(raw, "===AIO_SNAP2===");
    let mem_sec = extract_section(raw, "===AIO_MEM===");
    let df_sec = extract_section(raw, "===AIO_DF===");
    let nvidia_sec = extract_section(raw, "===AIO_NVIDIA===");
    let ascend_sec = extract_section(raw, "===AIO_ASCEND===");
    let proc_cpu_sec = extract_section(raw, "===AIO_PROC_CPU===");
    let proc_mem_sec = extract_section(raw, "===AIO_PROC_MEM===");

    ensure!(
        sys_sec.is_some() || snap1_sec.is_some() || mem_sec.is_some(),
        "未收到有效的指标输出（目标主机可能不支持 POSIX sh）"
    );

    let sys = sys_sec.map(parse_sys_section).unwrap_or_default();

    let (cpu_usage, network, disk_io) = match (snap1_sec, snap2_sec) {
        (Some(s1), Some(s2)) => parse_snapshots(s1, s2),
        _ => (None, None, None),
    };

    let cpu = if cpu_usage.is_some() || sys.cores.is_some() || sys.load_avg.is_some() {
        Some(CpuMetrics {
            usage_percent: cpu_usage,
            cores: sys.cores,
            load_avg: sys.load_avg,
        })
    } else {
        None
    };

    let memory = mem_sec.and_then(parse_mem_section);
    let disks = df_sec.map(parse_df_section).unwrap_or_default();
    let nvidia_gpus = nvidia_sec.map(parse_nvidia_smi).unwrap_or_default();
    let ascend_npus = ascend_sec.map(parse_npu_smi).unwrap_or_default();
    let top_cpu_processes = proc_cpu_sec.map(parse_ps_section).unwrap_or_default();
    let top_mem_processes = proc_mem_sec.map(parse_ps_section).unwrap_or_default();

    let collected_at_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    Ok(HostMetrics {
        os_name: sys.os_name,
        uptime_secs: sys.uptime_secs,
        cpu,
        memory,
        disks,
        disk_io,
        network,
        nvidia_gpus,
        ascend_npus,
        top_cpu_processes,
        top_mem_processes,
        collected_at_epoch,
    })
}

fn extract_section<'a>(raw: &'a str, marker: &str) -> Option<&'a str> {
    let start_idx = raw.find(marker)? + marker.len();
    let rest = raw[start_idx..].trim_start_matches(['\r', '\n']);
    let end_idx = rest.find("===AIO_").unwrap_or(rest.len());
    Some(&rest[..end_idx])
}

#[derive(Default)]
struct SysInfo {
    os_name: Option<String>,
    uptime_secs: Option<u64>,
    load_avg: Option<(f32, f32, f32)>,
    cores: Option<u32>,
}

fn parse_sys_section(section: &str) -> SysInfo {
    let lines: Vec<&str> = section.lines().map(str::trim).collect();
    let uname = lines.first().copied().filter(|s| !s.is_empty());
    let pretty = lines.get(1).copied().filter(|s| !s.is_empty());
    let os_name = pretty.or(uname).map(ToOwned::to_owned);
    let uptime_secs = lines
        .get(2)
        .and_then(|s| s.parse::<f64>().ok())
        .map(|v| v.max(0.0) as u64);
    let load_avg = lines.get(3).and_then(|s| {
        let mut parts = s.split_whitespace().filter_map(|p| p.parse::<f32>().ok());
        Some((parts.next()?, parts.next()?, parts.next()?))
    });
    let cores = lines.get(4).and_then(|s| s.parse::<u32>().ok()).filter(|&n| n > 0);
    SysInfo {
        os_name,
        uptime_secs,
        load_avg,
        cores,
    }
}

fn split_snapshot(snap: &str) -> (&str, &str, &str) {
    let (cpu_part, rest) = snap.split_once("---NET---").unwrap_or((snap, ""));
    let (net_part, disk_part) = rest.split_once("---DISKIO---").unwrap_or((rest, ""));
    (cpu_part, net_part, disk_part)
}

fn parse_snapshots(s1: &str, s2: &str) -> (Option<f32>, Option<NetworkMetrics>, Option<DiskIoMetrics>) {
    let (cpu1, net1, disk1) = split_snapshot(s1);
    let (cpu2, net2, disk2) = split_snapshot(s2);
    let interval_secs = parse_snapshot_interval(s1)
        .or_else(|| parse_snapshot_interval(s2))
        .unwrap_or(SAMPLE_INTERVAL_SECS);

    let cpu_line1 = cpu1.lines().map(str::trim).find(|l| l.starts_with("cpu "));
    let cpu_line2 = cpu2.lines().map(str::trim).find(|l| l.starts_with("cpu "));
    let cpu_usage = match (cpu_line1, cpu_line2) {
        (Some(a), Some(b)) => parse_cpu_stat_pair(a, b),
        _ => parse_cpu_section(cpu2),
    };

    let network = parse_net_dev_pair(net1, net2, interval_secs);
    let disk_io = parse_diskstats_pair(disk1, disk2, interval_secs);
    (cpu_usage, network, disk_io)
}

fn parse_snapshot_interval(section: &str) -> Option<f64> {
    section.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("INTERVAL ")?;
        let val = rest.trim().parse::<f64>().ok()?;
        (val.is_finite() && val > 0.0).then_some(val)
    })
}

fn parse_cpu_section(section: &str) -> Option<f32> {
    let stat_lines: Vec<&str> = section
        .lines()
        .map(str::trim)
        .filter(|l| l.starts_with("cpu "))
        .collect();
    if stat_lines.len() >= 2 {
        return parse_cpu_stat_pair(stat_lines[0], stat_lines[1]);
    }
    for line in section.lines() {
        if let Some(idle_part) = line.split(',').find(|part| part.contains("idle"))
            && let Some(pct_str) = idle_part
                .split_whitespace()
                .find(|tok| tok.ends_with('%'))
            && let Ok(idle) = pct_str.trim_end_matches('%').parse::<f32>()
        {
            return Some((100.0 - idle).clamp(0.0, 100.0));
        }
    }
    None
}

fn parse_cpu_stat_pair(first: &str, second: &str) -> Option<f32> {
    let parse_fields = |line: &str| -> Option<(u64, u64)> {
        let nums: Vec<u64> = line
            .split_whitespace()
            .skip(1)
            .filter_map(|t| t.parse::<u64>().ok())
            .collect();
        if nums.len() < 4 {
            return None;
        }
        let idle = nums[3].saturating_add(nums.get(4).copied().unwrap_or(0));
        let total: u64 = nums.iter().copied().sum();
        Some((idle, total))
    };
    let (idle1, total1) = parse_fields(first)?;
    let (idle2, total2) = parse_fields(second)?;
    let total_delta = total2.saturating_sub(total1);
    if total_delta == 0 {
        return Some(0.0);
    }
    let idle_delta = idle2.saturating_sub(idle1);
    let busy = total_delta.saturating_sub(idle_delta);
    Some(((busy as f64 / total_delta as f64) * 100.0).clamp(0.0, 100.0) as f32)
}

fn parse_net_dev_totals(section: &str) -> Option<(u64, u64, usize)> {
    let mut rx_total = 0u64;
    let mut tx_total = 0u64;
    let mut active = 0usize;
    let mut parsed_any = false;
    for line in section.lines() {
        let Some((iface_raw, stats)) = line.split_once(':') else {
            continue;
        };
        let iface = iface_raw.trim();
        if iface.is_empty() || iface == "lo" {
            continue;
        }
        let nums: Vec<u64> = stats
            .split_whitespace()
            .filter_map(|t| t.parse::<u64>().ok())
            .collect();
        if nums.len() < 9 {
            continue;
        }
        parsed_any = true;
        let rx = nums[0];
        let tx = nums[8];
        if rx > 0 || tx > 0 {
            active += 1;
        }
        rx_total = rx_total.saturating_add(rx);
        tx_total = tx_total.saturating_add(tx);
    }
    parsed_any.then_some((rx_total, tx_total, active))
}

fn parse_net_dev_pair(first: &str, second: &str, interval_secs: f64) -> Option<NetworkMetrics> {
    let (rx1, tx1, _) = parse_net_dev_totals(first)?;
    let (rx2, tx2, active) = parse_net_dev_totals(second)?;
    Some(NetworkMetrics {
        rx_bytes_per_sec: rx2.saturating_sub(rx1) as f64 / interval_secs,
        tx_bytes_per_sec: tx2.saturating_sub(tx1) as f64 / interval_secs,
        active_interfaces: active,
    })
}

fn is_whole_block_device(name: &str) -> bool {
    if name.starts_with("loop") || name.starts_with("ram") || name.starts_with("dm-") {
        return false;
    }
    if let Some(rest) = name.strip_prefix("nvme") {
        // Whole NVMe namespace: nvme0n1 (no 'p' partition suffix)
        return rest.contains('n') && !rest.contains('p');
    }
    if let Some(rest) = name.strip_prefix("mmcblk") {
        return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
    }
    for prefix in ["sd", "vd", "hd", "xvd"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            return !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_lowercase());
        }
    }
    false
}

fn parse_diskstats_totals(section: &str) -> Option<(u64, u64)> {
    let mut read_sectors = 0u64;
    let mut write_sectors = 0u64;
    let mut parsed_any = false;
    for line in section.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 10 {
            continue;
        }
        let dev = cols[2];
        if !is_whole_block_device(dev) {
            continue;
        }
        let Ok(r_sec) = cols[5].parse::<u64>() else { continue };
        let Ok(w_sec) = cols[9].parse::<u64>() else { continue };
        parsed_any = true;
        read_sectors = read_sectors.saturating_add(r_sec);
        write_sectors = write_sectors.saturating_add(w_sec);
    }
    parsed_any.then_some((read_sectors, write_sectors))
}

fn parse_diskstats_pair(first: &str, second: &str, interval_secs: f64) -> Option<DiskIoMetrics> {
    let (r1, w1) = parse_diskstats_totals(first)?;
    let (r2, w2) = parse_diskstats_totals(second)?;
    // Linux diskstats sectors are always 512 bytes.
    Some(DiskIoMetrics {
        read_bytes_per_sec: (r2.saturating_sub(r1) as f64 * 512.0) / interval_secs,
        write_bytes_per_sec: (w2.saturating_sub(w1) as f64 * 512.0) / interval_secs,
    })
}

fn parse_df_section(section: &str) -> Vec<DiskMount> {
    let mut seen_devices = HashSet::new();
    let mut mounts = Vec::new();
    for line in section.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 6 {
            continue;
        }
        let device = cols[0];
        let Ok(total_kib) = cols[1].parse::<u64>() else { continue };
        let Ok(used_kib) = cols[2].parse::<u64>() else { continue };
        let mount_point = cols[5..].join(" ");
        if total_kib == 0 {
            continue;
        }
        // Keep real block/network mounts; drop virtual/pseudo filesystems & container overlays.
        let is_real_source = device.starts_with('/') || device.contains(':');
        if !is_real_source
            || device.starts_with("/dev/loop")
            || mount_point.starts_with("/snap")
            || mount_point.starts_with("/run")
            || mount_point.starts_with("/dev")
            || mount_point.starts_with("/sys")
            || mount_point.starts_with("/proc")
            || mount_point.starts_with("/boot/efi")
            || mount_point.contains("/docker/overlay")
            || mount_point.contains("/kubelet/pods")
        {
            continue;
        }
        if !seen_devices.insert(device.to_owned()) {
            continue;
        }
        mounts.push(DiskMount {
            mount_point,
            used_kib,
            total_kib,
        });
    }
    // Always place `/` first, then sort remaining mounts by largest capacity first.
    mounts.sort_by(|a, b| {
        let a_root = a.mount_point == "/";
        let b_root = b.mount_point == "/";
        b_root
            .cmp(&a_root)
            .then_with(|| b.total_kib.cmp(&a.total_kib))
    });
    mounts
}

fn parse_ps_section(section: &str) -> Vec<ProcessMetric> {
    let mut procs = Vec::new();
    for line in section.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let mut parts = line.split_whitespace();
        let Some(pid) = parts.next().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let Some(user) = parts.next() else { continue };
        let Some(state) = parts.next() else { continue };
        let Some(cpu_percent) = parts.next().and_then(|s| s.parse::<f32>().ok()) else {
            continue;
        };
        let Some(rss_kib) = parts.next().and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        let name = parts.collect::<Vec<_>>().join(" ");
        if name.is_empty() || name == "ps" {
            continue;
        }
        procs.push(ProcessMetric {
            pid,
            user: user.to_owned(),
            state: state.to_owned(),
            cpu_percent,
            rss_kib,
            name,
        });
    }
    procs
}

fn parse_mem_section(section: &str) -> Option<MemoryMetrics> {
    if let Some(first) = section.lines().next().map(str::trim)
        && first.starts_with("MACOS_MEMSIZE ")
    {
        return parse_macos_mem(section);
    }
    let mut mem_total_kb = None;
    let mut mem_available_kb = None;
    let mut mem_free_kb = 0u64;
    let mut buffers_kb = 0u64;
    let mut cached_kb = 0u64;
    let mut sreclaimable_kb = 0u64;
    let mut swap_total_kb = 0u64;
    let mut swap_free_kb = 0u64;

    for line in section.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let Some(val) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        match key {
            "MemTotal:" => mem_total_kb = Some(val),
            "MemAvailable:" => mem_available_kb = Some(val),
            "MemFree:" => mem_free_kb = val,
            "Buffers:" => buffers_kb = val,
            "Cached:" => cached_kb = val,
            "SReclaimable:" => sreclaimable_kb = val,
            "SwapTotal:" => swap_total_kb = val,
            "SwapFree:" => swap_free_kb = val,
            _ => {}
        }
    }

    let total_kb = mem_total_kb?;
    if total_kb == 0 {
        return None;
    }
    let avail_kb = mem_available_kb.unwrap_or_else(|| {
        mem_free_kb
            .saturating_add(buffers_kb)
            .saturating_add(cached_kb)
            .saturating_add(sreclaimable_kb)
    });
    let used_kb = total_kb.saturating_sub(avail_kb);
    let swap_used_kb = swap_total_kb.saturating_sub(swap_free_kb);

    Some(MemoryMetrics {
        used_mib: used_kb / 1024,
        total_mib: total_kb / 1024,
        swap_used_mib: swap_used_kb / 1024,
        swap_total_mib: swap_total_kb / 1024,
    })
}

fn parse_macos_mem(section: &str) -> Option<MemoryMetrics> {
    let mut total_bytes = 0u64;
    let mut page_size = 4096u64;
    let mut active = 0u64;
    let mut wired = 0u64;
    let mut compressed = 0u64;

    for line in section.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("MACOS_MEMSIZE ") {
            total_bytes = rest.trim().parse().unwrap_or(0);
        } else if let Some(idx) = line.find("page size of ") {
            let after = &line[idx + "page size of ".len()..];
            if let Some(num) = after.split_whitespace().next() {
                page_size = num.parse().unwrap_or(4096);
            }
        } else if let Some((k, v)) = line.split_once(':') {
            let pages: u64 = v.trim().trim_end_matches('.').parse().unwrap_or(0);
            match k.trim() {
                "Pages active" => active = pages,
                "Pages wired down" => wired = pages,
                "Pages occupied by compressor" => compressed = pages,
                _ => {}
            }
        }
    }
    if total_bytes == 0 {
        return None;
    }
    let used_bytes = active
        .saturating_add(wired)
        .saturating_add(compressed)
        .saturating_mul(page_size);
    Some(MemoryMetrics {
        used_mib: used_bytes / (1024 * 1024),
        total_mib: total_bytes / (1024 * 1024),
        swap_used_mib: 0,
        swap_total_mib: 0,
    })
}

fn parse_opt_f32(raw: &str) -> Option<f32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("n/a") || trimmed.starts_with('[') {
        return None;
    }
    trimmed.parse::<f32>().ok()
}

fn parse_opt_u64(raw: &str) -> Option<u64> {
    parse_opt_f32(raw).map(|v| v.max(0.0).round() as u64)
}

fn parse_opt_u32(raw: &str) -> Option<u32> {
    parse_opt_f32(raw).map(|v| v.max(0.0).round() as u32)
}

pub fn parse_nvidia_smi(section: &str) -> Vec<NvidiaGpuMetrics> {
    let mut gpus = Vec::new();
    for line in section.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
        if cols.len() < 6 {
            continue;
        }
        let Some(index) = cols[0].parse::<u32>().ok() else {
            continue;
        };
        let name = cols[1].to_owned();
        if name.is_empty() {
            continue;
        }
        gpus.push(NvidiaGpuMetrics {
            index,
            name,
            utilization_percent: parse_opt_f32(cols[2]).map(|v| v.clamp(0.0, 100.0)),
            memory_used_mib: parse_opt_u64(cols[3]),
            memory_total_mib: parse_opt_u64(cols[4]),
            temperature_c: parse_opt_u32(cols[5]),
            power_draw_w: cols.get(6).and_then(|v| parse_opt_f32(v)),
            power_limit_w: cols.get(7).and_then(|v| parse_opt_f32(v)),
        });
    }
    gpus
}

/// Parses standard `npu-smi info` table output across Huawei Ascend 910 / 910B / 310P / 310.
pub fn parse_npu_smi(section: &str) -> Vec<AscendNpuMetrics> {
    struct PendingNpu {
        npu_id: u32,
        name: String,
        health: String,
        power_w: Option<f32>,
        temp_c: Option<u32>,
    }

    let mut npus = Vec::new();
    let mut pending: Option<PendingNpu> = None;

    for raw_line in section.lines() {
        let line = raw_line.trim();
        if !line.starts_with('|') || !line.ends_with('|') {
            continue;
        }
        let inner = &line[1..line.len() - 1];
        let cols: Vec<&str> = inner.split('|').map(str::trim).collect();
        if cols.len() != 3 {
            continue;
        }
        if cols[0].starts_with("NPU")
            || cols[0].starts_with("Chip")
            || cols[0].contains("npu-smi")
            || cols[0].contains("Process")
            || cols[0].contains("No running")
        {
            continue;
        }

        let left_tokens: Vec<&str> = cols[0].split_whitespace().collect();
        let mid_tokens: Vec<&str> = cols[1].split_whitespace().collect();
        if left_tokens.is_empty() || mid_tokens.is_empty() {
            continue;
        }

        let is_bus_id = mid_tokens[0].contains(':') || mid_tokens[0].eq_ignore_ascii_case("na");

        if left_tokens.len() >= 2 && !is_bus_id {
            let Ok(npu_id) = left_tokens[0].parse::<u32>() else {
                continue;
            };
            let name = left_tokens[1..].join(" ");
            let health = mid_tokens[0].to_owned();
            let right_tokens: Vec<&str> = cols[2].split_whitespace().collect();
            let power_w = right_tokens.first().and_then(|t| parse_opt_f32(t));
            let temp_c = right_tokens.get(1).and_then(|t| parse_opt_u32(t));
            pending = Some(PendingNpu {
                npu_id,
                name,
                health,
                power_w,
                temp_c,
            });
        } else if let Some(ref cur) = pending
            && let Ok(chip_id) = left_tokens[0].parse::<u32>()
        {
            let (aicore_percent, pairs) = parse_npu_chip_right(cols[2]);
            let (memory_used_mib, memory_total_mib, memory_kind) = match pairs.as_slice() {
                [_, (hbm_u, hbm_t)] if *hbm_t > 0 => {
                    (Some(*hbm_u), Some(*hbm_t), AscendMemoryKind::Hbm)
                }
                [(mem_u, mem_t), ..] if *mem_t > 0 => {
                    (Some(*mem_u), Some(*mem_t), AscendMemoryKind::Ddr)
                }
                _ => (None, None, AscendMemoryKind::Hbm),
            };
            npus.push(AscendNpuMetrics {
                npu_id: cur.npu_id,
                chip_id,
                name: cur.name.clone(),
                health: cur.health.clone(),
                aicore_percent,
                memory_used_mib,
                memory_total_mib,
                memory_kind,
                temperature_c: cur.temp_c,
                power_w: cur.power_w,
            });
        }
    }

    npus
}

fn parse_npu_chip_right(col: &str) -> (Option<f32>, Vec<(u64, u64)>) {
    let normalized = col.replace('/', " / ");
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    if tokens.is_empty() {
        return (None, Vec::new());
    }
    let aicore = parse_opt_f32(tokens[0]).map(|v| v.clamp(0.0, 100.0));
    let mut pairs = Vec::new();
    let mut i = 1;
    while i + 2 < tokens.len() {
        if tokens[i + 1] == "/" {
            if let (Some(u), Some(t)) = (parse_opt_u64(tokens[i]), parse_opt_u64(tokens[i + 2])) {
                pairs.push((u, t));
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    (aicore, pairs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_dashboard_snapshot_with_cpu_mem_disk_net_gpu_and_processes() {
        let raw = r#"
Welcome to Ubuntu 20.04.3 LTS
===AIO_SYS===
Linux 5.15.0-105-generic
Ubuntu 20.04.3 LTS
12009600.55
24.20 18.10 15.05
112
===AIO_SNAP1===
cpu  1000 0 500 8500 0 0 0 0 0 0
---NET---
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 100000 100 0 0 0 0 0 0 100000 100 0 0 0 0 0 0
  eth0: 1000000 100 0 0 0 0 0 0 2000000 100 0 0 0 0 0 0
  eth1: 500000 50 0 0 0 0 0 0 500000 50 0 0 0 0 0 0
---DISKIO---
 259       0 nvme0n1 100 0 10000 50 200 0 20000 80 0 10 130
 259       1 nvme0n1p1 100 0 10000 50 200 0 20000 80 0 10 130
===AIO_SNAP2===
cpu  1250 0 600 9150 0 0 0 0 0 0
---NET---
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 999999 999 0 0 0 0 0 0 999999 999 0 0 0 0 0 0
  eth0: 3000000 200 0 0 0 0 0 0 5500000 200 0 0 0 0 0 0
  eth1: 1000000 80 0 0 0 0 0 0 1000000 80 0 0 0 0 0 0
---DISKIO---
 259       0 nvme0n1 150 0 20000 60 250 0 24000 90 0 12 150
 259       1 nvme0n1p1 150 0 20000 60 250 0 24000 90 0 12 150
===AIO_MEM===
MemTotal: 1056440320
MemFree: 400000000
MemAvailable: 770492416
SwapTotal: 8388608
SwapFree: 8126464
===AIO_DF===
Filesystem     1024-blocks       Used  Available Capacity Mounted on
tmpfs             10000000       1024    9998976       1% /run
/dev/nvme0n1p1  1825361100 1180000000  645361100      65% /
/dev/sda        7235174400 5932843000 1302331400      82% /data1
/dev/sdb       52533657600 37434880000 15098777600    72% /data
===AIO_NVIDIA===
0, NVIDIA A100 80GB PCIe, 55, 17306, 81920, 83, 210.5, 300.0
1, NVIDIA A100 80GB PCIe, 100, 76800, 81920, 76, [N/A], [N/A]
===AIO_ASCEND===
===AIO_PROC_CPU===
 2666 root     Ssl  100.0 715366 dockerd
1987025 appuser  Rl+  100.0 46556774 VLLM::EngineCor
===AIO_PROC_MEM===
1987025 appuser  Rl+  100.0 46556774 VLLM::EngineCor
 2666 root     Ssl  100.0 715366 dockerd
===AIO_END===
"#;
        let metrics = parse_metrics_output(raw).unwrap();
        assert_eq!(metrics.os_name.as_deref(), Some("Ubuntu 20.04.3 LTS"));
        assert_eq!(metrics.uptime_secs, Some(12009600));

        let cpu = metrics.cpu.as_ref().unwrap();
        assert_eq!(cpu.cores, Some(112));
        assert_eq!(cpu.load_avg, Some((24.20, 18.10, 15.05)));
        assert!((cpu.usage_percent.unwrap() - 35.0).abs() < 0.01);

        let net = metrics.network.as_ref().unwrap();
        assert_eq!(net.active_interfaces, 2);
        // rx delta = 2.5MB / 0.5s = 5.0MB/s; tx delta = 4.0MB / 0.5s = 8.0MB/s
        assert!((net.rx_bytes_per_sec - 5_000_000.0).abs() < 1.0);
        assert!((net.tx_bytes_per_sec - 8_000_000.0).abs() < 1.0);

        let dio = metrics.disk_io.as_ref().unwrap();
        // Whole device nvme0n1 only (partition nvme0n1p1 excluded):
        // read delta = 10000 sectors * 512 / 0.5s = 10,240,000 B/s
        assert!((dio.read_bytes_per_sec - 10_240_000.0).abs() < 1.0);
        assert!((dio.write_bytes_per_sec - 4_096_000.0).abs() < 1.0);

        // tmpfs excluded; `/` placed first, then `/data` (largest), then `/data1`
        assert_eq!(metrics.disks.len(), 3);
        assert_eq!(metrics.disks[0].mount_point, "/");
        assert_eq!(metrics.disks[1].mount_point, "/data");
        assert_eq!(metrics.disks[2].mount_point, "/data1");

        assert_eq!(metrics.nvidia_gpus.len(), 2);
        assert_eq!(metrics.nvidia_gpus[0].utilization_percent, Some(55.0));
        assert_eq!(metrics.nvidia_gpus[1].power_draw_w, None);

        assert_eq!(metrics.top_cpu_processes.len(), 2);
        assert_eq!(metrics.top_cpu_processes[0].name, "dockerd");
        assert_eq!(metrics.top_mem_processes[0].name, "VLLM::EngineCor");
    }

    #[test]
    fn parses_huawei_ascend_910b_hbm_and_310p_ddr_tables() {
        let sample_910b = r#"
+------------------------------------------------------------------------------------------------+
| npu-smi 23.0.0                   Version: 23.0.0                                               |
+---------------------------+---------------+----------------------------------------------------+
| NPU   Name                | Health        | Power(W)    Temp(C)           Hugepages-Usage(page)|
| Chip                      | Bus-Id        | AICore(%)   Memory-Usage(MB)  HBM-Usage(MB)        |
+===========================+===============+====================================================+
| 0     910B2               | OK            | 92.5        38                0    / 0             |
| 0                         | 0000:C1:00.0  | 45          2140 / 15118      32768/ 65536         |
+===========================+===============+====================================================+
| 1     910B2               | Warning       | 110.2       67                0    / 0             |
| 0                         | 0000:C2:00.0  | 88          3100 / 15118      60000/ 65536         |
+===========================+===============+====================================================+
"#;
        let npus = parse_npu_smi(sample_910b);
        assert_eq!(npus.len(), 2);
        assert_eq!(npus[0].name, "910B2");
        assert!(npus[0].is_healthy());
        assert_eq!(npus[0].aicore_percent, Some(45.0));
        assert_eq!(npus[0].memory_kind, AscendMemoryKind::Hbm);
        assert_eq!(npus[0].memory_used_mib, Some(32768));
        assert_eq!(npus[0].memory_total_mib, Some(65536));

        let sample_310p = r#"
+---------------------------+---------------+----------------------------------------------------+
| NPU   Name                | Health        | Power(W)    Temp(C)           Hugepages-Usage(page)|
| Chip                      | Bus-Id        | AICore(%)   Memory-Usage(MB)                       |
+===========================+===============+====================================================+
| 0     310P3               | OK            | 14.8        41                0    / 0             |
| 0                         | 0000:01:00.0  | 18          4096 / 21527                           |
+===========================+===============+====================================================+
"#;
        let edge = parse_npu_smi(sample_310p);
        assert_eq!(edge.len(), 1);
        assert_eq!(edge[0].memory_kind, AscendMemoryKind::Ddr);
        assert_eq!(edge[0].memory_used_mib, Some(4096));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn collect_script_runs_cleanly_under_posix_sh_and_parses_network() {
        use std::io::Write;
        use std::process::{Command as StdCommand, Stdio as StdStdio};

        let mut child = StdCommand::new("sh")
            .arg("-s")
            .stdin(StdStdio::piped())
            .stdout(StdStdio::piped())
            .stderr(StdStdio::piped())
            .spawn()
            .expect("spawn sh");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(COLLECT_SCRIPT.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.trim().is_empty(),
            "COLLECT_SCRIPT emitted unexpected stderr: {stderr}"
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("---NET---") && stdout.contains("---DISKIO---"),
            "missing snapshot sub-markers in COLLECT_SCRIPT stdout"
        );
        let parsed = parse_metrics_output(&stdout).expect("parse live sh output");
        assert!(parsed.cpu.is_some(), "expected cpu metrics");
        assert!(parsed.memory.is_some(), "expected memory metrics");
        let has_non_lo = std::fs::read_to_string("/proc/net/dev")
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once(':'))
            .any(|(iface, _)| {
                let name = iface.trim();
                !name.is_empty() && name != "lo"
            });
        if has_non_lo {
            assert!(
                parsed.network.is_some(),
                "expected network metrics from /proc/net/dev"
            );
        }
    }

    #[test]
    fn respects_emitted_interval_when_sleep_falls_back_to_one_second() {
        let raw = r#"
===AIO_SNAP1===
cpu  100 0 100 800 0 0 0 0 0 0
---NET---
  eth0: 1000 0 0 0 0 0 0 0 2000 0 0 0 0 0 0 0
---DISKIO---
   8 0 sda 0 0 100 0 0 0 200 0 0 0 0
INTERVAL 1
===AIO_SNAP2===
cpu  150 0 150 900 0 0 0 0 0 0
---NET---
  eth0: 2000 0 0 0 0 0 0 0 4000 0 0 0 0 0 0 0
---DISKIO---
   8 0 sda 0 0 110 0 0 0 220 0 0 0 0
"#;
        let m = parse_metrics_output(raw).expect("parse interval 1");
        let net = m.network.expect("net");
        assert!((net.rx_bytes_per_sec - 1000.0).abs() < 1e-6);
        assert!((net.tx_bytes_per_sec - 2000.0).abs() < 1e-6);
        let dio = m.disk_io.expect("disk_io");
        assert!((dio.read_bytes_per_sec - 5120.0).abs() < 1e-6);
        assert!((dio.write_bytes_per_sec - 10240.0).abs() < 1e-6);
    }
}
