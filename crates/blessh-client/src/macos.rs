//! macOS client: CoreBluetooth through blessh-ble. Servers are selected by
//! advertised name or by CoreBluetooth's device identifier (macOS shows no
//! Bluetooth addresses); sessions run over the L2CAP channel.

use std::{
    collections::HashSet,
    error::Error,
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use blessh_ble::corebluetooth::{
    self,
    central::{Central, Found},
    stream::L2capStream,
};
use blessh_core::{
    bridge, channel, name,
    protocol::{self, printable, INFO_UUID},
    relay::{self, End},
    versions::{self, NoTransport, Speaks, Transports},
};
use log::{info, warn};

use crate::{
    cli::{stop_signal, wanted_name, ProxyArgs, ScanArgs},
    listing::{Printer, Row},
    search::{check_name, Search},
};

/// How long Bluetooth may take to come up.
const BLUETOOTH_TIMEOUT: Duration = Duration::from_secs(10);
/// How long connecting, discovery, a read or opening the channel may take.
const STEP_TIMEOUT: Duration = Duration::from_secs(20);

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// What this client knows about itself when it chooses its attempts:
/// CoreBluetooth sets the receive MTU and tells nothing about the
/// controller, and large SDUs from it were seen to stall towards a
/// controller without LE Data Length Extension.
const CLIENT: protocol::Client = protocol::Client {
    receive_mtu: None,
    dle: None,
    stalls: true,
};

pub fn scan(args: ScanArgs) -> i32 {
    match scan_sync(&args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("blessh: {e}");
            1
        }
    }
}

/// CoreBluetooth's RSSI when it has none.
const NO_RSSI: i64 = 127;

/// How long a command waits for Bluetooth while macOS asks the user for
/// the permission.
const PERMISSION_TIMEOUT: Duration = Duration::from_secs(120);

/// Bluetooth for a command. When macOS has not decided yet whether blessh
/// may use it, this waits for the user's answer to its prompt. The line
/// about waiting stays on the terminal (output is only ever appended), so
/// a second line says that the answer came.
fn bluetooth() -> io::Result<Central> {
    if corebluetooth::permission() != corebluetooth::Permission::Undecided {
        return Central::new(BLUETOOTH_TIMEOUT);
    }
    eprintln!(
        "blessh: waiting for Bluetooth permission: answer macOS's prompt on this Mac's screen"
    );
    let central = Central::new(PERMISSION_TIMEOUT)?;
    eprintln!("blessh: Bluetooth is allowed now");
    Ok(central)
}

fn scan_sync(args: &ScanArgs) -> Result<()> {
    let central = bluetooth()?;
    let mut printer = Printer::new(args.format);
    // A server is listed once its advertised name is known; those whose
    // scan response never came are listed at the end with the name
    // CoreBluetooth has cached.
    let mut listed = HashSet::new();
    let mut pending: Vec<(String, String, i64)> = Vec::new();
    central.scan(args.duration(), None, |f| {
        if listed.contains(&f.id) || f.rssi == NO_RSSI {
            return false;
        }
        match &f.local_name {
            Some(n) => {
                printer.row(&Row::new(n, rssi(f.rssi), &f.id));
                listed.insert(f.id.clone());
                pending.retain(|(id, _, _)| *id != f.id);
            }
            None if !pending.iter().any(|(id, _, _)| *id == f.id) => {
                pending.push((
                    f.id.clone(),
                    f.name().unwrap_or_default().to_owned(),
                    f.rssi,
                ));
            }
            None => {}
        }
        false
    })?;
    for (id, n, r) in pending {
        printer.row(&Row::new(&n, rssi(r), &id));
    }
    Ok(())
}

fn rssi(r: i64) -> i16 {
    r.clamp(i16::MIN.into(), i16::MAX.into()) as i16
}

pub fn proxy(args: ProxyArgs) -> i32 {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let code = match rt.block_on(proxy_async(args)) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("blessh: {e}");
            1
        }
    };
    // A read of stdin may still be blocked in a runtime thread; waiting for
    // it would keep the process alive after the session.
    rt.shutdown_background();
    code
}

