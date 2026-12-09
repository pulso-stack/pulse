//! Network throughput: `GetIfTable2`, physical + connected + up interfaces only (structural
//! filter in `parse::counts_for_traffic`, instead of v0's adapter-name regex).

use std::mem::{self, MaybeUninit};
use std::ptr::NonNull;
use std::slice;
use std::time::Instant;

use pulso_core::model::Net;
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, MIB_IF_ROW2, MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::{IfOperStatusUp, MediaConnectStateConnected};

use super::parse::{self, IfCounters, IfFlags};

/// More interface rows than any real machine reports; a larger count means a corrupt table.
const MAX_ROWS: usize = 4096;

/// Turns cumulative byte counters into bytes per second between two calls.
#[derive(Debug, Default)]
pub struct NetMeter {
    last: Option<(Instant, Vec<IfCounters>)>,
}

impl NetMeter {
    /// A meter with no previous reading.
    pub fn new() -> Self {
        Self::default()
    }

    /// Throughput since the previous successful call (0 on the first one).
    pub fn read(&mut self) -> Result<Net, String> {
        let rows = counted_interfaces()?;
        let now = Instant::now();
        let net = match &self.last {
            Some((at, previous)) => {
                parse::net_rates(previous, &rows, now.saturating_duration_since(*at))
            }
            None => Net { down: 0, up: 0 },
        };
        self.last = Some((now, rows));
        Ok(net)
    }
}

/// Byte counters of the interfaces whose traffic counts.
pub fn counted_interfaces() -> Result<Vec<IfCounters>, String> {
    let mut out = MaybeUninit::<*mut MIB_IF_TABLE2>::uninit();
    // SAFETY: `out` is a valid out pointer; on success Windows stores a table that must be
    // released with FreeMibTable, which happens below on every path that has one.
    let status = unsafe { GetIfTable2(out.as_mut_ptr()) };
    if status.is_err() {
        return Err(format!(
            "could not read the network interfaces (error {})",
            status.0
        ));
    }
    // SAFETY: GetIfTable2 succeeded, so it wrote the out pointer.
    let Some(table) = NonNull::new(unsafe { out.assume_init() }) else {
        return Err("could not read the network interfaces (no table)".to_owned());
    };
    let table = table.as_ptr();
    // SAFETY: GetIfTable2 succeeded and `table` is non-null, so it points to one allocation
    // holding the MIB_IF_TABLE2 header followed by `NumEntries` rows (the declared
    // `Table: [MIB_IF_ROW2; 1]` is a C flexible array). The first row is located by byte
    // offset from the allocation start, never through the one-element array, so the slice
    // stays inside the allocation for every row Windows wrote. A count above MAX_ROWS is
    // treated as corrupt and read as empty.
    let rows: &[MIB_IF_ROW2] = unsafe {
        let count = usize::try_from((&raw const (*table).NumEntries).read()).unwrap_or(0);
        if count == 0 || count > MAX_ROWS {
            &[]
        } else {
            let first = table
                .cast::<u8>()
                .add(mem::offset_of!(MIB_IF_TABLE2, Table))
                .cast::<MIB_IF_ROW2>();
            slice::from_raw_parts(first, count)
        }
    };
    let counted = rows
        .iter()
        .filter(|row| {
            let flags = IfFlags::from_bits(
                row.InterfaceAndOperStatusFlags._bitfield,
                row.OperStatus == IfOperStatusUp,
                row.MediaConnectState == MediaConnectStateConnected,
            );
            parse::counts_for_traffic(&flags)
        })
        .map(|row| IfCounters {
            index: row.InterfaceIndex,
            received: row.InOctets,
            sent: row.OutOctets,
        })
        .collect();
    // SAFETY: `table` came from GetIfTable2 and is freed exactly once; `rows` is not used after.
    unsafe { FreeMibTable(table.cast_const().cast()) };
    Ok(counted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_interface_table_can_be_read_twice() {
        let mut meter = NetMeter::new();
        assert_eq!(meter.read().unwrap(), Net { down: 0, up: 0 });
        std::thread::sleep(std::time::Duration::from_millis(300));
        meter.read().unwrap();
    }
}
