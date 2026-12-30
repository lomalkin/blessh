//! BlueZ specifics shared by the server and the client: BleStream packet
//! transports over the GATT characteristic sockets, L2CAP
//! connection-oriented channels (LE CoC) through the kernel, and a direct
//! LE link with a minimal ATT client for reading the server's INFO without
//! bluetoothd's GATT client.

use std::{
    io,
    os::fd::{AsRawFd, RawFd},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use blessh_core::{
    bridge::{PacketRx, PacketTx},
    protocol::{INFO_UUID, SERVICE_UUID},
};
use bluer::{
    gatt::{CharacteristicReader, CharacteristicWriter},
    l2cap::{Security, SecurityLevel, SeqPacket, Socket, SocketAddr, Stream, StreamListener},
    Address, AddressType,
};
use log::debug;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// Packets the peer writes to the RX characteristic (AcquireWrite socket).
pub struct GattRx(pub CharacteristicReader);

impl PacketRx for GattRx {
    async fn recv(&mut self) -> io::Result<Vec<u8>> {
        self.0.recv().await
    }
}

/// Notifications sent through the TX characteristic (AcquireNotify socket).
#[derive(Clone)]
pub struct GattTx(pub Arc<CharacteristicWriter>);

impl PacketTx for GattTx {
    async fn send(&mut self, pkt: &[u8]) -> io::Result<()> {
        self.0.send(pkt).await
    }
}

/// L2CAP channels are as unprotected as the GATT characteristics: SSH
/// provides confidentiality and authentication, so no pairing is needed.
fn no_security() -> Security {
    Security {
        level: SecurityLevel::Low,
        key_size: 0,
    }
}

/// Listens for LE connection-oriented channels on the adapter with address
/// `local`; the kernel assigns a dynamic PSM (`local_addr().psm`).
pub async fn l2cap_listen(
    local: Address,
    recv_mtu: u16,
    backlog: u32,
) -> io::Result<StreamListener> {
    let sock = Socket::<Stream>::new_stream()?;
    sock.set_security(no_security())?;
    sock.set_recv_mtu(recv_mtu)?;
    sock.bind(SocketAddr::new(local, AddressType::LePublic, 0))?;
    sock.listen(backlog)
}

/// An open L2CAP channel: bluer's stream, except that reading it ends when
/// the channel is closed without an error.
///
/// The kernel closes a channel itself when the data on it is malformed, for
/// example after a lost packet, and then leaves no error on the socket and
/// no end of file: `recv` says EAGAIN for ever while poll reports a hang-up,
/// and bluer's stream reads again and again at full CPU.
pub struct Channel(Stream);

impl Channel {
    pub fn new(stream: Stream) -> Self {
        Self(stream)
    }

    /// The MTU for sending.
    pub fn send_mtu(&self) -> io::Result<u16> {
        self.0.as_ref().send_mtu()
    }
}

impl AsyncRead for Channel {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        // bluer's loop comes back here as well: tokio's budget for one task
        // ends it after some rounds.
        let read = Pin::new(&mut self.0).poll_read(cx, buf);
        let fd = self.0.as_raw_fd();
        if read.is_ready() || !hung_up(fd) {
            return read;
        }
        // Nothing arrives after a hang-up, so what this finds is final: data
        // or an error that came just now, or nothing, which is the end. A
        // write gets ENOTCONN from the kernel then.
        Poll::Ready(match recv_now(fd, buf) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                Err(io::Error::from_raw_os_error(libc::ENOTCONN))
            }
            r => r,
        })
    }
}

