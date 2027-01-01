use std::ptr;
use std::time::Instant;
use windows_sys::Win32::Foundation::NO_ERROR;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL, MIB_IF_TABLE2,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;

pub struct NetworkMonitor {
    prev_in: u64,
    prev_out: u64,
    prev_time: Instant,
    initialized: bool,
}

impl NetworkMonitor {
    pub fn new() -> Self {
        let mut monitor = Self {
            prev_in: 0,
            prev_out: 0,
            prev_time: Instant::now(),
            initialized: false,
        };
        let _ = monitor.sample();
        monitor
    }

    /// Returns (upload_bytes_per_sec, download_bytes_per_sec, upload_delta_bytes, download_delta_bytes).
    pub fn sample(&mut self) -> (f64, f64, u64, u64) {
        let now = Instant::now();
        let Some((total_in, total_out)) = read_total_octets() else {
            return (0.0, 0.0, 0, 0);
        };

        if !self.initialized {
            self.prev_in = total_in;
            self.prev_out = total_out;
            self.prev_time = now;
            self.initialized = true;
            return (0.0, 0.0, 0, 0);
        }

        let elapsed = now.duration_since(self.prev_time).as_secs_f64();
        let delta_in = total_in.saturating_sub(self.prev_in);
        let delta_out = total_out.saturating_sub(self.prev_out);
        let (up_bps, down_bps) = compute_speed_bps(
            (self.prev_in, self.prev_out),
            (total_in, total_out),
            elapsed,
        );

        self.prev_in = total_in;
        self.prev_out = total_out;
        self.prev_time = now;

        (up_bps, down_bps, delta_out, delta_in)
    }
}

pub(crate) fn compute_speed_bps(
    prev: (u64, u64),
    curr: (u64, u64),
    elapsed_secs: f64,
) -> (f64, f64) {
    if !elapsed_secs.is_finite() || elapsed_secs <= 0.001 {
        return (0.0, 0.0);
    }
    let delta_in = curr.0.saturating_sub(prev.0);
    let delta_out = curr.1.saturating_sub(prev.1);
    (delta_out as f64 / elapsed_secs, delta_in as f64 / elapsed_secs)
}

fn read_total_octets() -> Option<(u64, u64)> {
    let mut table_ptr: *mut MIB_IF_TABLE2 = ptr::null_mut();
    let status = unsafe { GetIfTable2(&mut table_ptr) };
    if status != NO_ERROR || table_ptr.is_null() {
        return None;
    }

    let result = unsafe {
        let num_entries = (*table_ptr).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table_ptr).Table.as_ptr(), num_entries);

        let mut hw_in: u64 = 0;
        let mut hw_out: u64 = 0;
        let mut hw_count: usize = 0;

        let mut fallback_in: u64 = 0;
        let mut fallback_out: u64 = 0;

        for row in rows {
            if row.OperStatus != IfOperStatusUp {
                continue;
            }
            if row.Type == IF_TYPE_SOFTWARE_LOOPBACK || row.Type == IF_TYPE_TUNNEL {
                continue;
            }
            // Bit 1 of InterfaceAndOperStatusFlags is FilterInterface; exclude filter drivers to prevent double-counting.
            let flags = row.InterfaceAndOperStatusFlags._bitfield;
            let is_filter = (flags & 0x02) != 0;
            if is_filter {
                continue;
            }

            let is_hardware = (flags & 0x01) != 0;
            if is_hardware {
                hw_count += 1;
                hw_in = hw_in.saturating_add(row.InOctets);
                hw_out = hw_out.saturating_add(row.OutOctets);
            } else {
                fallback_in = fallback_in.saturating_add(row.InOctets);
                fallback_out = fallback_out.saturating_add(row.OutOctets);
            }
        }

        if hw_count > 0 {
            (hw_in, hw_out)
        } else {
            (fallback_in, fallback_out)
        }
    };

    unsafe {
        FreeMibTable(table_ptr as *const _);
    }

    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compute_speed_bps() {
        assert_eq!(compute_speed_bps((1000, 500), (3000, 1500), 2.0), (500.0, 1000.0));
        // Counter reset / wrap should saturate to 0 rather than underflow.
        assert_eq!(compute_speed_bps((5000, 5000), (1000, 1000), 1.0), (0.0, 0.0));
        // Too-short elapsed interval returns 0.
        assert_eq!(compute_speed_bps((0, 0), (1000, 1000), 0.0), (0.0, 0.0));
    }
}
