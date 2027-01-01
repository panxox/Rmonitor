use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::Threading::GetSystemTimes;

pub struct CpuMonitor {
    prev_idle: u64,
    prev_kernel: u64,
    prev_user: u64,
    initialized: bool,
}

impl CpuMonitor {
    pub fn new() -> Self {
        let mut monitor = Self {
            prev_idle: 0,
            prev_kernel: 0,
            prev_user: 0,
            initialized: false,
        };
        let _ = monitor.sample();
        monitor
    }

    pub fn sample(&mut self) -> f32 {
        let Some((idle, kernel, user)) = read_system_times() else {
            return 0.0;
        };

        if !self.initialized {
            self.prev_idle = idle;
            self.prev_kernel = kernel;
            self.prev_user = user;
            self.initialized = true;
            return 0.0;
        }

        let usage = compute_cpu_usage(
            (self.prev_idle, self.prev_kernel, self.prev_user),
            (idle, kernel, user),
        );

        self.prev_idle = idle;
        self.prev_kernel = kernel;
        self.prev_user = user;

        usage
    }
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn read_system_times() -> Option<(u64, u64, u64)> {
    let mut idle = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut kernel = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut user = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };

    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    if ok == 0 {
        None
    } else {
        Some((
            filetime_to_u64(idle),
            filetime_to_u64(kernel),
            filetime_to_u64(user),
        ))
    }
}

pub(crate) fn compute_cpu_usage(prev: (u64, u64, u64), curr: (u64, u64, u64)) -> f32 {
    let idle_delta = curr.0.saturating_sub(prev.0);
    let kernel_delta = curr.1.saturating_sub(prev.1);
    let user_delta = curr.2.saturating_sub(prev.2);

    // Note: kernel_delta from GetSystemTimes includes idle_delta.
    let total = kernel_delta.saturating_add(user_delta);
    if total == 0 {
        return 0.0;
    }

    let busy = total.saturating_sub(idle_delta);
    ((busy as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_cpu_usage() {
        assert_eq!(compute_cpu_usage((100, 200, 100), (150, 300, 200)), 75.0);
        assert_eq!(compute_cpu_usage((100, 200, 100), (200, 300, 100)), 0.0);
        assert_eq!(compute_cpu_usage((100, 200, 100), (100, 200, 100)), 0.0);
    }
}