/// Connects to a server and reads its INFO.
fn read_info(central: &Central, found: &Found) -> io::Result<String> {
    central.connect(&found.peripheral, STEP_TIMEOUT)?;
    let chars = central.discover(&found.peripheral, STEP_TIMEOUT)?;
    let info_char = chars
        .iter()
        .find(|(uuid, _)| *uuid == INFO_UUID.to_string())
        .map(|(_, c)| c.clone())
        .ok_or_else(|| io::Error::other("device does not provide the blessh service"))?;
    Ok(
        String::from_utf8_lossy(&central.read(&found.peripheral, &info_char, STEP_TIMEOUT)?)
            .into_owned(),
    )
}

/// A server this Mac is connected to already, which may not advertise
/// while the link is up: selected by identifier or by the name in its INFO.
fn connected_server(central: &Central, target: Option<&str>) -> Option<(Found, String)> {
    for f in central.connected() {
        let by_id = target.map_or(true, |t| f.id.eq_ignore_ascii_case(t));
        match read_info(central, &f) {
            Ok(info)
                if by_id
                    || protocol::info_name(&info)
                        .is_some_and(|n| target.is_some_and(|t| name::same(n, t))) =>
            {
                return Some((f, info));
            }
            Ok(_) => {}
            Err(e) => log::debug!("connected device {}: {e}", f.id),
        }
    }
    None
}

/// How long the scan looks for a server by name before the client also
/// tries the device it had under that name last time without hearing it.
const QUICK_SCAN: Duration = Duration::from_secs(5);

/// The server with a name, connected, and its INFO: one that advertises
/// the name, or a device that CoreBluetooth or this client remembers under
/// it while its name is not heard. If a short scan ends with neither, the
/// device this client had under the name last time is connected to without
/// waiting for its advertisement (a server may not advertise right after a
/// link went down, or not be heard), while the scan goes on. INFO tells
/// whether it is the server; if not, the scan goes on without that device.
///
/// All of this ends with the scan time. A server whose link is up by then
/// has the usual time to give its INFO.
fn by_name(central: &Central, wanted: &str, scan_timeout: Duration) -> io::Result<(Found, String)> {
    if let Some(c) = connected_server(central, Some(wanted)) {
        return Ok(c);
    }
    let known = crate::cache::device_of(wanted);
    let mut unheard = known.as_deref().and_then(|id| central.known(id));
    let mut short = unheard.is_some();
    let mut search = Search::new(wanted);
    // Only searching uses this time up, not a server that was the wrong one.
    let mut left = scan_timeout;
    loop {
        let limit = if short { QUICK_SCAN.min(left) } else { left };
        let direct = if short { None } else { unheard.take() };
        if let Some(d) = &direct {
            log::debug!("{wanted}: not heard, trying the known device {}", d.id);
        }
        // An error is final only once the known device had its try.
        let early = short || direct.is_some();
        let start = Instant::now();
        let found = central.scan(limit, direct.as_ref(), |f| {
            let remembered = known.as_ref() == Some(&f.id)
                || f.gap_name.as_deref().is_some_and(|n| name::same(n, wanted));
            search.hears(&f.id, f.local_name.as_deref(), remembered)
        })?;
        left = left.saturating_sub(start.elapsed());
        short = false;
        let Some(found) = found else {
            if left.is_zero() {
                return Err(io::Error::other(search.not_found()));
            }
            continue;
        };
        let heard = direct.is_none_or(|d| d.id != found.id);
        log::debug!(
            "{}: advertised name {:?}, CoreBluetooth's {:?}, in the devices file {known:?}",
            found.id,
            found.local_name,
            found.gap_name
        );
        match read_info(central, &found) {
            Ok(info) => match check_name(&info, &found.id, Some(wanted)) {
                // Not heard at all: only its INFO can say who it is.
                Ok(()) if heard || protocol::info_name(&info).is_some() => {
                    return Ok((found, info));
                }
                Ok(()) => log::debug!("{wanted}: known device {} has no name", found.id),
                Err(other) => {
                    log::debug!("{other}; scanning on");
                    central.disconnect(&found.peripheral);
                    unheard = unheard.filter(|d| d.id != found.id);
                    search.is_other(&other.id, &other.name);
                }
            },
            Err(e) if early => log::debug!("{wanted}: device {}: {e}", found.id),
            Err(e) => return Err(e),
        }
    }
}

/// The server on device `id`, which a scan just saw (`--device`):
/// connected without scanning again when CoreBluetooth knows it.
fn on_device(central: &Central, id: &str, scan_timeout: Duration) -> io::Result<(Found, String)> {
    if let Some(c) = connected_server(central, Some(id)) {
        return Ok(c);
    }
    if let Some(found) = central.known(id) {
        match read_info(central, &found) {
            Ok(info) => return Ok((found, info)),
            Err(e) => log::debug!("known device {id}: {e}"),
        }
    }
    let found = scan_for(central, Some(id), scan_timeout)?;
    let info = read_info(central, &found)?;
    Ok((found, info))
}

