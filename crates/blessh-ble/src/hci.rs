//! One question to a Bluetooth controller, past BlueZ and the kernel's
//! bookkeeping: its version (HCI Read Local Version Information), over a
//! raw HCI socket. What the kernel and bluetoothd report about an adapter
//! (powered, its address) comes from their memory; a controller that has
//! stopped answering still looks fine there. This command reaches the
//! controller itself.
//!
//! The kernel lets any user send it: it is on the short list of commands
//! that only read. Nothing in the controller changes.

use std::{
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    time::{Duration, Instant},
};

const BTPROTO_HCI: libc::c_int = 1;
const SOL_HCI: libc::c_int = 0;
const HCI_FILTER: libc::c_int = 2;
const HCI_COMMAND_PKT: u8 = 0x01;
const HCI_EVENT_PKT: u8 = 0x04;
const EVT_CMD_COMPLETE: u8 = 0x0e;
/// OGF 0x04 (informational parameters), OCF 0x0001.
const READ_LOCAL_VERSION: u16 = 0x1001;

#[repr(C)]
struct SockaddrHci {
    family: libc::sa_family_t,
    dev: u16,
    channel: u16,
}

#[repr(C)]
struct Filter {
    type_mask: u32,
    event_mask: [u32; 2],
    opcode: u16,
}

/// What a controller says about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version {
    pub hci_version: u8,
    pub hci_revision: u16,
    pub lmp_version: u8,
    pub manufacturer: u16,
    pub lmp_subversion: u16,
}

impl Version {
    /// The Bluetooth specification the HCI version stands for.
    pub fn bluetooth(&self) -> Option<&'static str> {
        Some(match self.hci_version {
            6 => "4.0",
            7 => "4.1",
            8 => "4.2",
            9 => "5.0",
            10 => "5.1",
            11 => "5.2",
            12 => "5.3",
            13 => "5.4",
            14 => "6.0",
            15 => "6.1",
            _ => return None,
        })
    }
}

/// The answer in an HCI packet, if the packet is the Command Complete of
/// Read Local Version Information: the version, or the controller's error.
fn parse(packet: &[u8]) -> Option<io::Result<Version>> {
    let [HCI_EVENT_PKT, EVT_CMD_COMPLETE, _len, _ncmd, lo, hi, status, rest @ ..] = packet else {
        return None;
    };
    if u16::from_le_bytes([*lo, *hi]) != READ_LOCAL_VERSION {
        return None;
    }
    if *status != 0 {
        return Some(Err(io::Error::other(format!(
            "the controller answered with HCI status 0x{status:02x}"
        ))));
    }
    let [hci_version, r0, r1, lmp_version, m0, m1, s0, s1, ..] = rest else {
        return Some(Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "short answer from the controller",
        )));
    };
    Some(Ok(Version {
        hci_version: *hci_version,
        hci_revision: u16::from_le_bytes([*r0, *r1]),
        lmp_version: *lmp_version,
        manufacturer: u16::from_le_bytes([*m0, *m1]),
        lmp_subversion: u16::from_le_bytes([*s0, *s1]),
    }))
}

fn last_error() -> io::Error {
    io::Error::last_os_error()
}

/// Asks the controller of adapter `dev` (0 for hci0) for its version and
/// waits up to `timeout` for the answer. `ErrorKind::TimedOut` means the
/// controller did not answer.
pub fn read_local_version(dev: u16, timeout: Duration) -> io::Result<Version> {
    // SAFETY: a new socket; its descriptor is owned from here on.
    let fd = unsafe {
        let fd = libc::socket(
            libc::AF_BLUETOOTH,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            BTPROTO_HCI,
        );
        if fd < 0 {
            return Err(last_error());
        }
        OwnedFd::from_raw_fd(fd)
    };
    let addr = SockaddrHci {
        family: libc::AF_BLUETOOTH as libc::sa_family_t,
        dev,
        channel: 0,
    };
    // Only the event that answers a command reaches this socket.
    let filter = Filter {
        type_mask: 1 << HCI_EVENT_PKT,
        event_mask: [1 << EVT_CMD_COMPLETE, 0],
        opcode: 0,
    };
    // SAFETY: the structures are valid for the lengths given.
    unsafe {
        if libc::bind(
            fd.as_raw_fd(),
            std::ptr::from_ref(&addr).cast(),
            std::mem::size_of::<SockaddrHci>() as libc::socklen_t,
        ) < 0
        {
            return Err(last_error());
        }
        if libc::setsockopt(
            fd.as_raw_fd(),
            SOL_HCI,
            HCI_FILTER,
            std::ptr::from_ref(&filter).cast(),
            std::mem::size_of::<Filter>() as libc::socklen_t,
        ) < 0
        {
            return Err(last_error());
        }
    }
    let [lo, hi] = READ_LOCAL_VERSION.to_le_bytes();
    let command = [HCI_COMMAND_PKT, lo, hi, 0];
    // SAFETY: writes from a buffer of its length.
    if unsafe { libc::write(fd.as_raw_fd(), command.as_ptr().cast(), command.len()) } < 0 {
        return Err(last_error());
    }
    let deadline = Instant::now() + timeout;
    let mut buf = [0u8; 260];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let mut pfd = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        let ready = unsafe { libc::poll(&mut pfd, 1, left.as_millis() as libc::c_int) };
        if ready < 0 {
            let e = last_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if ready == 0 {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the controller did not answer",
            ));
        }
        // SAFETY: reads into a buffer of its length.
        let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        if n < 0 {
            return Err(last_error());
        }
        if let Some(answer) = parse(&buf[..n as usize]) {
            return answer;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        // Bluetooth 5.4 from a Realtek controller, as a bench adapter sent it.
        let ok = [
            0x04, 0x0e, 0x0c, 0x02, 0x01, 0x10, 0x00, 0x0d, 0x0e, 0x00, 0x0d, 0x5d, 0x00, 0x61,
            0x87,
        ];
        let v = parse(&ok).unwrap().unwrap();
        assert_eq!(
            v,
            Version {
                hci_version: 13,
                hci_revision: 14,
                lmp_version: 13,
                manufacturer: 93,
                lmp_subversion: 0x8761,
            }
        );
        assert_eq!(v.bluetooth(), Some("5.4"));
        // The Command Complete of another command, another event, noise.
        assert!(parse(&[0x04, 0x0e, 0x04, 0x01, 0x03, 0x0c, 0x00]).is_none());
        assert!(parse(&[0x04, 0x0f, 0x04, 0x00, 0x01, 0x01, 0x10]).is_none());
        assert!(parse(&[]).is_none());
        // An error status, a truncated answer.
        assert!(parse(&[0x04, 0x0e, 0x04, 0x01, 0x01, 0x10, 0x0c])
            .unwrap()
            .is_err());
        assert!(
            parse(&[0x04, 0x0e, 0x06, 0x01, 0x01, 0x10, 0x00, 0x0d, 0x0e])
                .unwrap()
                .is_err()
        );
        assert_eq!(
            Version {
                hci_version: 99,
                ..v
            }
            .bluetooth(),
            None
        );
    }
}
