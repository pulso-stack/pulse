//! Generic GPU path: English PDH counters "GPU Engine" and "GPU Adapter Memory".
//!
//! `PdhAddEnglishCounterW` takes the English counter paths on every display language (v0's
//! CIM classes had the same property; `Get-Counter` paths would be localised on pt-BR).
//! The values are aggregated by `parse::gpu_from_counters` (usage + memUsed of the adapter
//! with the most dedicated memory). A PDH query is not `Send`: it lives on the GPU thread.

use std::slice;

use pulso_core::model::Gpu;
use windows::Win32::System::Performance::{
    PDH_FMT, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW,
};
use windows::core::{PCWSTR, w};

use super::parse;

/// `PDH_FMT_DOUBLE`, `PDH_FMT_LARGE`, `PDH_FMT_NOCAP100` (pdh.h).
const FMT_DOUBLE: u32 = 0x0000_0200;
const FMT_LARGE: u32 = 0x0000_0400;
const FMT_NOCAP100: u32 = 0x0000_8000;
/// `PDH_CSTATUS_VALID_DATA` and `PDH_CSTATUS_NEW_DATA`: the two usable item states.
const CSTATUS_VALID_DATA: u32 = 0;
const CSTATUS_NEW_DATA: u32 = 1;
/// Retries when instances appear between the size query and the read.
const ARRAY_ATTEMPTS: usize = 3;

/// An open PDH query with the two wildcard GPU counters.
pub struct PdhGpu {
    query: PDH_HQUERY,
    engine: PDH_HCOUNTER,
    memory: PDH_HCOUNTER,
}

impl PdhGpu {
    /// Opens the query. Fails when the counter sets do not exist (no WDDM GPU counters, as
    /// on most CI runners): the caller then reports `gpu: null`.
    pub fn open() -> Result<Self, u32> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: a null data source means real-time data; `query` is a valid out pointer.
        let status = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &raw mut query) };
        if status != 0 {
            return Err(status);
        }
        // From here on, dropping `opened` closes the query on every error path.
        let mut opened = Self {
            query,
            engine: PDH_HCOUNTER::default(),
            memory: PDH_HCOUNTER::default(),
        };
        let engine_path = w!("\\GPU Engine(*)\\Utilization Percentage");
        // SAFETY: the query is open; the path is a static NUL-terminated string; the out
        // pointer is a field of `opened`, alive for the call.
        let status =
            unsafe { PdhAddEnglishCounterW(opened.query, engine_path, 0, &raw mut opened.engine) };
        if status != 0 {
            return Err(status);
        }
        let memory_path = w!("\\GPU Adapter Memory(*)\\Dedicated Usage");
        // SAFETY: as above.
        let status =
            unsafe { PdhAddEnglishCounterW(opened.query, memory_path, 0, &raw mut opened.memory) };
        if status != 0 {
            return Err(status);
        }
        // The first collection is the baseline of the utilization rate.
        // SAFETY: the query is open and owns both counters.
        let _baseline = unsafe { PdhCollectQueryData(opened.query) };
        Ok(opened)
    }

    /// Collects the counters and returns the GPU sample (usage + memUsed), or `Ok(None)` when
    /// the values could not be read or no adapter reports memory.
    ///
    /// `Err(status)` only when `PdhCollectQueryData` itself fails: the query is then
    /// considered broken (driver update or reset, provider restart) and the caller should
    /// drop it and open a new one later.
    pub fn read(&mut self) -> Result<Option<Gpu>, u32> {
        // SAFETY: the query is open and owns both counters.
        let status = unsafe { PdhCollectQueryData(self.query) };
        if status != 0 {
            log::debug!("GPU counters: collect failed with {status:#x}");
            return Err(status);
        }
        let memory = read_array(self.memory, FMT_LARGE, |item| {
            // SAFETY: the item was formatted with PDH_FMT_LARGE, so `largeValue` is the
            // initialised member of the union.
            let value = unsafe { item.FmtValue.Anonymous.largeValue };
            u64::try_from(value).ok()
        });
        let memory = match memory {
            Ok(memory) => memory,
            Err(status) => {
                log::debug!("GPU counters: memory read failed with {status:#x}");
                return Ok(None);
            }
        };
        let engines = read_array(self.engine, FMT_DOUBLE | FMT_NOCAP100, |item| {
            // SAFETY: the item was formatted with PDH_FMT_DOUBLE, so `doubleValue` is the
            // initialised member of the union.
            let value = unsafe { item.FmtValue.Anonymous.doubleValue };
            value.is_finite().then_some(value)
        });
        if let Err(status) = &engines {
            log::debug!("GPU counters: engine read failed with {status:#x}");
        }
        Ok(parse::gpu_from_counters(engines.ok().as_deref(), &memory))
    }
}

