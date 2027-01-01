use std::collections::HashMap;
use std::ptr;
use windows_sys::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW, PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W,
    PDH_FMT_DOUBLE, PDH_MORE_DATA,
};

type PdhHandle = isize;

pub struct GpuMonitor {
    query: PdhHandle,
    counter: PdhHandle,
    ready: bool,
    engine_totals: HashMap<u64, f64>,
}

impl GpuMonitor {
    pub fn new() -> Self {
        let mut query: PdhHandle = 0;
        let mut counter: PdhHandle = 0;

        let opened = unsafe { PdhOpenQueryW(ptr::null(), 0, &mut query) };
        if opened != 0 || query == 0 {
            return Self {
                query: 0,
                counter: 0,
                ready: false,
                engine_totals: HashMap::new(),
            };
        }

        let path: Vec<u16> = "\\GPU Engine(*)\\Utilization Percentage\0"
            .encode_utf16()
            .collect();
        let added = unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) };
        if added != 0 || counter == 0 {
            unsafe { PdhCloseQuery(query) };
            return Self {
                query: 0,
                counter: 0,
                ready: false,
                engine_totals: HashMap::new(),
            };
        }

        // Prime initial PDH sample
        unsafe { PdhCollectQueryData(query) };

        Self {
            query,
            counter,
            ready: true,
            engine_totals: HashMap::with_capacity(64),
        }
    }

    pub fn sample(&mut self) -> Option<f32> {
        if !self.ready {
            return None;
        }

        let status = unsafe { PdhCollectQueryData(self.query) };
        if status != 0 {
            return None;
        }

        let mut buffer_size: u32 = 0;
        let mut item_count: u32 = 0;

        let res = unsafe {
            PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut buffer_size,
                &mut item_count,
                ptr::null_mut(),
            )
        };

        if res != PDH_MORE_DATA as u32 || buffer_size == 0 || item_count == 0 {
            return None;
        }

        // Allocate as Vec<u64> to guarantee 8-byte alignment for PDH_FMT_COUNTERVALUE_ITEM_W.
        let mut aligned_buf = vec![0u64; (buffer_size as usize).div_ceil(8)];
        let items_ptr = aligned_buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;

        let res = unsafe {
            PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut buffer_size,
                &mut item_count,
                items_ptr,
            )
        };
        if res != 0 {
            return None;
        }

        let items = unsafe { std::slice::from_raw_parts(items_ptr, item_count as usize) };

        self.engine_totals.clear();

        // Group utilization by (adapter luid + engine type) via zero-allocation UTF-16 FNV-1a hash
        // and take the max engine utilization, matching Windows Task Manager's overall GPU usage.
        for item in items {
            let cstatus = item.FmtValue.CStatus;
            if cstatus != PDH_CSTATUS_VALID_DATA && cstatus != PDH_CSTATUS_NEW_DATA {
                continue;
            }
            let val = unsafe { item.FmtValue.Anonymous.doubleValue };
            if !val.is_finite() || val < 0.0 {
                continue;
            }

            let wide = unsafe { wide_slice(item.szName) };
            let key = hash_engine_key(wide);
            *self.engine_totals.entry(key).or_insert(0.0) += val;
        }

        let max_usage = self
            .engine_totals
            .values()
            .copied()
            .fold(0.0_f64, f64::max)
            .clamp(0.0, 100.0);

        Some(max_usage as f32)
    }
}

impl Drop for GpuMonitor {
    fn drop(&mut self) {
        if self.query != 0 {
            unsafe {
                PdhCloseQuery(self.query);
            }
            self.query = 0;
        }
    }
}

unsafe fn wide_slice<'a>(ptr: *const u16) -> &'a [u16] {
    if ptr.is_null() {
        return &[];
    }
    let mut len = 0usize;
    while *ptr.add(len) != 0 {
        len += 1;
    }
    std::slice::from_raw_parts(ptr, len)
}

/// Computes an FNV-1a 64-bit hash of the substring starting at "luid_" in a UTF-16 PDH instance name.
fn hash_engine_key(wide: &[u16]) -> u64 {
    const LUID_PAT: [u16; 5] = [b'l' as u16, b'u' as u16, b'i' as u16, b'd' as u16, b'_' as u16];
    let slice = wide
        .windows(LUID_PAT.len())
        .position(|w| w == LUID_PAT)
        .map_or(wide, |pos| &wide[pos..]);

    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &unit in slice {
        hash ^= unit as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hash_engine_key_ignores_pid() {
        let a: Vec<u16> = "pid_1234_luid_0x0_0x1234_phys_0_eng_0_engtype_3D"
            .encode_utf16()
            .collect();
        let b: Vec<u16> = "pid_9876_luid_0x0_0x1234_phys_0_eng_0_engtype_3D"
            .encode_utf16()
            .collect();
        let c: Vec<u16> = "pid_9876_luid_0x0_0x1234_phys_0_eng_1_engtype_Copy"
            .encode_utf16()
            .collect();
        assert_eq!(hash_engine_key(&a), hash_engine_key(&b));
        assert_ne!(hash_engine_key(&a), hash_engine_key(&c));
    }
}