impl AsyncWrite for Channel {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

/// Whether poll reports a hang-up of the socket now.
fn hung_up(fd: RawFd) -> bool {
    let mut p = libc::pollfd {
        fd,
        events: 0,
        revents: 0,
    };
    // SAFETY: one valid pollfd; a timeout of 0 does not wait.
    let r = unsafe { libc::poll(&mut p, 1, 0) };
    r > 0 && p.revents & libc::POLLHUP != 0
}

/// Reads what the socket has, without waiting.
fn recv_now(fd: RawFd, buf: &mut ReadBuf<'_>) -> io::Result<()> {
    let free = buf.initialize_unfilled();
    // SAFETY: the pointer is valid for the given length.
    let n = unsafe { libc::recv(fd, free.as_mut_ptr().cast(), free.len(), libc::MSG_DONTWAIT) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    buf.advance(n as usize);
    Ok(())
}

/// Opens a channel to `peer` from the adapter with address `local` and waits
/// until it is connected: bluer's connect returns while the connection is
/// still in progress (SO_ERROR is 0 then as well), so readiness is checked
/// through the send MTU, which the kernel knows only once connected.
pub async fn l2cap_connect(
    local: Address,
    peer: Address,
    peer_type: AddressType,
    psm: u16,
    recv_mtu: u16,
    timeout: Duration,
) -> io::Result<Channel> {
    let sock = Socket::<Stream>::new_stream()?;
    sock.set_security(no_security())?;
    sock.set_recv_mtu(recv_mtu)?;
    sock.bind(SocketAddr::new(local, AddressType::LePublic, 0))?;
    let connect = async {
        let stream = sock.connect(SocketAddr::new(peer, peer_type, psm)).await?;
        wait_connected(stream.as_ref().as_raw_fd(), || {
            stream.as_ref().send_mtu().is_ok()
        })
        .await?;
        Ok::<_, io::Error>(Channel::new(stream))
    };
    tokio::time::timeout(timeout, connect)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "L2CAP connect timed out"))?
}