/// What the server offers this client.
struct Offer {
    info: String,
    attempts: Vec<protocol::Attempt>,
    /// Whether INFO moved the first attempt to the front.
    hinted: bool,
    /// The version of the channel to use.
    version: u8,
}

/// The version of the server's L2CAP channels to use: the only transport of
/// this client.
fn channel_version(info: &str) -> io::Result<u8> {
    let speaks = Speaks {
        l2cap: channel::VERSIONS,
        gatt: &[],
    };
    match versions::choose(info, &speaks) {
        Ok(Transports { l2cap: Some(v), .. }) => {
            crate::cli::advise_update(info, &speaks);
            Ok(v)
        }
        Ok(_) | Err(NoTransport::NotOffered) => Err(io::Error::other(
            "the server offers no L2CAP channel; the GATT stream is not available on macOS yet",
        )),
        Err(e) => Err(io::Error::other(e.to_string())),
    }
}

/// Finds the server, connects and reads INFO. CoreBluetooth calls block,
/// so this runs off the async runtime.
fn open(
    target: Option<String>,
    device: Option<String>,
    scan_timeout: Duration,
) -> io::Result<(Central, Found, Offer)> {
    let central = bluetooth()?;
    let (found, info) = match &device {
        Some(id) => on_device(&central, id, scan_timeout)?,
        None => match (wanted_name(target.as_deref()), target.as_deref()) {
            (Some(name), _) => by_name(&central, name, scan_timeout)?,
            (None, id) => match connected_server(&central, id) {
                Some(c) => c,
                None => {
                    let found = scan_for(&central, id, scan_timeout)?;
                    let info = read_info(&central, &found)?;
                    (found, info)
                }
            },
        },
    };
    if let Err(other) = check_name(&info, &found.id, wanted_name(target.as_deref())) {
        central.disconnect(&found.peripheral);
        return Err(io::Error::other(other));
    }
    if let Some(n) = protocol::info_name(&info) {
        crate::cache::put_device(n, &found.id);
    }
    info!("server info: {}", printable(&info));
    let version = match channel_version(&info) {
        Ok(v) => v,
        Err(e) => {
            central.disconnect(&found.peripheral);
            return Err(e);
        }
    };
    // For a server that says its controller has no LE Data Length
    // Extension, the first channel with a small receive MTU comes first.
    let (attempts, hinted) = protocol::attempts(&info, &CLIENT);
    let offer = Offer {
        info,
        attempts,
        hinted,
        version,
    };
    Ok((central, found, offer))
}

/// The server on a device, or the first one heard.
fn scan_for(central: &Central, id: Option<&str>, scan_timeout: Duration) -> io::Result<Found> {
    let mut search = id.map(Search::new);
    central
        .scan(scan_timeout, None, |f| {
            if let Some(s) = &mut search {
                s.hears(&f.id, f.local_name.as_deref(), false);
            }
            id.map_or(true, |id| f.id.eq_ignore_ascii_case(id))
        })?
        .ok_or_else(|| {
            let none = "no blessh server found".to_owned();
            io::Error::other(search.map_or(none, |s| s.not_found()))
        })
}

