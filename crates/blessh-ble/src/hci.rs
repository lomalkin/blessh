//! Questions to a Bluetooth controller, past BlueZ and the kernel's
//! bookkeeping, over a raw HCI socket: its version (HCI Read Local Version
//! Information) and whether it has the LE Data Length Extension (HCI Read
//! Local Supported Commands). And one to the kernel: whether the controller
//! is on a serial line. What the kernel and bluetoothd report about
//! an adapter (powered, its address) comes from their memory; a controller
//! that has stopped answering still looks fine there. These commands reach
//! the controller itself.
//!
//! The kernel lets any user send them: they are on the short list of
//! commands that only read. Nothing in the controller changes.

use std::{
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    time::{Duration, Instant},
};

const BTPROTO_HCI: libc::c_int = 1;
const SOL_HCI: libc::c_int = 0;
const HCI_FILTER: libc::c_int = 2;
/// _IOR('H', 211, int): what the kernel knows of an adapter.
const HCIGETDEVINFO: u32 = 0x8004_48d3;
/// The bus of a controller on a serial line, in the lower half of
/// `DevInfo::kind`.
const HCI_UART: u8 = 3;
const HCI_COMMAND_PKT: u8 = 0x01;
const HCI_EVENT_PKT: u8 = 0x04;
const EVT_CMD_COMPLETE: u8 = 0x0e;
/// OGF 0x04 (informational parameters), OCF 0x0001.
const READ_LOCAL_VERSION: u16 = 0x1001;
/// OGF 0x04, OCF 0x0002.
const READ_LOCAL_SUPPORTED_COMMANDS: u16 = 0x1002;
/// LE Set Data Length in the supported commands: octet 33, bit 6.
const LE_SET_DATA_LENGTH: (usize, u8) = (33, 1 << 6);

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

/// The kernel's struct hci_dev_info, up to what is read here; the rest is
/// room for what the kernel writes.
#[repr(C)]
struct DevInfo {
    dev: u16,
    name: [u8; 8],
    address: [u8; 6],
    flags: u32,
    /// The bus in bits 0 to 3, the kind of controller above them.
    kind: u8,
    rest: [u8; 107],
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
/// the command `opcode`: its return parameters after the status, or the
/// controller's error.
fn parse(packet: &[u8], opcode: u16) -> Option<io::Result<&[u8]>> {
    let [HCI_EVENT_PKT, EVT_CMD_COMPLETE, _len, _ncmd, lo, hi, status, rest @ ..] = packet else {
        return None;
    };
    if u16::from_le_bytes([*lo, *hi]) != opcode {
        return None;
    }
    if *status != 0 {
        return Some(Err(io::Error::other(format!(
            "the controller answered with HCI status 0x{status:02x}"
        ))));
    }
    Some(Ok(rest))
}

fn short_answer() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "short answer from the controller",
    )
}

/// The version in the return parameters of Read Local Version Information.
fn version(answer: &[u8]) -> io::Result<Version> {
    let [hci_version, r0, r1, lmp_version, m0, m1, s0, s1, ..] = answer else {
        return Err(short_answer());
    };
    Ok(Version {
        hci_version: *hci_version,
        hci_revision: u16::from_le_bytes([*r0, *r1]),
        lmp_version: *lmp_version,
        manufacturer: u16::from_le_bytes([*m0, *m1]),
        lmp_subversion: u16::from_le_bytes([*s0, *s1]),
    })
}

/// Whether the return parameters of Read Local Supported Commands list LE
/// Set Data Length.
fn data_length_extension(answer: &[u8]) -> io::Result<bool> {
    let (octet, bit) = LE_SET_DATA_LENGTH;
    answer
        .get(octet)
        .map(|o| o & bit != 0)
        .ok_or_else(short_answer)
}

/// The number in an adapter's name (0 for hci0), which names it on the
/// HCI socket.
pub fn index(name: &str) -> Option<u16> {
    name.strip_prefix("hci")?.parse().ok()
}

fn last_error() -> io::Error {
    io::Error::last_os_error()
}

/// Asks the controller of adapter `dev` (0 for hci0) for its version and
/// waits up to `timeout` for the answer. `ErrorKind::TimedOut` means the
/// controller did not answer.
pub fn read_local_version(dev: u16, timeout: Duration) -> io::Result<Version> {
    version(&command(dev, READ_LOCAL_VERSION, timeout)?)
}

/// Asks the controller of adapter `dev` whether it has the LE Data Length
/// Extension, with the same wait and errors as `read_local_version`.
///
/// The LE features would say it directly (bit 5), but the kernel refuses
/// LE Read Local Supported Features to a user without privileges. The
/// supported commands it lets anybody read, and a controller with the
/// extension has to list its commands there: LE Set Data Length, which
/// decides here, and with it LE Read and Write Suggested Default Data
/// Length and LE Read Maximum Data Length.
pub fn has_data_length_extension(dev: u16, timeout: Duration) -> io::Result<bool> {
    data_length_extension(&command(dev, READ_LOCAL_SUPPORTED_COMMANDS, timeout)?)
}

/// Whether the controller of adapter `dev` is on a serial line (UART), as
/// the kernel says; the controller is not asked.
pub fn on_serial_line(dev: u16) -> io::Result<bool> {
    let fd = socket()?;
    let mut info = DevInfo {
        dev,
        name: [0; 8],
        address: [0; 6],
        flags: 0,
        kind: 0,
        rest: [0; 107],
    };
    // SAFETY: the structure is longer than what the kernel writes, 92 bytes.
    let r = unsafe {
        libc::ioctl(
            fd.as_raw_fd(),
            HCIGETDEVINFO as _,
            std::ptr::from_mut(&mut info),
        )
    };
    if r < 0 {
        return Err(last_error());
    }
    Ok(is_uart(info.kind))
}