/// Waits until the socket is connected (`ready`) or the kernel has recorded
/// a failure in SO_ERROR (refused, no such device, timed out).
async fn wait_connected(fd: i32, ready: impl Fn() -> bool) -> io::Result<()> {
    loop {
        if ready() {
            return Ok(());
        }
        let mut err: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY: the pointers are valid for the given length.
        let r = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_ERROR,
                (&mut err as *mut libc::c_int).cast(),
                &mut len,
            )
        };
        if r == 0 && err != 0 && err != libc::EINPROGRESS && err != libc::EAGAIN {
            return Err(io::Error::from_raw_os_error(err));
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// ATT fixed channel identifier.
const ATT_CID: u16 = 4;
/// ATT MTU offered to the server; a read of INFO fits in one response.
const ATT_MTU: u16 = 517;

mod att {
    pub const ERROR_RSP: u8 = 0x01;
    pub const EXCHANGE_MTU_REQ: u8 = 0x02;
    pub const EXCHANGE_MTU_RSP: u8 = 0x03;
    pub const FIND_INFO_REQ: u8 = 0x04;
    pub const FIND_BY_TYPE_VALUE_REQ: u8 = 0x06;
    pub const READ_BY_TYPE_REQ: u8 = 0x08;
    pub const READ_REQ: u8 = 0x0a;
    pub const READ_BLOB_REQ: u8 = 0x0c;
    pub const READ_BY_GROUP_TYPE_REQ: u8 = 0x10;
    pub const INDICATION: u8 = 0x1d;
    pub const CONFIRMATION: u8 = 0x1e;
    pub const COMMAND_FLAG: u8 = 0x40;

    pub const E_INVALID_HANDLE: u8 = 0x01;
    pub const E_REQUEST_NOT_SUPPORTED: u8 = 0x06;
    pub const E_INVALID_OFFSET: u8 = 0x07;
    pub const E_ATTRIBUTE_NOT_FOUND: u8 = 0x0a;
    pub const E_ATTRIBUTE_NOT_LONG: u8 = 0x0b;

    pub const PRIMARY_SERVICE: u16 = 0x2800;
}

/// Why a request to the server failed.
#[derive(Debug)]
pub enum AttError {
    /// The server answered with an ATT error code.
    Response(u8),
    /// The link or the socket failed.
    Io(io::Error),
}

impl From<io::Error> for AttError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl std::fmt::Display for AttError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Response(e) => write!(f, "ATT error 0x{e:02x}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

/// An LE link to a server that this process made through the kernel, with
/// the ATT fixed channel held by this process.
///
/// bluetoothd attaches no ATT channel to such a link (a connecting fixed
/// channel takes precedence over its listener), so it neither discovers the
/// server's services nor probes them with its profiles, which on an
/// unpaired link ends in a pairing request and a lost link (BLE MIDI from
/// PipeWire, for example). It also connects over LE for sure: bluetoothd
/// prefers BR/EDR for a dual-mode device such as a Mac. The server's
/// bluetoothd still discovers this side and gets "no attributes".
///
/// The link stays up while the ATT socket is open; `serve` keeps answering
/// the server during a session.
pub struct AttLink {
    sock: SeqPacket,
    peer: Address,
    mtu: usize,
}

impl AttLink {
    /// Connects to `peer` over LE from the adapter with address `local`.
    /// `EBUSY` means that this machine already holds an ATT channel to the
    /// device: bluetoothd (the device is connected through it) or another
    /// blessh.
    pub async fn connect(
        local: Address,
        peer: Address,
        peer_type: AddressType,
        timeout: Duration,
    ) -> io::Result<Self> {
        let sock = Socket::<SeqPacket>::new_seq_packet()?;
        sock.set_security(no_security())?;
        // A fixed channel is bound to its CID on both ends.
        sock.bind(SocketAddr {
            addr: local,
            addr_type: AddressType::LePublic,
            psm: 0,
            cid: ATT_CID,
        })?;
        let sa = SocketAddr {
            addr: peer,
            addr_type: peer_type,
            psm: 0,
            cid: ATT_CID,
        };
        let connect = async {
            let sock = sock.connect(sa).await?;
            wait_connected(sock.as_ref().as_raw_fd(), || sock.send_mtu().is_ok()).await?;
            Ok::<_, io::Error>(sock)
        };
        let sock = tokio::time::timeout(timeout, connect)
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "LE connect timed out"))??;
        let mut link = Self {
            sock,
            peer,
            mtu: 23,
        };
        match link
            .request(
                &[att::EXCHANGE_MTU_REQ, ATT_MTU as u8, (ATT_MTU >> 8) as u8],
                timeout,
            )
            .await
        {
            Ok(rsp) if rsp.len() >= 3 => {
                let theirs = u16::from_le_bytes([rsp[1], rsp[2]]).max(23);
                link.mtu = theirs.min(ATT_MTU) as usize;
            }
            Ok(_) => {}
            Err(AttError::Response(e)) => {
                debug!("{peer}: MTU exchange refused: ATT error 0x{e:02x}")
            }
            Err(AttError::Io(e)) => return Err(e),
        }
        Ok(link)
    }

    pub fn peer(&self) -> Address {
        self.peer
    }

    /// Reads the server's INFO characteristic: finds the service, then the
    /// characteristic, then reads the value (in blobs if needed).
    pub async fn read_info(&self, timeout: Duration) -> Result<String, AttError> {
        let mut req = vec![att::FIND_BY_TYPE_VALUE_REQ, 0x01, 0x00, 0xff, 0xff];
        req.extend(att::PRIMARY_SERVICE.to_le_bytes());
        req.extend(SERVICE_UUID.as_u128().to_le_bytes());
        let rsp = self.request(&req, timeout).await?;
        let (start, end) = match rsp.get(1..5) {
            Some(r) => (
                u16::from_le_bytes([r[0], r[1]]),
                u16::from_le_bytes([r[2], r[3]]),
            ),
            None => return Err(AttError::Response(att::E_ATTRIBUTE_NOT_FOUND)),
        };
        let mut req = vec![att::READ_BY_TYPE_REQ];
        req.extend(start.to_le_bytes());
        req.extend(end.to_le_bytes());
        req.extend(INFO_UUID.as_u128().to_le_bytes());
        let rsp = self.request(&req, timeout).await?;
        let handle = match rsp.get(2..4) {
            Some(h) => u16::from_le_bytes([h[0], h[1]]),
            None => return Err(AttError::Response(att::E_ATTRIBUTE_NOT_FOUND)),
        };
        let mut req = vec![att::READ_REQ];
        req.extend(handle.to_le_bytes());
        let mut value = self.request(&req, timeout).await?[1..].to_vec();
        // A value as long as the MTU allows may go on.
        while value.len() + 1 >= self.mtu && value.len() < 512 {
            let mut req = vec![att::READ_BLOB_REQ];
            req.extend(handle.to_le_bytes());
            req.extend((value.len() as u16).to_le_bytes());
            match self.request(&req, timeout).await {
                Ok(rsp) if rsp.len() > 1 => value.extend(&rsp[1..]),
                Ok(_) => break,
                Err(AttError::Response(att::E_INVALID_OFFSET | att::E_ATTRIBUTE_NOT_LONG)) => break,
                Err(e) => return Err(e),
            }
        }
        Ok(String::from_utf8_lossy(&value).into_owned())
    }

    /// Sends a request and waits for its response, answering the server's
    /// own requests meanwhile.
    async fn request(&self, req: &[u8], timeout: Duration) -> Result<Vec<u8>, AttError> {
        let opcode = req[0];
        self.sock.send(req).await?;
        let wait = async {
            let mut buf = vec![0u8; 1024];
            loop {
                let n = self.sock.recv(&mut buf).await?;
                let pdu = &buf[..n];
                match pdu.first() {
                    Some(&att::ERROR_RSP) if pdu.len() >= 5 && pdu[1] == opcode => {
                        return Err(AttError::Response(pdu[4]));
                    }
                    Some(&op) if op == opcode + 1 => return Ok(pdu.to_vec()),
                    Some(_) => self.answer(pdu).await?,
                    None => {}
                }
            }
        };
        tokio::time::timeout(timeout, wait)
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "no answer from the server"))?
    }

    /// Answers one PDU from the server as an ATT server without attributes.
    async fn answer(&self, pdu: &[u8]) -> io::Result<()> {
        let op = pdu[0];
        let handle = |at: usize| pdu.get(at..at + 2).map_or([0, 0], |h| [h[0], h[1]]);
        let rsp: Vec<u8> = match op {
            att::EXCHANGE_MTU_REQ => {
                vec![att::EXCHANGE_MTU_RSP, ATT_MTU as u8, (ATT_MTU >> 8) as u8]
            }
            att::FIND_INFO_REQ
            | att::FIND_BY_TYPE_VALUE_REQ
            | att::READ_BY_TYPE_REQ
            | att::READ_BY_GROUP_TYPE_REQ => {
                let h = handle(1);
                vec![att::ERROR_RSP, op, h[0], h[1], att::E_ATTRIBUTE_NOT_FOUND]
            }
            att::INDICATION => vec![att::CONFIRMATION],
            _ if op & att::COMMAND_FLAG != 0 || op & 1 == 1 => return Ok(()),
            att::READ_REQ | att::READ_BLOB_REQ | 0x12 | 0x16 | 0x18 => {
                let h = handle(1);
                vec![att::ERROR_RSP, op, h[0], h[1], att::E_INVALID_HANDLE]
            }
            _ => vec![att::ERROR_RSP, op, 0, 0, att::E_REQUEST_NOT_SUPPORTED],
        };
        self.sock.send(&rsp).await?;
        Ok(())
    }

    /// Keeps answering the server until the link ends; returns why.
    pub async fn serve(&self) -> io::Error {
        let mut buf = vec![0u8; 1024];
        loop {
            match self.sock.recv(&mut buf).await {
                Ok(0) => return io::ErrorKind::UnexpectedEof.into(),
                Ok(n) => {
                    if let Err(e) = self.answer(&buf[..n]).await {
                        return e;
                    }
                }
                Err(e) => return e,
            }
        }
    }
}

