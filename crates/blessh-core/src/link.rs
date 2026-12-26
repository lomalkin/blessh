//! Sans-IO state machine for one BleStream link (shared by server and client).
//!
//! The link turns a byte stream into frames that fit one ATT value, enforces
//! credit based flow control in both directions and restores frame order when
//! the GATT layer delivers packets out of order (possible with EATT).
//!
//! Until the peer's HELLO has arrived, the link accepts only a HELLO or a
//! CLOSE with sequence number 0 and ignores every other packet: on a reused
//! connection, frames of the previous session (a late CLOSE, a CREDIT in
//! flight) can still arrive before the new session starts.

use std::collections::VecDeque;

use crate::protocol::{
    CloseReason, DecodeError, Frame, HEADER_LEN, MAX_FRAME, MIN_FRAME, T_CLOSE, T_HELLO, VERSION,
    VERSIONS,
};

/// Frames that may arrive ahead of the next expected sequence number.
const REORDER_LIMIT: u16 = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Peer completed the handshake.
    Open { window: u32 },
    /// Stream data from the peer, in order.
    Data(Vec<u8>),
    /// Peer closed the link.
    Closed {
        reason: CloseReason,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    Decode(DecodeError),
    UnsupportedVersion(u8),
    UnexpectedHello,
    WindowExceeded,
    OutOfOrder { expected: u16, got: u16 },
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Decode(e) => write!(f, "{e}"),
            Self::UnsupportedVersion(v) => write!(
                f,
                "version {v} of the GATT stream is not spoken here, only {}",
                crate::versions::list(VERSIONS)
            ),
            Self::UnexpectedHello => write!(f, "duplicate HELLO"),
            Self::WindowExceeded => write!(f, "peer exceeded the receive window"),
            Self::OutOfOrder { expected, got } => {
                write!(f, "sequence error: expected {expected}, got {got}")
            }
        }
    }
}

impl std::error::Error for LinkError {}

impl From<DecodeError> for LinkError {
    fn from(e: DecodeError) -> Self {
        Self::Decode(e)
    }
}

/// Slot of the reorder buffer for a sequence number. REORDER_LIMIT divides
/// 2^16, so slots stay consistent when sequence numbers wrap.
fn slot(seq: u16) -> usize {
    const _: () = assert!(65536 % REORDER_LIMIT as u32 == 0);
    (seq % REORDER_LIMIT) as usize
}

/// Whether a packet can be the first one of a session: a HELLO or a CLOSE
/// (e.g. "busy" instead of a HELLO), with sequence number 0.
fn starts_session(pkt: &[u8]) -> bool {
    pkt.len() >= HEADER_LEN && matches!(pkt[0], T_HELLO | T_CLOSE) && pkt[1] == 0 && pkt[2] == 0
}

pub struct Link {
    max_frame: usize,
    tx_seq: u16,
    rx_seq: u16,
    /// Frames that arrived early, at index `seq % REORDER_LIMIT`: with at
    /// most REORDER_LIMIT frames ahead, no two can share a slot.
    reorder: [Option<(u16, Frame)>; REORDER_LIMIT as usize],
    peer_open: bool,
    /// DATA bytes we are still allowed to send.
    send_credit: u64,
    /// DATA bytes the peer is still allowed to send us.
    recv_allowance: u64,
    recv_window: u32,
    /// Bytes handed to the application and not yet returned as credit.
    consumed: u32,
    control: VecDeque<Frame>,
    outgoing: VecDeque<u8>,
    closing: bool,
    /// The version of the stream: both HELLOs have it.
    version: u8,
    bytes_sent: u64,
    bytes_received: u64,
    /// Frames that arrived ahead of their turn.
    reordered: u64,
    /// Packets ignored because they arrived before the peer's HELLO.
    ignored: u64,
}

impl Link {
    /// Creates a link of version 1 that sends frames of at most `max_frame`
    /// bytes and allows the peer to have `recv_window` unconsumed bytes in
    /// flight.
    pub fn new(max_frame: usize, recv_window: u32) -> Self {
        Self::with_version(VERSION, max_frame, recv_window)
    }