fn is_uart(kind: u8) -> bool {
    kind & 0x0f == HCI_UART
}

/// A raw HCI socket.
fn socket() -> io::Result<OwnedFd> {
    // SAFETY: a new socket; its descriptor is owned from here on.
    unsafe {
        let fd = libc::socket(
            libc::AF_BLUETOOTH,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            BTPROTO_HCI,
        );
        if fd < 0 {
            return Err(last_error());
        }
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

/// Sends the command `opcode`, which takes no parameters, to the
/// controller of adapter `dev` and waits up to `timeout` for its return
/// parameters.
fn command(dev: u16, opcode: u16, timeout: Duration) -> io::Result<Vec<u8>> {
    let fd = socket()?;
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
    let [lo, hi] = opcode.to_le_bytes();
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
        if let Some(answer) = parse(&buf[..n as usize], opcode) {
            return answer.map(<[u8]>::to_vec);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version_in(packet: &[u8]) -> Option<io::Result<Version>> {
        parse(packet, READ_LOCAL_VERSION).map(|a| a.and_then(version))
    }

    #[test]
    fn answers() {
        // Bluetooth 5.4 from a Realtek controller, as a bench adapter sent it.
        let ok = [
            0x04, 0x0e, 0x0c, 0x02, 0x01, 0x10, 0x00, 0x0d, 0x0e, 0x00, 0x0d, 0x5d, 0x00, 0x61,
            0x87,
        ];
        let v = version_in(&ok).unwrap().unwrap();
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
        assert!(version_in(&[0x04, 0x0e, 0x04, 0x01, 0x03, 0x0c, 0x00]).is_none());
        assert!(version_in(&[0x04, 0x0f, 0x04, 0x00, 0x01, 0x01, 0x10]).is_none());
        assert!(version_in(&[]).is_none());
        // An error status, a truncated answer.
        assert!(version_in(&[0x04, 0x0e, 0x04, 0x01, 0x01, 0x10, 0x0c])
            .unwrap()
            .is_err());
        assert!(
            version_in(&[0x04, 0x0e, 0x06, 0x01, 0x01, 0x10, 0x00, 0x0d, 0x0e])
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

    /// The Command Complete of Read Local Supported Commands with the 64
    /// octets given in hex.
    fn supported_commands(octets: &str) -> Vec<u8> {
        let mut packet = vec![0x04, 0x0e, 0x44, 0x01, 0x02, 0x10, 0x00];
        packet.extend(
            (0..octets.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&octets[i..i + 2], 16).expect("hex")),
        );
        assert_eq!(packet.len(), 7 + 64);
        packet
    }

    fn extension_in(packet: &[u8]) -> Option<io::Result<bool>> {
        parse(packet, READ_LOCAL_SUPPORTED_COMMANDS).map(|a| a.and_then(data_length_extension))
    }

    #[test]
    fn data_length_extension_from_supported_commands() {
        // Answers of real controllers, whose LE features agreed (bit 5).
        // Bluetooth 5.4, with the extension.
        let with = supported_commands(
            "fffffb03ccffffff3ffffc9ff30fe8fe3ff78fff1c00000061f7ffff7f200000\
             fec0f9ffffffffe7ffebffffff1d000000000000000000000000000000000000",
        );
        assert!(extension_in(&with).unwrap().unwrap());
        // Bluetooth 5.0, with the extension.
        let with = supported_commands(
            "ffffff03ccffefffffffec1ff20fe8fe3ff78fff1c00040061f7ffff7ff8ffff\
             ffff070800000000000800000000000000000000000000000000000000000000",
        );
        assert!(extension_in(&with).unwrap().unwrap());
        // Bluetooth 4.2, without it.
        let without = supported_commands(
            "ffffff03ccffefffffffec1ff20fe8fe3ff78fff1c00040061f7ffff7fe0ffff\
             ff3f000000008000000800000000000000000000000000000000000000000000",
        );
        assert!(!extension_in(&without).unwrap().unwrap());
        // The answer to another command, an error status, a truncated answer.
        assert!(extension_in(&[0x04, 0x0e, 0x04, 0x01, 0x01, 0x10, 0x00]).is_none());
        assert!(extension_in(&[0x04, 0x0e, 0x04, 0x01, 0x02, 0x10, 0x01])
            .unwrap()
            .is_err());
        assert!(extension_in(&with[..7 + 33]).unwrap().is_err());
    }

    /// `DevInfo` as the kernel lays it out, and the bus in it.
    #[test]
    fn the_bus_of_an_adapter() {
        assert_eq!(std::mem::offset_of!(DevInfo, flags), 16);
        assert_eq!(std::mem::offset_of!(DevInfo, kind), 20);
        assert!(std::mem::size_of::<DevInfo>() >= 92);
        assert!(is_uart(0x03));
        // An AMP controller on a serial line; virtual, USB, SDIO, SPI.
        assert!(is_uart(0x13));
        for kind in [0x00, 0x01, 0x06, 0x07, 0x30] {
            assert!(!is_uart(kind), "{kind:#x}");
        }
        assert!(on_serial_line(u16::MAX - 1).is_err());
    }

    #[test]
    fn adapter_index() {
        assert_eq!(index("hci0"), Some(0));
        assert_eq!(index("hci12"), Some(12));
        assert_eq!(index("hci"), None);
        assert_eq!(index("usb0"), None);
    }
}