impl Drop for PdhGpu {
    fn drop(&mut self) {
        // SAFETY: the query was opened by PdhOpenQueryW and is closed once (this also frees
        // its counters).
        let _closed = unsafe { PdhCloseQuery(self.query) };
    }
}

/// Every instance of a wildcard counter with a usable value, as (instance name, value).
fn read_array<T>(
    counter: PDH_HCOUNTER,
    format: u32,
    value_of: impl Fn(&PDH_FMT_COUNTERVALUE_ITEM_W) -> Option<T>,
) -> Result<Vec<(String, T)>, u32> {
    for _ in 0..ARRAY_ATTEMPTS {
        let mut size: u32 = 0;
        let mut count: u32 = 0;
        // SAFETY: size query: no buffer, both out pointers are live locals.
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT(format),
                &raw mut size,
                &raw mut count,
                None,
            )
        };
        if status == 0 {
            return Ok(Vec::new());
        }
        if status != PDH_MORE_DATA {
            return Err(status);
        }
        // u64 storage keeps the 8-byte alignment of the items (they hold f64 / i64 values).
        let bytes = usize::try_from(size).map_err(|_| PDH_MORE_DATA)?;
        let mut buffer = vec![0u64; bytes.div_ceil(8).max(1)];
        // SAFETY: `buffer` is writable for at least `size` bytes, suitably aligned for
        // PDH_FMT_COUNTERVALUE_ITEM_W, and outlives the call; `size`/`count` are live locals.
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT(format),
                &raw mut size,
                &raw mut count,
                Some(buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>()),
            )
        };
        if status == PDH_MORE_DATA {
            continue;
        }
        if status != 0 {
            return Err(status);
        }
        let count = usize::try_from(count).unwrap_or(0);
        let capacity = buffer.len() * 8 / size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        // SAFETY: PDH wrote `count` items at the start of `buffer` (never more than fit: it
        // fails with PDH_MORE_DATA instead); `min` keeps the slice inside the buffer anyway.
        let items = unsafe {
            slice::from_raw_parts(
                buffer.as_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(),
                count.min(capacity),
            )
        };
        let mut values = Vec::with_capacity(items.len());
        for item in items {
            let status = item.FmtValue.CStatus;
            if status != CSTATUS_VALID_DATA && status != CSTATUS_NEW_DATA {
                continue;
            }
            // SAFETY: szName points to a NUL-terminated name stored inside `buffer`, which is
            // still alive here.
            let Ok(name) = (unsafe { item.szName.to_string() }) else {
                continue;
            };
            if let Some(value) = value_of(item) {
                values.push((name, value));
            }
        }
        return Ok(values);
    }
    Err(PDH_MORE_DATA)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::Duration;

    /// On a machine without GPU counters `open` fails cleanly; with them, reads give either
    /// nothing or a sample that respects the contract.
    #[test]
    fn counters_are_missing_or_give_a_valid_sample() {
        let Ok(mut gpu) = PdhGpu::open() else {
            return;
        };
        for _ in 0..2 {
            thread::sleep(Duration::from_millis(500));
            if let Ok(Some(sample)) = gpu.read() {
                assert_eq!(
                    (sample.name.as_deref(), sample.temp, sample.mem_total),
                    (None, None, None)
                );
                if let Some(usage) = sample.usage {
                    assert!((0.0..=100.0).contains(&usage), "{usage}");
                }
                assert!(sample.mem_used.is_some());
            }
        }
    }
}
