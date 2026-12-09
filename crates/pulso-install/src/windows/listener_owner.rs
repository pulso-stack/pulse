//! Who listens on a loopback TCP port: `GetExtendedTcpTable` (IPv4 listeners with their pid)
//! + `QueryFullProcessImageNameW`. Used to decide whether an adb server is Pulso's own.

use std::ffi::c_void;
use std::path::PathBuf;

use pulso_adb::owner::{ListenerOwner, PortOwner};

use super::ffi::{self, Handle};

/// Bytes of one `MIB_TCPROW_OWNER_PID` (six DWORDs).
const ROW_BYTES: usize = 24;
/// Largest table accepted, in bytes.
const MAX_TABLE_BYTES: usize = 16 * 1024 * 1024;

/// The lookup of this OS.
pub struct TcpTableOwner;

/// One IPv4 listener: local address (as in memory, network order), port, pid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Listener {
    address: [u8; 4],
    port: u16,
    pid: u32,
}

/// Reads the IPv4 listener table, or `None` when the call fails.
fn listeners() -> Option<Vec<Listener>> {
    let mut size: u32 = 0;
    for _ in 0..4 {
        // u32 storage keeps the table 4-byte aligned, as the API expects.
        let words = usize::try_from(size).ok()?.div_ceil(4).max(1);
        if words * 4 > MAX_TABLE_BYTES {
            return None;
        }
        let mut table = vec![0u32; words];
        let mut capacity = u32::try_from(words * 4).ok()?;
        // SAFETY: `table` holds `capacity` bytes and outlives the call; the API writes at most
        // `capacity` bytes, or none and the needed size when the buffer is too small.
        let status = unsafe {
            ffi::GetExtendedTcpTable(
                table.as_mut_ptr().cast::<c_void>(),
                &mut capacity,
                0,
                ffi::AF_INET,
                ffi::TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        match status {
            ffi::NO_ERROR => return Some(parse(&table)),
            ffi::ERROR_INSUFFICIENT_BUFFER => size = capacity,
            _ => return None,
        }
    }
    None
}

/// Parses a `MIB_TCPTABLE_OWNER_PID`: the row count, then rows of six DWORDs
/// (state, local address, local port, remote address, remote port, pid).
fn parse(table: &[u32]) -> Vec<Listener> {
    let Some(&count) = table.first() else {
        return Vec::new();
    };
    let available = (table.len().saturating_sub(1) * 4) / ROW_BYTES;
    let count = usize::try_from(count).unwrap_or(0).min(available);
    (0..count)
        .map(|index| {
            let row = &table[1 + index * 6..1 + index * 6 + 6];
            // The port is in network byte order in the low 16 bits of the DWORD as stored.
            let port_bytes = row[2].to_ne_bytes();
            Listener {
                address: row[1].to_ne_bytes(),
                port: u16::from_be_bytes([port_bytes[0], port_bytes[1]]),
                pid: row[5],
            }
        })
        .collect()
}

/// A listener that `127.0.0.1:<port>` reaches: bound to loopback or to any address.
fn reaches_loopback(listener: &Listener) -> bool {
    listener.address == [0, 0, 0, 0] || listener.address[0] == 127
}

/// Full path of a process's executable, when it can be read.
fn process_path(pid: u32) -> Option<PathBuf> {
    // SAFETY: plain call; a returned handle is closed below exactly once.
    let process: Handle =
        unsafe { ffi::OpenProcess(ffi::PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let mut buffer = vec![0u16; 32 * 1024];
    let mut size = u32::try_from(buffer.len()).ok()?;
    // SAFETY: `buffer` holds `size` UTF-16 units; the API writes at most that many and sets
    // `size` to the length written (without the terminator). The handle is valid.
    let ok = unsafe { ffi::QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut size) };
    // SAFETY: closes the handle opened above, once.
    unsafe {
        ffi::CloseHandle(process);
    }
    if ok == 0 {
        return None;
    }
    let length = usize::try_from(size).ok()?.min(buffer.len());
    Some(PathBuf::from(String::from_utf16_lossy(&buffer[..length])))
}

impl ListenerOwner for TcpTableOwner {
    fn owner_of(&self, port: u16) -> PortOwner {
        let Some(table) = listeners() else {
            return PortOwner::Unknown;
        };
        match table
            .iter()
            .find(|listener| listener.port == port && reaches_loopback(listener))
        {
            None => PortOwner::Nobody,
            Some(listener) => PortOwner::Process {
                pid: listener.pid,
                path: process_path(listener.pid),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rows() {
        // One row: LISTEN (2), 127.0.0.1, port 5037, pid 4242.
        let address = u32::from_ne_bytes([127, 0, 0, 1]);
        let port = u32::from_ne_bytes([0x13, 0xAD, 0, 0]);
        let table = [1, 2, address, port, 0, 0, 4242];
        let rows = parse(&table);
        assert_eq!(
            rows,
            vec![Listener {
                address: [127, 0, 0, 1],
                port: 5037,
                pid: 4242
            }]
        );
        assert!(reaches_loopback(&rows[0]));
        // A row count larger than the buffer is bounded.
        assert_eq!(parse(&[9, 2, address, port, 0, 0, 1]).len(), 1);
        assert!(parse(&[]).is_empty());
    }

    #[test]
    fn own_listener_is_found() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        match TcpTableOwner.owner_of(port) {
            PortOwner::Process { pid, path } => {
                assert_eq!(pid, std::process::id());
                assert!(path.is_some());
            }
            other => panic!("expected this process, got {other:?}"),
        }
        drop(listener);
    }
}