/// Whether an error on an L2CAP socket means that the channel or the link
/// ended (closed by the peer, lost) rather than a fault: the kernel reports
/// both as errors, not as EOF.
pub fn is_link_end(e: &io::Error) -> bool {
    matches!(
        e.raw_os_error(),
        Some(
            libc::ECONNRESET
                | libc::ECONNABORTED
                | libc::ETIMEDOUT
                | libc::ENOTCONN
                | libc::EPIPE
                | libc::ESHUTDOWN
        )
    ) || e.kind() == io::ErrorKind::UnexpectedEof
}

/// How a channel ended, for logs: the errno carries the HCI disconnect reason.
pub fn link_end_reason(e: &io::Error) -> &'static str {
    match e.raw_os_error() {
        Some(libc::ECONNRESET) => "peer closed the channel",
        Some(libc::ECONNABORTED) => "link closed on this side",
        Some(libc::ETIMEDOUT) => "link lost (supervision timeout)",
        Some(libc::ENOTCONN | libc::EPIPE | libc::ESHUTDOWN) => "channel already closed",
        _ => "channel error",
    }
}

/// The adapter a setting names: by its name (`hci1`), or by its Bluetooth
/// address, which stays the same when the names change. None when the
/// machine has no such adapter.
pub async fn find_adapter(
    session: &bluer::Session,
    wanted: &str,
) -> bluer::Result<Option<bluer::Adapter>> {
    let address = wanted.parse::<Address>().ok();
    let mut names = session.adapter_names().await?;
    names.sort();
    for name in names {
        let adapter = session.adapter(&name)?;
        let found = match address {
            Some(a) => adapter.address().await.is_ok_and(|own| own == a),
            None => name == wanted,
        };
        if found {
            return Ok(Some(adapter));
        }
    }
    Ok(None)
}

