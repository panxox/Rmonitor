pub mod cpu;
pub mod gpu;
pub mod memory;
pub mod network;
pub mod weather;

use crate::config::SpeedUnitStyle;
use cpu::CpuMonitor;
use gpu::GpuMonitor;
use memory::MemoryMonitor;
use network::NetworkMonitor;
use weather::WeatherInfo;

/// Snapshot of all monitored system metrics at a point in time.
#[derive(Debug, Clone, Default)]
pub struct SystemSnapshot {
    pub cpu_usage: f32,
    pub gpu_usage: Option<f32>,
    pub mem_usage: f32,
    pub mem_used_bytes: u64,
    pub mem_total_bytes: u64,
    pub net_up_bps: f64,
    pub net_down_bps: f64,
    pub today_up_bytes: u64,
    pub today_down_bytes: u64,
    pub weather: WeatherInfo,
}

/// Aggregates all local hardware & network monitors.
pub struct MetricsCollector {
    cpu: CpuMonitor,
    memory: MemoryMonitor,
    network: NetworkMonitor,
    gpu: GpuMonitor,
}

impl MetricsCollector {
    pub fn new() -> Self {
        Self {
            cpu: CpuMonitor::new(),
            memory: MemoryMonitor::new(),
            network: NetworkMonitor::new(),
            gpu: GpuMonitor::new(),
        }
    }

    pub fn sample(
        &mut self,
        weather: WeatherInfo,
        today_up_bytes: u64,
        today_down_bytes: u64,
    ) -> (SystemSnapshot, u64, u64) {
        let cpu_usage = self.cpu.sample();
        let (mem_usage, mem_used_bytes, mem_total_bytes) = self.memory.sample();
        let (net_up_bps, net_down_bps, up_delta, down_delta) = self.network.sample();
        let gpu_usage = self.gpu.sample();

        let snap = SystemSnapshot {
            cpu_usage,
            gpu_usage,
            mem_usage,
            mem_used_bytes,
            mem_total_bytes,
            net_up_bps,
            net_down_bps,
            today_up_bytes: today_up_bytes.saturating_add(up_delta),
            today_down_bytes: today_down_bytes.saturating_add(down_delta),
            weather,
        };
        (snap, up_delta, down_delta)
    }
}

/// Formats a byte-per-second throughput into a compact string using the selected unit display style.
pub fn format_speed(bytes_per_sec: f64, style: SpeedUnitStyle) -> String {
    let bps = if bytes_per_sec.is_finite() && bytes_per_sec > 0.0 {
        bytes_per_sec
    } else {
        0.0
    };

    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;

    let (num, unit) = if bps >= GB {
        let s = if bps >= 99.95 * GB {
            format!("{:4.0}", bps / GB)
        } else {
            format!("{:4.1}", bps / GB)
        };
        (s, "G")
    } else if bps >= 99.95 * MB {
        (format!("{:4.0}", bps / MB), "M")
    } else if bps >= MB {
        (format!("{:4.1}", bps / MB), "M")
    } else if bps >= 99.95 * KB {
        (format!("{:4.0}", bps / KB), "K")
    } else if bps >= KB {
        (format!("{:4.1}", bps / KB), "K")
    } else {
        (format!("{:4.0}", bps), "B")
    };

    match style {
        SpeedUnitStyle::Full => format!("{num} {unit}/s"),
        SpeedUnitStyle::Short => format!("{num} {unit}"),
        SpeedUnitStyle::None => num,
    }
}

/// Formats a cumulative byte count into a clean human-readable string (e.g. "128.4 MB", "1.42 GB").
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const TB: f64 = 1024.0 * 1024.0 * 1024.0 * 1024.0;

    let b = bytes as f64;
    if b >= TB {
        format!("{:.2} TB", b / TB)
    } else if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_bytes_ranges() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(50 * 1024 * 1024), "50.0 MB");
        assert_eq!(format_bytes(1536 * 1024 * 1024), "1.50 GB");
    }

    #[test]
    fn test_format_speed_ranges() {
        assert_eq!(format_speed(-5.0, SpeedUnitStyle::Full), "   0 B/s");
        assert_eq!(format_speed(f64::NAN, SpeedUnitStyle::Full), "   0 B/s");
        assert_eq!(format_speed(0.0, SpeedUnitStyle::Full), "   0 B/s");
        assert_eq!(format_speed(512.0, SpeedUnitStyle::Full), " 512 B/s");
        assert_eq!(format_speed(1536.0, SpeedUnitStyle::Full), " 1.5 K/s");
        assert_eq!(format_speed(99.96 * 1024.0, SpeedUnitStyle::Full), " 100 K/s");
        assert_eq!(format_speed(256.0 * 1024.0, SpeedUnitStyle::Full), " 256 K/s");
        assert_eq!(format_speed(99.96 * 1024.0 * 1024.0, SpeedUnitStyle::Full), " 100 M/s");
        assert_eq!(format_speed(2.5 * 1024.0 * 1024.0, SpeedUnitStyle::Full), " 2.5 M/s");
        assert_eq!(
            format_speed(1.2 * 1024.0 * 1024.0 * 1024.0, SpeedUnitStyle::Full),
            " 1.2 G/s"
        );

        assert_eq!(format_speed(1536.0, SpeedUnitStyle::Short), " 1.5 K");
        assert_eq!(format_speed(2.5 * 1024.0 * 1024.0, SpeedUnitStyle::Short), " 2.5 M");
        assert_eq!(format_speed(512.0, SpeedUnitStyle::Short), " 512 B");

        assert_eq!(format_speed(1536.0, SpeedUnitStyle::None), " 1.5");
        assert_eq!(format_speed(2.5 * 1024.0 * 1024.0, SpeedUnitStyle::None), " 2.5");
        assert_eq!(format_speed(512.0, SpeedUnitStyle::None), " 512");
    }

    #[test]
    fn test_collector_live_smoke() {
        let mut collector = MetricsCollector::new();
        std::thread::sleep(std::time::Duration::from_millis(250));
        let (snap, _, _) = collector.sample(WeatherInfo::default(), 0, 0);
        assert!((0.0..=100.0).contains(&snap.cpu_usage));
        assert!((0.0..=100.0).contains(&snap.mem_usage));
        assert!(snap.mem_total_bytes > 0);
        assert!(snap.net_up_bps >= 0.0);
        assert!(snap.net_down_bps >= 0.0);
        if let Some(gpu) = snap.gpu_usage {
            assert!((0.0..=100.0).contains(&gpu));
        }
    }
}