    /// `new` in the version a client chose from INFO.
    pub fn with_version(version: u8, max_frame: usize, recv_window: u32) -> Self {
        let max_frame = max_frame.clamp(MIN_FRAME, MAX_FRAME);
        let mut control = VecDeque::new();
        control.push_back(Frame::Hello {
            version,
            flags: 0,
            window: recv_window,
        });
        Self {
            version,
            max_frame,
            tx_seq: 0,
            rx_seq: 0,
            reorder: [const { None }; REORDER_LIMIT as usize],
            reordered: 0,
            ignored: 0,
            peer_open: false,
            send_credit: 0,
            recv_allowance: recv_window as u64,
            recv_window,
            consumed: 0,
            control,
            outgoing: VecDeque::new(),
            closing: false,
            bytes_sent: 0,
            bytes_received: 0,
        }
    }

    pub fn max_frame(&self) -> usize {
        self.max_frame
    }

    pub fn is_open(&self) -> bool {
        self.peer_open
    }

    pub fn is_closing(&self) -> bool {
        self.closing
    }

    /// Bytes queued for sending but not yet framed.
    pub fn pending_out(&self) -> usize {
        self.outgoing.len()
    }

    /// True when nothing is left to transmit.
    pub fn is_flushed(&self) -> bool {
        self.control.is_empty() && (self.outgoing.is_empty() || self.closing)
    }

    /// Panics if internal bookkeeping is inconsistent. For fuzzing and
    /// property tests; cheap enough to call after every operation.
    #[doc(hidden)]
    pub fn check_invariants(&self) {
        for (i, (seq, _)) in self
            .reorder
            .iter()
            .enumerate()
            .filter_map(|(i, e)| Some((i, e.as_ref()?)))
        {
            let ahead = seq.wrapping_sub(self.rx_seq);
            assert!(
                ahead > 0 && ahead <= REORDER_LIMIT,
                "reorder entry outside the window"
            );
            assert_eq!(i, slot(*seq), "reorder entry in the wrong slot");
        }
        assert!(
            self.recv_allowance + self.consumed as u64 <= self.recv_window as u64,
            "granted more than the receive window"
        );
        assert!((MIN_FRAME..=MAX_FRAME).contains(&self.max_frame));
        if self.closing {
            assert!(self.outgoing.is_empty(), "data queued after CLOSE");
        }
    }

    /// Stream bytes (queued for sending, received) so far.
    pub fn stats(&self) -> (u64, u64) {
        (self.bytes_sent, self.bytes_received)
    }

    /// Number of frames that arrived out of order so far. v1 assumes one ATT
    /// bearer, which keeps frames in order; reordering means several (EATT).
    pub fn reordered(&self) -> u64 {
        self.reordered
    }

    /// Number of packets ignored before the peer's HELLO (left over from a
    /// previous session on the same connection).
    pub fn ignored(&self) -> u64 {
        self.ignored
    }

    /// Queues stream data for sending.
    pub fn send(&mut self, data: &[u8]) {
        if !self.closing {
            self.outgoing.extend(data);
            self.bytes_sent += data.len() as u64;
        }
    }

    /// Queues a CLOSE frame; no further data is sent after it.
    pub fn close(&mut self, reason: CloseReason, message: &str) {
        if !self.closing {
            self.closing = true;
            self.outgoing.clear();
            let mut end = message.len().min(self.max_frame - HEADER_LEN - 1);
            while !message.is_char_boundary(end) {
                end -= 1;
            }
            self.control.push_back(Frame::Close {
                reason,
                message: message[..end].to_owned(),
            });
        }
    }

    /// Reports that the application consumed `n` bytes of received data,
    /// so the space can be granted back to the peer.
    pub fn consumed(&mut self, n: usize) {
        // Never return more credit than was used: the peer must not get more
        // than the window, whatever the caller claims.
        let used = self.recv_window as u64 - self.recv_allowance - self.consumed as u64;
        self.consumed += (n as u64).min(used) as u32;
        let threshold = (self.recv_window / 4).max(1);
        if self.consumed >= threshold && !self.closing {
            let n = std::mem::take(&mut self.consumed);
            self.recv_allowance += n as u64;
            self.control.push_back(Frame::Credit(n));
        }
    }