/// Why an adapter is off, with the command that fixes it. An adapter that
/// the kernel took down after its controller failed looks as if somebody
/// had switched it off, and switching it on fails.
pub fn power_hint(adapter: &str) -> String {
    let rfkill = std::fs::read_dir(format!("/sys/class/bluetooth/{adapter}"))
        .into_iter()
        .flatten()
        .flatten()
        .find(|e| e.file_name().to_string_lossy().starts_with("rfkill"))
        .map(|e| e.path());
    let flag = |name: &str| {
        rfkill
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p.join(name)).ok())
            .is_some_and(|v| v.trim() == "1")
    };
    if flag("hard") {
        "it is blocked by a hardware switch or the firmware (rfkill hard block)".into()
    } else if flag("soft") {
        "it is blocked by rfkill; unblock it with `sudo rfkill unblock bluetooth` \
         (on a desktop, its Bluetooth settings may block it again at login)"
            .into()
    } else {
        "switch it on with `bluetoothctl power on`; if that fails, reboot".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::{fd::IntoRawFd, unix::net::UnixDatagram};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const SOON: Duration = Duration::from_secs(5);

    /// A channel on a datagram socket, and the socket's other end. After
    /// `shutdown` such a socket behaves as an L2CAP socket that the kernel
    /// closed without an error: poll reports a hang-up, recv says EAGAIN.
    fn channel() -> (Channel, UnixDatagram, UnixDatagram) {
        let (a, b) = UnixDatagram::pair().unwrap();
        a.set_nonblocking(true).unwrap();
        let same = a.try_clone().unwrap();
        // SAFETY: the descriptor is open and given away here.
        let stream = unsafe { Stream::from_raw_fd(a.into_raw_fd()) }.unwrap();
        (Channel::new(stream), same, b)
    }

    async fn read(c: &mut Channel) -> io::Result<Vec<u8>> {
        let mut buf = [0u8; 64];
        let n = tokio::time::timeout(SOON, c.read(&mut buf))
            .await
            .expect("the read does not end")?;
        Ok(buf[..n].to_vec())
    }

    #[tokio::test]
    async fn a_channel_closed_without_an_error_ends() {
        let (mut c, sock, peer) = channel();
        // Closed while a read waits, after the last data was read.
        peer.send(b"last words").unwrap();
        assert_eq!(read(&mut c).await.unwrap(), b"last words");
        let reader = tokio::spawn(async move { (read(&mut c).await, c) });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!reader.is_finished());
        sock.shutdown(std::net::Shutdown::Both).unwrap();
        let e = sock.recv(&mut [0u8; 8]).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::WouldBlock);
        let (end, mut c) = reader.await.unwrap();
        let e = end.unwrap_err();
        assert!(is_link_end(&e), "{e}");
        assert_eq!(link_end_reason(&e), "channel already closed");
        // And for whoever reads it again.
        assert!(is_link_end(&read(&mut c).await.unwrap_err()));
    }

    #[tokio::test]
    async fn what_arrived_before_the_close_is_read_first() {
        let (mut c, sock, peer) = channel();
        peer.send(b"one").unwrap();
        peer.send(b"two").unwrap();
        sock.shutdown(std::net::Shutdown::Both).unwrap();
        // Also when the task may not read any more in this round.
        let (first, second) = tokio::spawn(async move {
            while tokio::task::coop::has_budget_remaining() {
                tokio::task::coop::consume_budget().await;
            }
            let first = read(&mut c).await.unwrap();
            let second = read(&mut c).await.unwrap();
            assert!(is_link_end(&read(&mut c).await.unwrap_err()));
            (first, second)
        })
        .await
        .unwrap();
        assert_eq!((&first[..], &second[..]), (&b"one"[..], &b"two"[..]));
    }

    #[tokio::test]
    async fn an_open_channel_waits_for_data() {
        let (mut c, _sock, peer) = channel();
        let mut buf = [0u8; 8];
        let quiet = tokio::time::timeout(Duration::from_millis(50), c.read(&mut buf)).await;
        assert!(quiet.is_err());
        peer.send(b"data").unwrap();
        assert_eq!(read(&mut c).await.unwrap(), b"data");
        c.write_all(b"back").await.unwrap();
        assert_eq!(peer.recv(&mut buf).unwrap(), 4);
    }
}