/// Opens the first of the server's channels that passes the handshake, and
/// says which in the transport line.
/// CoreBluetooth calls block, so they run off the async runtime; the
/// central travels with them.
async fn open_channel(
    mut central: Central,
    found: &Found,
    offer: &Offer,
    args: &ProxyArgs,
) -> Result<(Central, L2capStream, String)> {
    let attempts = &offer.attempts;
    let _opening = crate::cache::OpenLock::take(&found.id).await;
    let mut all_stalled = true;
    for (i, attempt) in attempts.iter().enumerate() {
        let psm = attempt.psm;
        // Small SDUs are slow, and a probe cut into them shows nothing
        // more than one of them does.
        let probe = attempt.small.map_or(args.probe, |s| s.min(args.probe));
        let next = if i + 1 < attempts.len() {
            "trying the next channel"
        } else {
            "no channel left"
        };
        let peripheral = found.peripheral.clone();
        let (c, opened) = tokio::task::spawn_blocking(move || {
            let r = central.open_channel(&peripheral, psm, STEP_TIMEOUT);
            (central, r)
        })
        .await?;
        central = c;
        let mut stream = match opened {
            Ok(s) => s,
            Err(e) => {
                warn!("L2CAP channel on PSM {psm}: {e}; {next}");
                all_stalled = false;
                continue;
            }
        };
        match channel::client(
            &mut stream,
            offer.version,
            probe,
            Duration::from_secs(args.stall_timeout),
            Duration::from_secs(args.handshake_timeout),
        )
        .await
        {
            Ok(ok) => {
                log::debug!(
                    "channel on PSM {psm}: handshake version {} in {} ms",
                    ok.version,
                    ok.elapsed.as_millis()
                );
                // A channel chosen on the server's word is a slow one, and
                // nothing else would show it.
                let why = if offer.hinted && i == 0 {
                    " (the server's controller has no Data Length Extension)"
                } else {
                    ""
                };
                return Ok((central, stream, format!("l2cap, psm {psm}{why}")));
            }
            Err(e) if e.ends_connection() => return Err(e.to_string().into()),
            Err(e) => {
                warn!("L2CAP channel on PSM {psm}: {e}; {next}");
                all_stalled &= matches!(e, channel::ClientError::Stalled { .. });
            }
        }
    }
    Err(protocol::no_transport(
        &offer.info,
        all_stalled,
        "the GATT stream is not available on macOS yet",
        &CLIENT,
    )
    .into())
}

/// The name of the server in the transport line: the one in its INFO;
/// without one there, the name the device was `found` under, which may be
/// one CoreBluetooth remembers from before.
fn session_name<'a>(info: &'a str, found: Option<&'a str>) -> &'a str {
    protocol::info_name(info).or(found).unwrap_or_default()
}

async fn proxy_async(args: ProxyArgs) -> Result<i32> {
    crate::cache::remove_channels();
    if args.gatt {
        return Err("the GATT stream is not available on macOS yet".into());
    }
    let (target, device) = (args.target.clone(), args.device.clone());
    let scan_timeout = Duration::from_secs(args.scan_timeout);
    let (central, found, offer) =
        tokio::task::spawn_blocking(move || open(target, device, scan_timeout)).await??;
    let (central, stream, how) = open_channel(central, &found, &offer, &args).await?;
    eprintln!(
        "blessh: {} {}: {how}",
        printable(session_name(&offer.info, found.name())),
        found.id
    );
    let stdio = bridge::stdio()?;
    // The link going down ends the session even when the channel's streams
    // do not report it.
    let stop = Arc::new(AtomicBool::new(false));
    let watch_stop = stop.clone();
    let watched = found.peripheral.clone();
    let watcher = tokio::task::spawn_blocking(move || {
        let lost = central.wait_disconnected(&watched, &watch_stop);
        (central, lost)
    });
    tokio::pin!(watcher);
    let relay = relay::run(stream, stdio, corebluetooth::is_link_end, stop_signal()?);
    let (outcome, central) = tokio::select! {
        outcome = relay => {
            stop.store(true, Ordering::SeqCst);
            let (central, _) = (&mut watcher).await?;
            (outcome, central)
        }
        watched = &mut watcher => {
            let (_, lost) = watched?;
            warn!("link lost: {}", lost.unwrap_or_default());
            return Ok(3);
        }
    };
    if !args.keep_link {
        central.disconnect(&found.peripheral);
    }
    let outcome = outcome?;
    log::debug!(
        "session ended: {:?}, {} bytes from the server, {} bytes to it",
        outcome.end,
        outcome.from_peer,
        outcome.to_peer
    );
    Ok(match outcome.end {
        End::Local | End::Cancelled | End::Peer(None) => 0,
        End::Peer(Some(e)) => {
            warn!("channel ended: {e}");
            3
        }
    })
}

#[cfg(test)]
mod tests {
    use super::session_name;

    #[test]
    fn the_session_has_the_name_in_info() {
        let info = "name=new-pi;psm=128;chan=1";
        assert_eq!(session_name(info, Some("old-pi")), "new-pi");
        assert_eq!(session_name(info, None), "new-pi");
        for no_name in ["psm=128;chan=1", "name=bad name;psm=128"] {
            assert_eq!(session_name(no_name, Some("my-pi")), "my-pi", "{no_name}");
            assert_eq!(session_name(no_name, None), "", "{no_name}");
        }
    }
}