    /// Returns the next frame to transmit, if any.
    pub fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        let frame = if let Some(f) = self.control.pop_front() {
            f
        } else if self.peer_open
            && !self.closing
            && !self.outgoing.is_empty()
            && self.send_credit > 0
        {
            let n = self
                .outgoing
                .len()
                .min(self.max_frame - HEADER_LEN)
                .min(self.send_credit as usize);
            self.send_credit -= n as u64;
            Frame::Data(self.outgoing.drain(..n).collect())
        } else {
            return None;
        };
        let seq = self.tx_seq;
        self.tx_seq = self.tx_seq.wrapping_add(1);
        Some(frame.encode(seq))
    }

    /// Processes one received packet.
    pub fn on_packet(&mut self, pkt: &[u8]) -> Result<Vec<Event>, LinkError> {
        if !self.peer_open && !starts_session(pkt) {
            self.ignored += 1;
            return Ok(Vec::new());
        }
        let (seq, frame) = Frame::decode(pkt)?;
        let mut events = Vec::new();
        if seq != self.rx_seq {
            let ahead = seq.wrapping_sub(self.rx_seq);
            let held = &mut self.reorder[slot(seq)];
            if ahead == 0 || ahead > REORDER_LIMIT || held.is_some() {
                return Err(LinkError::OutOfOrder {
                    expected: self.rx_seq,
                    got: seq,
                });
            }
            *held = Some((seq, frame));
            self.reordered += 1;
            return Ok(events);
        }
        self.rx_seq = self.rx_seq.wrapping_add(1);
        self.handle(frame, &mut events)?;
        while let Some((seq, _)) = &self.reorder[slot(self.rx_seq)] {
            if *seq != self.rx_seq {
                break;
            }
            let (_, frame) = self.reorder[slot(self.rx_seq)].take().unwrap();
            self.rx_seq = self.rx_seq.wrapping_add(1);
            self.handle(frame, &mut events)?;
        }
        Ok(events)
    }

    fn handle(&mut self, frame: Frame, events: &mut Vec<Event>) -> Result<(), LinkError> {
        match frame {
            Frame::Hello {
                version, window, ..
            } => {
                if self.peer_open {
                    return Err(LinkError::UnexpectedHello);
                }
                if version != self.version {
                    return Err(LinkError::UnsupportedVersion(version));
                }
                self.peer_open = true;
                self.send_credit = window as u64;
                events.push(Event::Open { window });
            }
            Frame::Close { reason, message } => events.push(Event::Closed { reason, message }),
            Frame::Data(d) => {
                if d.len() as u64 > self.recv_allowance {
                    return Err(LinkError::WindowExceeded);
                }
                self.recv_allowance -= d.len() as u64;
                self.bytes_received += d.len() as u64;
                if !d.is_empty() {
                    events.push(Event::Data(d));
                }
            }
            Frame::Credit(n) => self.send_credit = self.send_credit.saturating_add(n as u64),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pump(from: &mut Link, to: &mut Link) -> Vec<Event> {
        let mut ev = Vec::new();
        while let Some(p) = from.poll_transmit() {
            assert!(p.len() <= from.max_frame());
            ev.extend(to.on_packet(&p).unwrap());
        }
        ev
    }

    fn data(ev: &[Event]) -> Vec<u8> {
        ev.iter()
            .filter_map(|e| match e {
                Event::Data(d) => Some(d.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    #[test]
    fn handshake_and_transfer() {
        let mut a = Link::new(20, 100);
        let mut b = Link::new(64, 1000);
        assert_eq!(pump(&mut a, &mut b), vec![Event::Open { window: 100 }]);
        assert_eq!(pump(&mut b, &mut a), vec![Event::Open { window: 1000 }]);
        a.send(&[7u8; 300]);
        let ev = pump(&mut a, &mut b);
        assert_eq!(data(&ev), vec![7u8; 300]);
        // b -> a limited by a's window of 100 bytes.
        b.send(&[1u8; 250]);
        let ev = pump(&mut b, &mut a);
        assert_eq!(data(&ev).len(), 100);
        assert_eq!(b.pending_out(), 150);
        a.consumed(100);
        pump(&mut a, &mut b);
        let ev = pump(&mut b, &mut a);
        assert_eq!(data(&ev).len(), 100);
        a.consumed(100);
        pump(&mut a, &mut b);
        assert_eq!(data(&pump(&mut b, &mut a)).len(), 50);
    }

    #[test]
    fn data_waits_for_hello() {
        let mut a = Link::new(20, 100);
        let mut b = Link::new(20, 100);
        a.send(b"early");
        let hello = a.poll_transmit().unwrap();
        assert!(a.poll_transmit().is_none(), "no data before peer HELLO");
        b.on_packet(&hello).unwrap();
        pump(&mut b, &mut a);
        assert_eq!(data(&pump(&mut a, &mut b)), b"early");
    }

    #[test]
    fn reorders() {
        let mut a = Link::new(20, 10_000);
        let mut b = Link::new(20, 10_000);
        pump(&mut a, &mut b);
        pump(&mut b, &mut a);
        a.send(&(0..=255u8).cycle().take(200).collect::<Vec<_>>());
        let mut pkts = Vec::new();
        while let Some(p) = a.poll_transmit() {
            pkts.push(p);
        }
        pkts.swap(0, 1);
        pkts.swap(3, 6);
        let mut out = Vec::new();
        for p in pkts {
            for e in b.on_packet(&p).unwrap() {
                if let Event::Data(d) = e {
                    out.extend(d);
                }
            }
        }
        assert_eq!(out, (0..=255u8).cycle().take(200).collect::<Vec<_>>());
        assert_eq!(b.reordered(), 4);
    }

    #[test]
    fn detects_violations() {
        let mut a = Link::new(20, 100);
        let mut b = Link::new(20, 10);
        pump(&mut a, &mut b);
        pump(&mut b, &mut a);
        // Forge a DATA frame that ignores the 10 byte window.
        let pkt = Frame::Data(vec![0; 11]).encode(1);
        assert_eq!(b.on_packet(&pkt), Err(LinkError::WindowExceeded));
        let mut c = Link::new(20, 100);
        assert_eq!(
            c.on_packet(
                &Frame::Hello {
                    version: 2,
                    flags: 0,
                    window: 1
                }
                .encode(0)
            ),
            Err(LinkError::UnsupportedVersion(2))
        );
        assert_eq!(
            LinkError::UnsupportedVersion(2).to_string(),
            "version 2 of the GATT stream is not spoken here, only 1"
        );
        // A client says the version it chose, and takes no other.
        let mut d = Link::with_version(2, 20, 100);
        let hello = d.poll_transmit().unwrap();
        assert!(matches!(
            Frame::decode(&hello),
            Ok((0, Frame::Hello { version: 2, .. }))
        ));
        assert_eq!(
            Link::new(20, 100).on_packet(&hello),
            Err(LinkError::UnsupportedVersion(2))
        );
        let v1 = Link::new(20, 100).poll_transmit().unwrap();
        assert_eq!(d.on_packet(&v1), Err(LinkError::UnsupportedVersion(1)));
        assert!(matches!(
            b.on_packet(&Frame::Credit(1).encode(500)),
            Err(LinkError::OutOfOrder { .. })
        ));
    }

    #[test]
    fn reorders_whole_window() {
        let mut a = Link::new(MIN_FRAME, 10_000);
        let mut b = Link::new(MIN_FRAME, 10_000);
        pump(&mut a, &mut b);
        pump(&mut b, &mut a);
        let sent: Vec<u8> = (0..=255u8)
            .cycle()
            .take(65 * (MIN_FRAME - HEADER_LEN))
            .collect();
        a.send(&sent);
        let mut pkts = Vec::new();
        while let Some(p) = a.poll_transmit() {
            pkts.push(p);
        }
        assert_eq!(pkts.len(), 65);
        // The first frame comes last; the others arrive 1 to 64 ahead.
        pkts[1..].reverse();
        pkts.rotate_left(1);
        let mut out = Vec::new();
        for p in &pkts {
            out.extend(data(&b.on_packet(p).unwrap()));
            b.check_invariants();
        }
        assert_eq!(out, sent);
        assert_eq!(b.reordered(), 64);
        // A frame 65 ahead is outside the window.
        let mut c = Link::new(MIN_FRAME, 10_000);
        pump(&mut Link::new(MIN_FRAME, 10_000), &mut c);
        assert!(c.on_packet(&Frame::Credit(1).encode(65)).is_ok());
        assert!(c.on_packet(&Frame::Credit(1).encode(66)).is_err());
    }

    #[test]
    fn ignores_leftovers_before_hello() {
        let mut a = Link::new(20, 100);
        let mut b = Link::new(20, 100);
        // Late frames of an earlier session on the same connection.
        let close = Frame::Close {
            reason: CloseReason::Normal,
            message: "session ended".into(),
        };
        for pkt in [
            close.encode(16),
            Frame::Credit(8).encode(17),
            Frame::Data(vec![1]).encode(0),
            vec![0, 0x65, 0x73],
            vec![],
        ] {
            assert_eq!(b.on_packet(&pkt), Ok(vec![]));
        }
        assert_eq!(b.ignored(), 5);
        assert!(!b.is_open());
        pump(&mut a, &mut b);
        assert!(b.is_open());
        // After HELLO the usual checks apply again.
        assert!(b.on_packet(&close.encode(500)).is_err());
    }

    #[test]
    fn busy_close_without_hello() {
        let mut a = Link::new(20, 100);
        let busy = Frame::Close {
            reason: CloseReason::Busy,
            message: "another client is connected".into(),
        };
        let events = a.on_packet(&busy.encode(0)).unwrap();
        assert!(matches!(
            events[..],
            [Event::Closed {
                reason: CloseReason::Busy,
                ..
            }]
        ));
    }

    #[test]
    fn close_discards_pending() {
        let mut a = Link::new(20, 100);
        let mut b = Link::new(20, 100);
        pump(&mut a, &mut b);
        pump(&mut b, &mut a);
        a.send(&[0; 1000]);
        a.close(CloseReason::Normal, "bye");
        let ev = pump(&mut a, &mut b);
        assert_eq!(
            ev,
            vec![Event::Closed {
                reason: CloseReason::Normal,
                message: "bye".into()
            }]
        );
        assert!(a.is_flushed());
    }

    /// Boundary values for frame size, the peer's window and the amount of
    /// data: frames never exceed the frame size, DATA never exceeds the
    /// credit, and all data arrives once credit allows.
    #[test]
    #[cfg_attr(miri, ignore = "slow under Miri")]
    fn frames_respect_size_and_credit() {
        let frame_sizes = [
            0,
            1,
            MIN_FRAME - 1,
            MIN_FRAME,
            MIN_FRAME + 1,
            100,
            MAX_FRAME,
            MAX_FRAME + 1,
            usize::MAX,
        ];
        let windows = [0, 1, 2, 17, 18, 1000, u32::MAX];
        let lengths = [0, 1, 16, 17, 18, 496, 497, 498, 1000, 5000];
        for &max_frame in &frame_sizes {
            for &window in &windows {
                for &len in &lengths {
                    let mut a = Link::new(max_frame, 100);
                    let mut b = Link::new(MAX_FRAME, window);
                    pump(&mut a, &mut b);
                    pump(&mut b, &mut a);
                    let sent: Vec<u8> = (0..len).map(|i| i as u8).collect();
                    a.send(&sent);
                    let mut credit = window as u64;
                    let mut got = Vec::new();
                    loop {
                        while let Some(p) = a.poll_transmit() {
                            assert!(p.len() <= a.max_frame());
                            assert!((MIN_FRAME..=MAX_FRAME).contains(&a.max_frame()));
                            if let Ok((_, Frame::Data(d))) = Frame::decode(&p) {
                                assert!(!d.is_empty() && d.len() as u64 <= credit);
                                credit -= d.len() as u64;
                                got.extend(d);
                            }
                            a.check_invariants();
                        }
                        if got.len() == len {
                            break;
                        }
                        // The peer returns credit in small steps.
                        let n = 7.min(len - got.len()) as u32;
                        a.on_packet(&Frame::Credit(n).encode(a.rx_seq)).unwrap();
                        credit += n as u64;
                    }
                    assert_eq!(got, sent, "max_frame {max_frame} window {window} len {len}");
                }
            }
        }
    }

    /// Every packet from a set of edge cases, alone and in pairs, before and
    /// after the handshake: no panic, and the invariants hold as long as no
    /// error has occurred (after a protocol error the link is closed and not
    /// used again).
    #[test]
    #[cfg_attr(miri, ignore = "slow under Miri")]
    fn edge_packets_keep_invariants() {
        let hello = |v: u8, w: u32| {
            let mut p = b"BLTM".to_vec();
            p.extend([v, 0]);
            p.extend(w.to_le_bytes());
            p
        };
        let payloads: Vec<Vec<u8>> = vec![
            vec![],
            vec![0],
            vec![1, 2, 3],
            vec![0xff; 4],
            0u32.to_le_bytes().to_vec(),
            u32::MAX.to_le_bytes().to_vec(),
            vec![7; 16],
            vec![7; 17],
            hello(1, 0),
            hello(1, u32::MAX),
            hello(2, 16),
            hello(1, 16)[..9].to_vec(),
            "é".as_bytes()[..1].to_vec(),
        ];
        let mut packets: Vec<Vec<u8>> = vec![vec![], vec![1], vec![1, 0]];
        for ty in [0u8, 1, 2, 3, 4, 5, 0xff] {
            for seq in [0u16, 1, 2, 4, 63, 64, 65, 66, 65535] {
                for p in &payloads {
                    let mut pkt = vec![ty];
                    pkt.extend(seq.to_le_bytes());
                    pkt.extend(p);
                    packets.push(pkt);
                }
            }
        }
        fn fresh() -> Link {
            Link::new(MIN_FRAME, 16)
        }
        fn open() -> Link {
            let mut l = fresh();
            let hello = Frame::Hello {
                version: 1,
                flags: 0,
                window: 16,
            };
            l.on_packet(&hello.encode(0)).unwrap();
            l
        }
        for start in [fresh as fn() -> Link, open] {
            for first in &packets {
                let mut base = start();
                if base.on_packet(first).is_err() {
                    continue;
                }
                base.check_invariants();
                base.consumed(usize::MAX);
                base.check_invariants();
                for second in &packets {
                    let mut l = start();
                    l.on_packet(first).unwrap();
                    let ok = l.on_packet(second).is_ok();
                    while l.poll_transmit().is_some() {}
                    if ok {
                        l.check_invariants();
                    }
                }
            }
        }
    }

    #[test]
    fn credit_returned_only_for_received_data() {
        let mut a = Link::new(MIN_FRAME, 100);
        let mut b = Link::new(MIN_FRAME, 8);
        pump(&mut a, &mut b);
        pump(&mut b, &mut a);
        // Claiming more than was received returns nothing beyond the window.
        b.consumed(1000);
        b.check_invariants();
        assert!(b.poll_transmit().is_none());
        a.send(&[1; 8]);
        assert_eq!(data(&pump(&mut a, &mut b)).len(), 8);
        a.send(&[2; 8]);
        assert!(a.poll_transmit().is_none(), "window used up");
        b.consumed(usize::MAX);
        b.check_invariants();
        pump(&mut b, &mut a);
        assert_eq!(data(&pump(&mut a, &mut b)).len(), 8);
    }

    #[test]
    fn credit_saturates() {
        let mut a = Link::new(MIN_FRAME, 100);
        a.on_packet(
            &Frame::Hello {
                version: 1,
                flags: 0,
                window: u32::MAX,
            }
            .encode(0),
        )
        .unwrap();
        for seq in 1..=3 {
            a.on_packet(&Frame::Credit(u32::MAX).encode(seq)).unwrap();
        }
        a.send(&[0; 100]);
        while a.poll_transmit().is_some() {}
        a.check_invariants();
    }

    #[test]
    fn close_message_fits_frame() {
        let mut a = Link::new(20, 100);
        a.poll_transmit();
        a.close(CloseReason::ProtocolError, &"é".repeat(40));
        let pkt = a.poll_transmit().unwrap();
        assert!(pkt.len() <= 20);
        let (_, f) = Frame::decode(&pkt).unwrap();
        assert!(matches!(f, Frame::Close { message, .. } if message == "é".repeat(8)));
    }

    #[test]
    fn sequence_wraps() {
        let mut a = Link::new(20, u32::MAX);
        let mut b = Link::new(20, u32::MAX);
        pump(&mut a, &mut b);
        pump(&mut b, &mut a);
        a.send(&vec![5u8; 17 * 70_000]);
        assert_eq!(data(&pump(&mut a, &mut b)).len(), 17 * 70_000);
    }
}

/// Bounded model checking with Kani (`cargo kani`): for all inputs up to the
/// given sizes, the link never panics and its bookkeeping stays consistent.
#[cfg(kani)]
mod proofs {
    use super::*;

    fn any_packet<const N: usize>() -> Vec<u8> {
        let bytes: [u8; N] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= N);
        bytes[..len].to_vec()
    }

    #[kani::proof]
    #[kani::unwind(17)]
    #[kani::solver(cadical)]
    fn decode_never_panics() {
        let pkt = any_packet::<16>();
        if let Ok((seq, frame)) = Frame::decode(&pkt) {
            let _ = frame.encode(seq);
        }
    }
}
