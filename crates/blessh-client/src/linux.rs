//! Linux client: bluetoothd (through bluer) scans for the server; the LE
//! link is then made through the kernel by this process, which reads INFO
//! over its own ATT channel and runs the session over an L2CAP channel.
//! bluetoothd's GATT client is used only for the GATT stream (`--gatt`, or
//! a server without an L2CAP channel) and for a device that is already
//! connected through bluetoothd.
//!
//! The direct link matters: bluetoothd connects a dual-mode device such as
//! a Mac over BR/EDR, and on any LE link it discovers the peer's services
//! and probes them with its profiles, which on a server that exposes a
//! service needing encryption (BLE MIDI from PipeWire) ends in a pairing
//! request and a lost link. On a link whose ATT channel this process holds,
//! bluetoothd does neither.

use std::{collections::HashSet, error::Error, future::Future, sync::Arc, time::Duration};

use blessh_ble::bluez::{self, AttLink, GattRx, GattTx};
use blessh_core::{
    bridge::{self, Outcome, PacketTx},
    channel,
    link::Link,
    name,
    protocol::{self, printable, CloseReason, INFO_UUID, RX_UUID, SERVICE_UUID, TX_UUID},
    relay::{self, End},
    versions::{self, NoTransport, Speaks, Transports},
};
use bluer::{
    gatt::{
        remote::{Characteristic, CharacteristicWriteRequest},
        WriteOp,
    },
    Adapter, AdapterEvent, Address, Device, DiscoveryFilter, DiscoveryTransport,
};
use futures::StreamExt;
use log::{debug, info, warn};

use crate::{
    cli::{stop_signal, wanted_name, ProxyArgs, ScanArgs},
    listing::{Printer, Row},
    search::{check_name, OtherServer, Search},
};

/// How long making the LE link may take (the device must be advertising).
const LINK_TIMEOUT: Duration = Duration::from_secs(20);
/// How long one ATT request may take.
const ATT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long opening the L2CAP channel may take, link setup included.
const L2CAP_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// How long bluetoothd may take to discover the server's services.
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(20);
/// How long another blessh may take to learn the PSM of a server it is
/// connecting to.
const PSM_WAIT: Duration = Duration::from_secs(5);
/// How long `--keep-link` keeps the link up after the session.
const KEEP_LINK: Duration = Duration::from_secs(5);

type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub fn scan(args: ScanArgs) -> i32 {
    run(scan_async(args))
}

pub fn proxy(args: ProxyArgs) -> i32 {
    run(proxy_async(args))
}

fn run(f: impl Future<Output = Result<i32>>) -> i32 {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let code = match rt.block_on(f) {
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

/// Names the Bluetooth adapter for the scan and the proxy alike, the list's
/// own scan included; `--adapter` wins.
const ADAPTER_ENV: &str = "BLESSH_ADAPTER";

/// The adapter asked for: the option, else the variable; empty is not set.
fn adapter_name(flag: Option<&str>, var: Option<String>) -> Option<String> {
    flag.map(str::to_owned)
        .filter(|n| !n.is_empty())
        .or(var.filter(|n| !n.is_empty()))
}

async fn adapter(flag: Option<&str>) -> Result<Adapter> {
    let chosen = adapter_name(flag, std::env::var(ADAPTER_ENV).ok());
    let session = bluer::Session::new().await?;
    let mut names = session.adapter_names().await?;
    names.sort();
    let adapter = match chosen.as_deref() {
        Some(n) => match blessh_ble::bluez::find_adapter(&session, n).await? {
            Some(a) => a,
            None => return Err(no_adapter(Some(n), &names).into()),
        },
        None if names.is_empty() => return Err(no_adapter(None, &names).into()),
        None => session.default_adapter().await?,
    };
    if !adapter.is_powered().await? {
        let others: Vec<String> = names.into_iter().filter(|n| n != adapter.name()).collect();
        return Err(adapter_off(
            adapter.name(),
            &blessh_ble::bluez::power_hint(adapter.name()),
            &others,
        )
        .into());
    }
    Ok(adapter)
}

/// The message for an adapter that is not there.
fn no_adapter(asked: Option<&str>, names: &[String]) -> String {
    match (asked, names.is_empty()) {
        (Some(n), false) => format!(
            "no Bluetooth adapter {n}; this machine has {}",
            names.join(", ")
        ),
        (Some(n), true) => {
            format!("no Bluetooth adapter {n}; this machine has no Bluetooth adapter")
        }
        (None, _) => "this machine has no Bluetooth adapter".into(),
    }
}

/// The message for an adapter that is off: why, what switches it on, and
/// the other adapters of the machine.
fn adapter_off(name: &str, hint: &str, others: &[String]) -> String {
    let mut msg = format!("Bluetooth adapter {name} is off: {hint}");
    if !others.is_empty() {
        msg.push_str(&format!(
            "\nother adapters: {}; choose one with --adapter or {ADAPTER_ENV}",
            others.join(", ")
        ));
    }
    msg
}

async fn scan_async(args: ScanArgs) -> Result<i32> {
    let adapter = adapter(args.adapter.as_deref()).await?;
    let mut printer = Printer::new(args.format);
    find(&adapter, None, args.duration(), Some(&mut printer)).await?;
    Ok(0)
}

/// Writes each frame with response through D-Bus.
struct RequestTx(Characteristic);

impl PacketTx for RequestTx {
    async fn send(&mut self, pkt: &[u8]) -> std::io::Result<()> {
        let req = CharacteristicWriteRequest {
            op_type: WriteOp::Request,
            ..Default::default()
        };
        self.0
            .write_ext(pkt, &req)
            .await
            .map_err(std::io::Error::other)
    }
}

/// How many times making the LE link is tried: connection setup fails now
/// and then over the air (HCI status 0x3e, which the kernel reports as
/// ENOSYS) or times out.
const LINK_ATTEMPTS: u32 = 3;

/// The error for a link that could not be made. The kernel's text for a
/// setup that failed over the air, "Function not implemented", says
/// something else.
fn link_failed(e: std::io::Error) -> Box<dyn Error> {
    if e.raw_os_error() == Some(libc::ENOSYS) {
        return format!(
            "the Bluetooth link could not be set up ({LINK_ATTEMPTS} tries); \
             try again, closer to the server"
        )
        .into();
    }
    e.into()
}

/// Makes the LE link and reads INFO.
async fn probe(
    local: Address,
    dev: &Device,
    disconnect: impl FnOnce() -> bool,
) -> Result<(AttLink, String)> {
    let peer_type = dev.address_type().await?;
    let mut attempt = 1;
    let link = loop {
        match AttLink::connect(local, dev.address(), peer_type, LINK_TIMEOUT).await {
            Ok(l) => break l,
            Err(e) if attempt < LINK_ATTEMPTS && e.raw_os_error() != Some(libc::EBUSY) => {
                debug!("{}: link setup failed: {e}; retrying", dev.address());
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            Err(e) => return Err(link_failed(e)),
        }
    };
    match link.read_info(ATT_TIMEOUT).await {
        Ok(info) => Ok((link, info)),
        Err(e) => {
            release(dev, link, disconnect()).await;
            Err(format!("cannot read the server's INFO: {e}").into())
        }
    }
}

/// Finds the server: by address or name; None when the time is over. With
/// `list`, prints every server instead, once its name and signal strength are known
/// (servers whose name never came at the end).
///
/// The name is the one bluetoothd has for the device, which it does not say
/// the source of: the one the server advertises, once that was heard, or
/// one from before (the GAP device name, read once over some connection, or
/// the name another server had at this address). INFO tells after the link
/// is made.
async fn find(
    adapter: &Adapter,
    mut search: Option<&mut Search>,
    timeout: Duration,
    mut list: Option<&mut Printer>,
) -> Result<Option<Device>> {
    let target = search.as_ref().map(|s| s.wanted().to_owned());
    let target = target.as_deref();
    if let Some(addr) = target.and_then(|t| t.parse::<Address>().ok()) {
        if let Ok(dev) = adapter.device(addr) {
            if dev.is_connected().await.unwrap_or(false)
                || dev.uuids().await.ok().flatten().is_some()
            {
                return Ok(Some(dev));
            }
        }
    }
    if let Some(s) = search.as_deref_mut() {
        if let Some(dev) = linked(adapter, s).await? {
            return Ok(Some(dev));
        }
    }
    // Without the service UUID as a filter: with it, BlueZ may not record
    // the name a server sends in its scan response. Devices are matched by
    // their advertised UUIDs below.
    if let Err(e) = adapter
        .set_discovery_filter(DiscoveryFilter {
            transport: DiscoveryTransport::Le,
            ..Default::default()
        })
        .await
    {
        debug!("cannot set the discovery filter: {e}");
    }
    // bluetoothd may not answer StartDiscovery while another process
    // connects to a device; the devices it knows are checked meanwhile.
    let mut events = start_discovery(adapter).await?;
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    // Advertised UUIDs and names can arrive after DeviceAdded, so devices
    // are re-checked until they match or the scan ends.
    // Devices BlueZ already knows produce no DeviceAdded event.
    let mut candidates: Vec<Address> = adapter.device_addresses().await?;
    let mut listed: HashSet<Address> = HashSet::new();
    // Servers listed without a name if none comes before the scan ends.
    let mut unnamed: Vec<(Address, i16)> = Vec::new();
    let mut recheck = tokio::time::interval(Duration::from_millis(500));
    loop {
        tokio::select! {
            _ = &mut deadline => {
                if let Some(printer) = list {
                    for (addr, rssi) in unnamed {
                        printer.row(&Row::new("", rssi, &addr.to_string()));
                    }
                }
                return Ok(None);
            }
            ev = async { events.as_mut()?.next().await }, if events.is_some() => {
                if let Some(AdapterEvent::DeviceAdded(addr)) = ev {
                    if !candidates.contains(&addr) {
                        candidates.push(addr);
                    }
                }
            }
            _ = recheck.tick() => {
                if events.is_none() {
                    events = start_discovery(adapter).await?;
                }
                for addr in adapter.device_addresses().await? {
                    if !candidates.contains(&addr) {
                        candidates.push(addr);
                    }
                }
            }
        }
        for addr in candidates.clone() {
            let dev = adapter.device(addr)?;
            let target_addr = target.is_some_and(|t| t.eq_ignore_ascii_case(&addr.to_string()));
            let advertises = dev
                .uuids()
                .await
                .ok()
                .flatten()
                .unwrap_or_default()
                .contains(&SERVICE_UUID);
            // Heard in this scan, or connected: bluetoothd also keeps
            // devices from earlier scans with their service UUIDs, for
            // example a server that advertised under another address once.
            let heard = dev.rssi().await.ok().flatten().is_some()
                || dev.is_connected().await.unwrap_or(false);
            let name = dev.name().await.ok().flatten().unwrap_or_default();
            let alias = dev.alias().await.unwrap_or_default();
            // bluetoothd forgets the UUIDs a device advertised when a link
            // to it drops, until it hears it again, and a server may not
            // advertise while connected: a device seen in this scan or
            // connected whose name matches is a candidate all the same, and
            // its INFO tells.
            let named =
                list.is_none() && target.is_some_and(|t| is_named(t, &name, &alias)) && heard;
            if !is_candidate(advertises, heard, target_addr, named) {
                continue;
            }
            if let Some(printer) = list.as_deref_mut() {
                // A device bluetoothd knows but did not hear in this scan
                // has no RSSI.
                if let Some(rssi) = dev.rssi().await.ok().flatten() {
                    if name.is_empty() {
                        if !listed.contains(&addr) && !unnamed.iter().any(|(a, _)| *a == addr) {
                            unnamed.push((addr, rssi));
                        }
                    } else if listed.insert(addr) {
                        unnamed.retain(|(a, _)| *a != addr);
                        printer.row(&Row::new(&name, rssi, &addr.to_string()));
                    }
                }
                continue;
            }
            // An alias somebody gave the device counts as its name.
            let name = target.filter(|t| name::same(t, &alias)).unwrap_or(&name);
            if let Some(s) = search.as_deref_mut() {
                if s.hears(&addr.to_string(), Some(name), false) || target_addr {
                    return Ok(Some(dev));
                }
            }
        }
    }
}

/// The server with the name looked for, if this machine has a link to it
/// already, as with another session open. It is found without a scan: when
/// a scan hears a server that this machine is connected to, bluetoothd takes
/// the link down 30 s later, and the sessions on it end (docs/client.md,
/// "Known limits"). INFO tells whether it is the right one, as after a scan.
async fn linked(adapter: &Adapter, search: &mut Search) -> Result<Option<Device>> {
    for addr in adapter.device_addresses().await? {
        let dev = adapter.device(addr)?;
        if !dev.is_connected().await.unwrap_or(false) {
            continue;
        }
        let name = dev.name().await.ok().flatten().unwrap_or_default();
        let alias = dev.alias().await.unwrap_or_default();
        let wanted = search.wanted().to_owned();
        if is_named(&wanted, &name, &alias) && search.hears(&addr.to_string(), Some(&wanted), false)
        {
            debug!("{addr}: this machine has a link to it; no scan");
            return Ok(Some(dev));
        }
    }
    Ok(None)
}

/// Whether bluetoothd knows a device under the name asked for: the name it
/// has for it, or an alias somebody gave it.
fn is_named(wanted: &str, name: &str, alias: &str) -> bool {
    name::same(wanted, name) || name::same(wanted, alias)
}

/// Whether a device bluetoothd knows can be the server: the address asked
/// for, a device with the name asked for that is in range, or one heard
/// advertising the service in this scan.
fn is_candidate(advertises: bool, heard: bool, target_addr: bool, named: bool) -> bool {
    target_addr || named || (advertises && heard)
}

type Discovery = std::pin::Pin<Box<dyn futures::Stream<Item = AdapterEvent> + Send>>;

/// How long bluetoothd may take to start discovery.
const DISCOVERY_START_TIMEOUT: Duration = Duration::from_secs(2);

/// Starts discovery; None if bluetoothd does not (yet), for example while
/// another process connects to a device. The caller tries again later.
async fn start_discovery(adapter: &Adapter) -> bluer::Result<Option<Discovery>> {
    match tokio::time::timeout(DISCOVERY_START_TIMEOUT, adapter.discover_devices()).await {
        Ok(Ok(events)) => Ok(Some(Box::pin(events))),
        Ok(Err(e))
            if matches!(
                e.kind,
                bluer::ErrorKind::InProgress | bluer::ErrorKind::NotReady
            ) =>
        {
            debug!("bluetoothd did not start discovery: {e}");
            Ok(None)
        }
        Ok(Err(e)) => Err(e),
        Err(_) => {
            debug!("bluetoothd did not start discovery in time");
            Ok(None)
        }
    }
}

struct Chars {
    info: Option<Characteristic>,
    rx: Characteristic,
    tx: Characteristic,
}

async fn characteristics(dev: &Device) -> bluer::Result<Option<Chars>> {
    for service in dev.services().await? {
        if service.uuid().await? != SERVICE_UUID {
            continue;
        }
        let (mut info, mut rx, mut tx) = (None, None, None);
        for c in service.characteristics().await? {
            match c.uuid().await? {
                u if u == INFO_UUID => info = Some(c),
                u if u == RX_UUID => rx = Some(c),
                u if u == TX_UUID => tx = Some(c),
                _ => {}
            }
        }
        if let (Some(rx), Some(tx)) = (rx, tx) {
            return Ok(Some(Chars { info, rx, tx }));
        }
    }
    Ok(None)
}

/// `Channels` from the `[GATT]` section of BlueZ's main.conf, if set.
fn eatt_channels(conf: &str) -> Option<u8> {
    let mut section = "";
    let mut channels = None;
    for line in conf.lines().map(str::trim) {
        if let Some(s) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = s;
        } else if let Some((k, v)) = line.split_once('=') {
            if section == "GATT" && k.trim() == "Channels" {
                channels = v.trim().parse().ok();
            }
        }
    }
    channels
}

/// Why this machine's BlueZ may open several ATT bearers (EATT), which the
/// GATT stream does not support. BlueZ before 5.67 does so by default.
fn eatt_hint() -> Option<String> {
    // EATT needs the kernel's ECRED L2CAP mode; the server package turns it
    // off on BlueZ before 5.67 (docs/linux.md, "Bookworm").
    let ecred = std::fs::read_to_string("/sys/module/bluetooth/parameters/enable_ecred");
    if ecred.is_ok_and(|v| v.trim() == "N") {
        return None;
    }
    let conf = std::fs::read_to_string("/etc/bluetooth/main.conf").unwrap_or_default();
    match eatt_channels(&conf) {
        Some(n) if n > 1 => return Some(format!("Channels = {n} in /etc/bluetooth/main.conf")),
        Some(_) => return None,
        None => {}
    }
    let out = std::process::Command::new("bluetoothctl")
        .arg("--version")
        .output()
        .ok()?;
    let version = String::from_utf8_lossy(&out.stdout);
    let version = version.trim().rsplit(' ').next()?.to_owned();
    let (major, minor) = version.split_once('.')?;
    let old = (major.parse::<u32>().ok()?, minor.parse::<u32>().ok()?) < (5, 67);
    old.then(|| format!("BlueZ {version} enables EATT by default"))
}

/// What the blessh instances of one user share about a device: a lock,
/// held shared while connected, so that the last one to leave can tell it
/// is the last (and disconnect a link bluetoothd holds), and the server's
/// INFO, for an instance that finds the ATT channel taken by another one
/// and opens its channel over the same link: a link has one ATT channel,
/// which the kernel gives to one socket, so that instance cannot read INFO
/// itself, neither directly nor through bluetoothd, which has no ATT
/// channel on such a link.
struct DeviceLock(Option<std::fs::File>);

impl DeviceLock {
    /// The file's name.
    fn name(addr: Address) -> String {
        format!("blessh-{}.lock", addr.to_string().replace(':', ""))
    }

    async fn shared(addr: Address) -> Self {
        let name = Self::name(addr);
        let file = match crate::cache::open_lock(&name, true) {
            Ok(f) => f,
            Err(e) => {
                debug!("cannot open the lock file {name}, not sharing the link: {e}");
                return Self(None);
            }
        };
        for attempt in 0..100 {
            if Self::join(&file) {
                return Self(Some(file));
            }
            if attempt == 0 {
                info!("waiting for another blessh to release {addr}");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        warn!("another blessh still uses {addr}, connecting anyway");
        Self(None)
    }

    /// Takes the shared lock, unless another instance is just leaving. An
    /// instance that finds nobody else here clears the file: what is in it
    /// belongs to an earlier link and was left by one that could not clean
    /// up (it was killed, for example).
    fn join(file: &std::fs::File) -> bool {
        use std::os::fd::AsRawFd;
        let lock = |how| unsafe { libc::flock(file.as_raw_fd(), how | libc::LOCK_NB) } == 0;
        if lock(libc::LOCK_EX) {
            let _ = file.set_len(0);
        }
        lock(libc::LOCK_SH)
    }

    /// True when no other blessh uses the device any more.
    /// Called on the way out only: a failed conversion to the exclusive
    /// lock drops the shared one as well (flock(2)). The last one clears
    /// the PSM, which is valid only while a link is up.
    fn last_user(&self) -> bool {
        use std::os::fd::AsRawFd;
        match &self.0 {
            Some(f) => {
                let last =
                    (unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }) == 0;
                if last {
                    let _ = f.set_len(0);
                }
                last
            }
            None => true,
        }
    }

    /// Takes the shared lock again after `last_user`, if nobody holds the
    /// exclusive one.
    fn reshare(&self) {
        use std::os::fd::AsRawFd;
        if let Some(f) = &self.0 {
            unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) };
        }
    }

    /// The channels another blessh that uses the device now has written.
    fn psms(&self) -> Vec<u16> {
        self.channels()
            .map(|s| protocol::info_psms(&s))
            .unwrap_or_default()
    }

    /// The server's INFO as another blessh that uses the device now read
    /// it.
    fn channels(&self) -> Option<String> {
        self.read().filter(|s| !protocol::info_psms(s).is_empty())
    }

    /// Whether another blessh is still making the link.
    fn connecting(&self) -> bool {
        let Some(s) = self.read() else {
            return false;
        };
        let me = std::process::id() as i32;
        s.lines()
            .filter_map(|l| l.strip_prefix("connecting="))
            .filter_map(|p| p.parse::<i32>().ok())
            .any(|pid| pid != me && unsafe { libc::kill(pid, 0) } == 0)
    }

    fn read(&self) -> Option<String> {
        use std::io::{Read, Seek};
        let mut f = self.0.as_ref()?;
        let mut s = String::new();
        f.rewind().ok()?;
        f.read_to_string(&mut s).ok()?;
        Some(s.trim().to_owned())
    }

    fn write(&self, state: &str) {
        use std::io::{Seek, Write};
        if let Some(mut f) = self.0.as_ref() {
            let _ = f.set_len(0);
            let _ = f.rewind();
            let _ = writeln!(f, "{state}");
        }
    }

    /// Writes what `info` says that holds for every instance on the link.
    fn set_channels(&self, info: &str) {
        self.write(&shared_info(info));
    }

    /// Notes that this process is about to make the link; the PSM replaces
    /// the notes once known.
    fn set_connecting(&self) {
        use std::io::{Seek, SeekFrom, Write};
        if let Some(mut f) = self.0.as_ref() {
            if self.psms().is_empty() && f.seek(SeekFrom::End(0)).is_ok() {
                let _ = writeln!(f, "connecting={}", std::process::id());
            }
        }
    }
}

/// Connects through bluetoothd, for the GATT stream.
async fn connect_through_bluetoothd(dev: &Device) -> Result<()> {
    // A link that is still going down (the previous client just left)
    // looks connected, and then drops while bluetoothd discovers the
    // services: connect once more in that case.
    let mut again = true;
    loop {
        if !dev.is_connected().await? {
            let mut attempt = 0;
            loop {
                match dev.connect().await {
                    Ok(()) => break,
                    Err(e) if attempt < 2 => {
                        debug!("connect failed: {e}, retrying");
                        attempt += 1;
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }
        // Connect returns before bluetoothd has discovered the services.
        let deadline = tokio::time::Instant::now() + RESOLVE_TIMEOUT;
        loop {
            if dev.is_services_resolved().await? {
                return Ok(());
            }
            if !dev.is_connected().await? {
                break;
            }
            if tokio::time::Instant::now() > deadline {
                return Err("bluetoothd did not discover the server's services in time".into());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        if !again {
            return Err(
                "the link dropped while bluetoothd discovered the server's services; \
                        it may have found a service that needs encryption and asked the \
                        server to pair (docs/client.md, \"Linux\")"
                    .into(),
            );
        }
        debug!("the link dropped during service discovery, connecting again");
        again = false;
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// The part of INFO that instances of blessh on one link share: all of it
/// but what belongs to one read (`mtu`) or one moment (`busy`), so that an
/// instance that cannot read INFO chooses its attempts as the one that
/// read it does. What no value of INFO has, a line break above all, is
/// replaced: the file has other lines, and INFO is a stranger's.
fn shared_info(info: &str) -> String {
    let pairs: Vec<&str> = info
        .split(';')
        .filter(|kv| !matches!(kv.split_once('='), Some(("mtu" | "busy", _)) | None))
        .collect();
    pairs
        .join(";")
        .chars()
        .map(|c| if c.is_ascii_graphic() { c } else { '?' })
        .collect()
}

async fn proxy_async(args: ProxyArgs) -> Result<i32> {
    crate::cache::remove_channels();
    let adapter = adapter(args.adapter.as_deref()).await?;
    let local = adapter.address().await?;
    let hci = blessh_ble::hci::index(adapter.name());
    let device = args.device.as_deref();
    let mut search = Search::new(device.unwrap_or(&args.target));
    // Only scanning uses this time up, not a server that was the wrong one.
    let mut left = Duration::from_secs(args.scan_timeout);
    loop {
        let start = tokio::time::Instant::now();
        let Some(dev) = find(&adapter, Some(&mut search), left, None).await? else {
            return Err(search.not_found().into());
        };
        left = left.saturating_sub(start.elapsed());
        let e = match on_device(local, hci, &dev, &args).await {
            Err(e) => e,
            ended => return ended,
        };
        // A device that was found by name and is another server: the scan
        // goes on without it.
        match e.downcast::<OtherServer>() {
            Ok(other) if device.is_none() => {
                debug!("{other}; scanning on");
                search.is_other(&other.id, &other.name);
            }
            Ok(other) => return Err(other),
            Err(e) => return Err(e),
        }
    }
}

/// Connects to the server on a device, runs the session and takes down the
/// link that this client made.
async fn on_device(
    local: Address,
    hci: Option<u16>,
    dev: &Device,
    args: &ProxyArgs,
) -> Result<i32> {
    let addr = dev.address();
    // A link that is up before this client makes one, and that no other
    // blessh shares, belongs to someone else: the peer connected to this
    // machine's own server, or another program. Taking it down on the way
    // out would end their sessions.
    let foreign = dev.is_connected().await.unwrap_or(false) && !others_use(addr);
    let lock = DeviceLock::shared(addr).await;
    info!("connecting to {addr}");
    let result = session(local, hci, dev, args, &lock, foreign).await;
    if args.keep_link {
        tokio::time::sleep(KEEP_LINK).await;
    } else if lock.last_user() && !foreign && dev.is_connected().await.unwrap_or(false) {
        let _ = dev.disconnect().await;
    } else if foreign {
        debug!("{addr}: leaving up the link this client did not make");
    }
    result
}

/// Runs the session over the best transport the server offers. A `foreign`
/// link, one this client did not make, is left up.
async fn session(
    local: Address,
    hci: Option<u16>,
    dev: &Device,
    args: &ProxyArgs,
    lock: &DeviceLock,
    foreign: bool,
) -> Result<i32> {
    let addr = dev.address();
    let wanted = wanted_name(&args.target);
    let bluez_name = dev.name().await.ok().flatten().unwrap_or_default();
    if args.gatt {
        // INFO first, over a link of this client: towards a server without
        // the stream (a Mac) bluetoothd can take minutes to connect, and
        // there is nothing to connect for.
        if !dev.is_connected().await.unwrap_or(false) {
            lock.set_connecting();
            match probe(local, dev, || lock.last_user()).await {
                Ok((link, i)) => {
                    let right = check_name(&i, &addr.to_string(), wanted);
                    let offered = transports(&i, true);
                    release(dev, link, lock.last_user()).await;
                    lock.reshare();
                    right?;
                    offered?;
                }
                Err(e) => {
                    lock.reshare();
                    debug!("{addr}: no INFO before bluetoothd connects: {e}");
                }
            }
        }
        return bluetoothd_session(local, hci, dev, args, &bluez_name, None, true).await;
    }
    // EBUSY: this machine already has an ATT channel to the server. Another
    // blessh made the link and shares its PSM (or is still making it), or a
    // link that is going down still holds it, or bluetoothd does.
    lock.set_connecting();
    let start = tokio::time::Instant::now();
    let (link, info, shared) = loop {
        match probe(local, dev, || !foreign && lock.last_user()).await {
            Ok((link, info)) => break (Some(link), Some(info), None),
            Err(e) if is_busy(e.as_ref()) => {}
            Err(e) => return Err(format!("{addr}: {e}").into()),
        }
        if let Some(c) = lock.channels() {
            debug!("{addr}: the link is shared, channels from another blessh: {c}");
            break (None, None, Some(c));
        }
        let waited = start.elapsed();
        if waited > PSM_WAIT && !(lock.connecting() && waited < LINK_TIMEOUT + ATT_TIMEOUT) {
            debug!("{addr}: bluetoothd holds the link");
            return bluetoothd_session(local, hci, dev, args, &bluez_name, None, false).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    let name = info
        .as_deref()
        .and_then(|i| protocol::info_name(i))
        .map_or(bluez_name.clone(), str::to_owned);
    if let Some(i) = &info {
        info!("server info: {}", printable(i));
    }
    // What is known about the server's channels: its INFO, or what the
    // blessh that read it shares.
    let channels = info.clone().or(shared).unwrap_or_default();
    let ended = match check_name(&channels, &addr.to_string(), wanted) {
        Ok(()) => {
            channel_session(local, hci, dev, link.as_ref(), &channels, &name, args, lock).await
        }
        Err(e) => Err(e.into()),
    };
    // However that ended, this is the one place that gives the link up. The
    // GATT stream needs bluetoothd's GATT client, so the link must then be
    // bluetoothd's.
    let go_on = matches!(ended, Ok(None));
    if let Some(l) = link {
        let disconnect = !foreign && (go_on || !args.keep_link) && lock.last_user();
        release(dev, l, disconnect).await;
    }
    if let Some(code) = ended? {
        return Ok(code);
    }
    lock.reshare();
    for _ in 0..50 {
        if !dev.is_connected().await? {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    bluetoothd_session(local, hci, dev, args, &name, info, true).await
}

/// The session over an L2CAP channel of a server whose INFO is known, on the
/// `link` of this client or on one another blessh made. None if no channel
/// works, or none has a version for this client, and the GATT stream is
/// left to use.
#[allow(clippy::too_many_arguments)]
async fn channel_session(
    local: Address,
    hci: Option<u16>,
    dev: &Device,
    link: Option<&AttLink>,
    info: &str,
    name: &str,
    args: &ProxyArgs,
    lock: &DeviceLock,
) -> Result<Option<i32>> {
    let addr = dev.address();
    let usable = transports(info, false)?;
    let Some(version) = usable.l2cap else {
        return Ok(None);
    };
    lock.set_channels(info);
    let peer_type = dev.address_type().await?;
    match open_channel(local, hci, addr, peer_type, info, version, args).await? {
        Opened::Channel(stream, how) => {
            eprintln!("blessh: {} {addr}: {how}", printable(name));
            let relay = async {
                let code = relay_channel(stream).await;
                if args.keep_link {
                    tokio::time::sleep(KEEP_LINK).await;
                }
                code
            };
            // The link stays up and the server's bluetoothd keeps getting
            // answers while the ATT channel is served.
            let serve = async {
                if let Some(l) = link {
                    let e = l.serve().await;
                    debug!("ATT channel ended: {e}");
                }
                std::future::pending::<()>().await
            };
            tokio::select! {
                code = relay => code.map(Some),
                () = serve => unreachable!("serve never ends"),
            }
        }
        Opened::None { why } if usable.gatt.is_none() => Err(why.into()),
        Opened::None { .. } => {
            warn!("no L2CAP channel works; using the GATT stream");
            Ok(None)
        }
    }
}

/// Closes a link this process made. With `disconnect`, the link is taken
/// down before the ATT channel is closed: otherwise bluetoothd takes over
/// the ATT channel of the link that is still up, starts discovering the
/// server's services and, cut off by the disconnect, keeps the device as
/// one without services, ignoring the service UUID it advertises until it
/// restarts.
async fn release(dev: &Device, link: AttLink, disconnect: bool) {
    if disconnect {
        let _ = tokio::time::timeout(Duration::from_secs(3), dev.disconnect()).await;
        for _ in 0..30 {
            if !dev.is_connected().await.unwrap_or(false) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    drop(link);
}

/// Whether another blessh of this user holds the device's lock.
fn others_use(addr: Address) -> bool {
    use std::os::fd::AsRawFd;
    match crate::cache::open_lock(&DeviceLock::name(addr), false) {
        Ok(f) => (unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }) != 0,
        Err(_) => false,
    }
}

fn is_busy(e: &(dyn Error + 'static)) -> bool {
    e.downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.raw_os_error() == Some(libc::EBUSY))
}

/// A session over a link bluetoothd holds: the L2CAP channel if the
/// server offers one, else the GATT stream. With `gatt_only` the stream
/// alone: the user asked for it, or the channels were tried already.
async fn bluetoothd_session(
    local: Address,
    hci: Option<u16>,
    dev: &Device,
    args: &ProxyArgs,
    name: &str,
    info: Option<String>,
    gatt_only: bool,
) -> Result<i32> {
    let addr = dev.address();
    connect_through_bluetoothd(dev).await?;
    let Some(chars) = characteristics(dev).await? else {
        return Err("device does not provide the blessh service".into());
    };
    // An INFO that was read before the channels were tried says who held
    // the GATT stream then, not now.
    let mut stale = info.is_some();
    let mut info = match info {
        Some(i) => Some(i),
        None => {
            let read = read_info(&chars).await;
            if let Some(i) = &read {
                info!("server info: {}", printable(i));
            }
            read
        }
    };
    let channels = info.as_deref().unwrap_or_default();
    check_name(channels, &addr.to_string(), wanted_name(&args.target))?;
    let usable = transports(channels, gatt_only)?;
    if let Some(version) = usable.l2cap {
        let peer_type = dev.address_type().await?;
        match open_channel(local, hci, addr, peer_type, channels, version, args).await? {
            Opened::Channel(stream, how) => {
                eprintln!("blessh: {} {addr}: {how}", printable(name));
                return relay_channel(stream).await;
            }
            Opened::None { why } if usable.gatt.is_none() => return Err(why.into()),
            Opened::None { .. } => {}
        }
        warn!("no L2CAP channel works; using the GATT stream");
        stale = true;
    }
    if stale {
        if let Some(i) = read_info(&chars).await {
            debug!("server info before subscribing: {}", printable(&i));
            info = Some(i);
        }
    }
    // Without an INFO the server is taken for one that serves version 1.
    let version = transports(info.as_deref().unwrap_or_default(), true)?
        .gatt
        .ok_or(protocol::NOTHING_OFFERED)?;
    gatt_session(&chars, info.as_deref(), version, args, name, addr).await
}

/// Reads INFO through bluetoothd.
async fn read_info(chars: &Chars) -> Option<String> {
    match chars.info.as_ref()?.read().await {
        Ok(v) => Some(String::from_utf8_lossy(&v).into_owned()),
        Err(e) => {
            debug!("cannot read INFO: {e}");
            None
        }
    }
}

/// Runs the session over the GATT stream (BleStream).
async fn gatt_session(
    chars: &Chars,
    info: Option<&str>,
    version: u8,
    args: &ProxyArgs,
    name: &str,
    addr: Address,
) -> Result<i32> {
    // Subscribing would make things worse for the client that holds the
    // stream (see the server); leave without it. `info` is as fresh as
    // this client can have it: read after the channels, if any were tried.
    if info.is_some_and(protocol::info_busy) {
        return Err(
            "server is busy: another client holds the GATT stream; trying again later may work"
                .into(),
        );
    }
    if let Some(why) = eatt_hint() {
        warn!(
            "{why}; the GATT stream needs a single ATT bearer: set Channels = 1 in the [GATT] \
             section of /etc/bluetooth/main.conf and restart bluetooth"
        );
    }
    let notify = chars.tx.notify_io().await?;
    let frame = |mtu: usize| args.max_frame.map_or(mtu, |m| m.min(mtu));
    if args.write_with_response {
        // The write socket is not acquired: BlueZ refuses WriteValue while
        // it is held. Both directions share the ATT MTU, which BlueZ reports
        // here as is (the write socket reports the payload size). A larger
        // write request would become a long write, split across ATT PDUs.
        let size = frame(notify.mtu().saturating_sub(3));
        eprintln!(
            "blessh: {} {addr}: gatt, frame {size}, writes with response",
            printable(name)
        );
        let link = Link::with_version(version, size, args.window);
        relay_gatt(link, GattRx(notify), RequestTx(chars.rx.clone())).await
    } else {
        let writer = chars.rx.write_io().await?;
        let size = frame(writer.mtu());
        eprintln!("blessh: {} {addr}: gatt, frame {size}", printable(name));
        let link = Link::with_version(version, size, args.window);
        relay_gatt(link, GattRx(notify), GattTx(Arc::new(writer))).await
    }
}

/// How long the controller has to answer; it answers in milliseconds.
const CONTROLLER_TIMEOUT: Duration = Duration::from_secs(2);

/// Whether the controller of adapter `hci` has the LE Data Length
/// Extension; None when it cannot be asked.
async fn data_length_extension(hci: Option<u16>) -> Option<bool> {
    let index = hci?;
    let asked = tokio::task::spawn_blocking(move || {
        blessh_ble::hci::has_data_length_extension(index, CONTROLLER_TIMEOUT)
    })
    .await
    .unwrap_or_else(|e| Err(std::io::Error::other(e)));
    match asked {
        Ok(dle) => {
            let has = if dle { "has" } else { "has no" };
            debug!("hci{index}: the controller {has} LE Data Length Extension");
            Some(dle)
        }
        Err(e) => {
            debug!("hci{index}: cannot ask the controller for its commands: {e}");
            None
        }
    }
}

/// Why the channel of a session is the one it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chosen {
    /// The first attempt in the default order.
    Default,
    /// The first attempt, moved to the front by INFO and this controller.
    Hinted,
    /// A later attempt; whether the first one stalled or failed otherwise.
    Fallback { stalled: bool },
}

/// The transport line for a channel: its MTU for sending, and what is
/// not the usual about it. `receive` is the receive MTU this client chose,
/// `usual` the one it chooses by default.
fn channel_line(send: u16, receive: u16, usual: u16, chosen: Chosen) -> String {
    let receiving = if receive < usual {
        format!(", receive mtu {receive}")
    } else {
        String::new()
    };
    let why = match chosen {
        Chosen::Default => "",
        Chosen::Hinted => " (this controller has no Data Length Extension)",
        Chosen::Fallback { stalled: true } => " (fallback: the first attempt stalled)",
        Chosen::Fallback { stalled: false } => " (fallback: the first attempt failed)",
    };
    format!("l2cap, mtu {send}{receiving}{why}")
}

/// What `open_channel` came to.
enum Opened {
    /// A channel that passed the handshake, and its transport line.
    Channel(bluez::Channel, String),
    /// No channel passed, and what a user is told if nothing else is left.
    None { why: String },
}

/// The transports to use with the server that sent `info`, each in the
/// highest version both sides speak (docs/protocol.md, "Versions"), or why
/// there is none: nothing is tried then. With `gatt_only` the L2CAP
/// channels are left aside.
fn transports(info: &str, gatt_only: bool) -> Result<Transports> {
    let speaks = Speaks {
        l2cap: if gatt_only { &[] } else { channel::VERSIONS },
        gatt: protocol::VERSIONS,
    };
    let chosen = versions::choose(info, &speaks).map_err(|e| match e {
        NoTransport::NotOffered if gatt_only && !protocol::info_psms(info).is_empty() => {
            "the server has no GATT stream, only L2CAP channels".into()
        }
        e => e.to_string(),
    })?;
    // `--gatt` leaves the channels aside, but this client has them.
    crate::cli::advise_update(
        info,
        &Speaks {
            l2cap: channel::VERSIONS,
            gatt: protocol::VERSIONS,
        },
    );
    Ok(chosen)
}

/// Opens the first channel that passes the handshake, in the order that
/// `info` and this machine's controller give (docs/protocol.md, "Choosing
/// the channel"): each of the server's channels with the client's receive
/// MTU, then each with a reduced one, or the reduced one first for a pair
/// that is known to stall. An error if the server refuses the session or is
/// not taking it now.
async fn open_channel(
    local: Address,
    hci: Option<u16>,
    addr: Address,
    peer_type: bluer::AddressType,
    info: &str,
    version: u8,
    args: &ProxyArgs,
) -> Result<Opened> {
    // The controller's answer matters only for a server that says so.
    let dle = match protocol::info_s2c_sdu(info) {
        Some(reduced) if args.l2cap_mtu > reduced => data_length_extension(hci).await,
        _ => None,
    };
    let client = protocol::Client {
        receive_mtu: Some(args.l2cap_mtu),
        dle,
        stalls: false,
    };
    let (attempts, hinted) = protocol::attempts(info, &client);
    let total = attempts.len();
    let mut first_stalled = None;
    let mut all_stalled = total > 0;
    let _opening = crate::cache::OpenLock::take(&addr.to_string()).await;
    for (i, attempt) in attempts.into_iter().enumerate() {
        let psm = attempt.psm;
        let mtu = attempt.receive_mtu.unwrap_or(args.l2cap_mtu);
        // Small SDUs are slow, and a probe cut into them shows nothing
        // more than one of them does.
        let probe = attempt.small.map_or(args.probe, |s| s.min(args.probe));
        let next = if i + 1 < total {
            "trying the next channel"
        } else {
            "no channel left"
        };
        let mut stream =
            match bluez::l2cap_connect(local, addr, peer_type, psm, mtu, L2CAP_CONNECT_TIMEOUT)
                .await
            {
                Ok(s) => s,
                Err(e) => {
                    warn!("L2CAP channel on PSM {psm} (MTU {mtu}): {e}; {next}");
                    first_stalled.get_or_insert(false);
                    all_stalled = false;
                    continue;
                }
            };
        match channel::client(
            &mut stream,
            version,
            probe,
            Duration::from_secs(args.stall_timeout),
            Duration::from_secs(args.handshake_timeout),
        )
        .await
        {
            Ok(ok) => {
                debug!(
                    "channel on PSM {psm} (MTU {mtu}): handshake version {} in {} ms, probe {probe}",
                    ok.version,
                    ok.elapsed.as_millis()
                );
                let chosen = match first_stalled {
                    Some(stalled) => Chosen::Fallback { stalled },
                    None if hinted => Chosen::Hinted,
                    None => Chosen::Default,
                };
                let send = stream.send_mtu().unwrap_or(0);
                let line = channel_line(send, mtu, args.l2cap_mtu, chosen);
                return Ok(Opened::Channel(stream, line));
            }
            Err(e) if e.ends_connection() => return Err(e.to_string().into()),
            Err(e) => {
                warn!("L2CAP channel on PSM {psm} (MTU {mtu}): {e}; {next}");
                let stalled = matches!(e, channel::ClientError::Stalled { .. });
                first_stalled.get_or_insert(stalled);
                all_stalled &= stalled;
            }
        }
    }
    let no_stream = versions::no_stream(info, protocol::VERSIONS);
    let why = protocol::no_transport(info, all_stalled, &no_stream, &client);
    Ok(Opened::None { why })
}

/// Says that the link is gone. The terminal is in raw mode then and the
/// cursor anywhere, so the message brings its own line breaks.
fn say_link_lost() {
    eprint!("\r\nblessh: the Bluetooth link was lost\r\n");
}

/// Relays stdin/stdout over the L2CAP channel; returns the exit code.
async fn relay_channel(stream: bluez::Channel) -> Result<i32> {
    let stdio = bridge::stdio()?;
    let out = relay::run(stream, stdio, bluez::is_link_end, stop_signal()?).await?;
    debug!(
        "session ended: {:?}, {} bytes from the server, {} bytes to it",
        out.end, out.from_peer, out.to_peer
    );
    Ok(match out.end {
        End::Local | End::Cancelled | End::Peer(None) => 0,
        End::Peer(Some(e)) if e.raw_os_error() == Some(libc::ETIMEDOUT) => {
            say_link_lost();
            3
        }
        End::Peer(Some(e)) => {
            debug!("channel closed: {}", bluez::link_end_reason(&e));
            0
        }
    })
}

/// Runs the GATT session over an open link; returns the exit code.
async fn relay_gatt<T: PacketTx>(mut link: Link, mut rx: GattRx, mut tx: T) -> Result<i32> {
    let initial = bridge::handshake(&mut link, &mut rx, &mut tx, Duration::from_secs(10)).await?;
    let stdio = bridge::stdio()?;
    let outcome = bridge::run(&mut link, &mut rx, &mut tx, stdio, initial, stop_signal()?).await?;
    if matches!(outcome, Outcome::Cancelled) {
        link.close(CloseReason::Normal, "client exiting");
        while let Some(p) = link.poll_transmit() {
            if tx.send(&p).await.is_err() {
                break;
            }
        }
    }
    let code = match outcome {
        Outcome::StreamEnded | Outcome::Cancelled => 0,
        Outcome::PeerClosed {
            reason: CloseReason::Normal,
            ..
        } => 0,
        Outcome::PeerClosed { reason, message } => {
            warn!("server closed the link: {reason:?} {}", printable(&message));
            2
        }
        Outcome::LinkLost => {
            say_link_lost();
            3
        }
    };
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::{
        adapter_name, adapter_off, channel_line, eatt_channels, is_busy, is_candidate, is_named,
        link_failed, no_adapter, protocol, shared_info, transports, Chosen, DeviceLock,
    };

    #[test]
    fn the_adapter_option_wins_over_the_variable() {
        let var = |v: &str| Some(v.to_owned());
        assert_eq!(adapter_name(None, None), None);
        assert_eq!(adapter_name(None, var("hci1")).as_deref(), Some("hci1"));
        assert_eq!(
            adapter_name(Some("hci2"), var("hci1")).as_deref(),
            Some("hci2")
        );
        assert_eq!(adapter_name(None, var("")), None);
        assert_eq!(adapter_name(Some(""), var("hci1")).as_deref(), Some("hci1"));
    }

    #[test]
    fn a_missing_adapter_is_named_with_those_present() {
        let names = ["hci0".to_owned(), "hci1".to_owned()];
        assert_eq!(
            no_adapter(Some("hci5"), &names),
            "no Bluetooth adapter hci5; this machine has hci0, hci1"
        );
        assert_eq!(
            no_adapter(Some("hci5"), &[]),
            "no Bluetooth adapter hci5; this machine has no Bluetooth adapter"
        );
        assert_eq!(
            no_adapter(None, &[]),
            "this machine has no Bluetooth adapter"
        );
    }

    #[test]
    fn an_adapter_that_is_off_says_why_and_names_the_others() {
        assert_eq!(
            adapter_off("hci0", &blessh_ble::bluez::power_hint("none"), &[]),
            "Bluetooth adapter hci0 is off: switch it on with `bluetoothctl power on`; \
             if that fails, reboot"
        );
        assert_eq!(
            adapter_off("hci0", "why", &["hci1".to_owned()]),
            "Bluetooth adapter hci0 is off: why\n\
             other adapters: hci1; choose one with --adapter or BLESSH_ADAPTER"
        );
    }

    #[test]
    fn a_link_that_cannot_be_set_up_is_reported_as_that() {
        let text = |errno| link_failed(std::io::Error::from_raw_os_error(errno)).to_string();
        assert_eq!(
            text(libc::ENOSYS),
            "the Bluetooth link could not be set up (3 tries); try again, closer to the server"
        );
        assert!(text(libc::ECONNREFUSED).contains("refused"));
        // The caller waits for a link that another process makes.
        let busy = link_failed(std::io::Error::from_raw_os_error(libc::EBUSY));
        assert!(is_busy(busy.as_ref()));
    }

    #[test]
    fn the_transport_line_says_what_is_not_usual() {
        assert_eq!(
            channel_line(1024, 1024, 1024, Chosen::Default),
            "l2cap, mtu 1024"
        );
        assert_eq!(
            channel_line(1251, 64, 1024, Chosen::Hinted),
            "l2cap, mtu 1251, receive mtu 64 (this controller has no Data Length Extension)"
        );
        assert_eq!(
            channel_line(64, 1024, 1024, Chosen::Fallback { stalled: true }),
            "l2cap, mtu 64 (fallback: the first attempt stalled)"
        );
        assert_eq!(
            channel_line(1024, 64, 1024, Chosen::Fallback { stalled: true }),
            "l2cap, mtu 1024, receive mtu 64 (fallback: the first attempt stalled)"
        );
        assert_eq!(
            channel_line(1024, 1024, 1024, Chosen::Fallback { stalled: false }),
            "l2cap, mtu 1024 (fallback: the first attempt failed)"
        );
        // A receive MTU the user set is the usual one.
        assert_eq!(
            channel_line(1024, 48, 48, Chosen::Default),
            "l2cap, mtu 1024"
        );
    }

    #[test]
    fn instances_on_one_link_share_what_info_says_for_all_of_them() {
        assert_eq!(
            shared_info("name=pi;mtu=517;busy=1;psm=128,129;chan=1;psm_mtu=1024,64;dle=0"),
            "name=pi;psm=128,129;chan=1;psm_mtu=1024,64;dle=0"
        );
        let info = "name=mac;mtu=515;psm=192;chan=1;s2c_sdu=64;gatt=0";
        let mac = shared_info(info);
        assert_eq!(mac, "name=mac;psm=192;chan=1;s2c_sdu=64;gatt=0");
        // An instance that joins the link chooses as the one that read
        // INFO does, and knows as well that there is no GATT stream.
        let client = protocol::Client {
            receive_mtu: Some(1024),
            dle: Some(false),
            stalls: false,
        };
        assert_eq!(
            protocol::attempts(&mac, &client),
            protocol::attempts(info, &client)
        );
        assert_eq!(transports(&mac, false).unwrap().gatt, None);
        assert_eq!(shared_info(";junk;psm=128"), "psm=128");
        // Nothing in it can look like another line of the file, and a value
        // that is none stays one.
        let i = shared_info("x=\nconnecting=1;s2c_sdu=64\r;s2c_sdu=48;psm=128;chan=1");
        assert_eq!(i, "x=?connecting=1;s2c_sdu=64?;s2c_sdu=48;psm=128;chan=1");
        assert_eq!(protocol::info_s2c_sdu(&i), None);
    }

    /// What an instance that was killed left in the lock file is of a link
    /// that is gone; what a live one wrote is not.
    #[test]
    fn the_lock_file_outlives_no_link() {
        let path = std::env::temp_dir().join(format!("blessh-lock-test-{}", std::process::id()));
        let info = "name=mac;psm=192;chan=1;s2c_sdu=64;gatt=0";
        let enter = || {
            let f = crate::cache::open_in_shared(&path, true).unwrap();
            assert!(DeviceLock::join(&f));
            DeviceLock(Some(f))
        };
        let first = enter();
        first.set_channels(info);
        let second = enter();
        assert_eq!(second.channels().as_deref(), Some(info));
        // The one that read INFO leaves without cleaning up; the link is
        // still shared.
        drop(first);
        let third = enter();
        assert_eq!(third.channels().as_deref(), Some(info));
        // All are gone without cleaning up.
        drop((second, third));
        let next = enter();
        assert_eq!(next.channels(), None);
        assert!(next.last_user());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_server_without_a_gatt_stream_is_not_asked_for_one() {
        // Nothing known: the stream is tried.
        assert_eq!(transports("", false).unwrap().gatt, Some(1));
        let pi = transports("name=pi;psm=128;chan=1", false).unwrap();
        assert_eq!((pi.l2cap, pi.gatt), (Some(1), Some(1)));
        for none in ["", ";chan=0;psm=192", ";psm=192", ";psm=0,x;chan=1"] {
            let e = transports(&format!("name=mac;gatt=0{none}"), false).unwrap_err();
            assert_eq!(e.to_string(), protocol::NOTHING_OFFERED, "{none}");
        }
        let mac = "name=mac;psm=192;chan=1;gatt=0";
        assert_eq!(transports(mac, false).unwrap().gatt, None);
        // With `--gatt`.
        let e = transports(mac, true).unwrap_err();
        assert_eq!(
            e.to_string(),
            "the server has no GATT stream, only L2CAP channels"
        );
    }

    #[test]
    fn a_server_of_other_versions_is_not_tried() {
        for (info, gatt_only) in [
            ("psm=192;chan=2;gatt=0", false),
            ("psm=128;chan=2;gatt=2", false),
            ("psm=128;chan=1;gatt=2", true),
        ] {
            let e = transports(info, gatt_only).unwrap_err().to_string();
            assert!(e.ends_with(": update blessh on this side"), "{info}: {e}");
        }
        // One transport is enough.
        let t = transports("psm=128;chan=2", false).unwrap();
        assert_eq!((t.l2cap, t.gatt), (None, Some(1)));
        let t = transports("psm=128;chan=1,2;gatt=2", false).unwrap();
        assert_eq!((t.l2cap, t.gatt), (Some(1), None));
    }

    #[test]
    fn candidates() {
        // In range and advertising the service.
        assert!(is_candidate(true, true, false, false));
        // Known from an earlier scan, not heard now: not a server in range.
        assert!(!is_candidate(true, false, false, false));
        // Asked for by address, or in range under the name asked for.
        assert!(is_candidate(false, false, true, false));
        assert!(is_candidate(false, true, false, true));
        assert!(!is_candidate(false, true, false, false));
    }

    #[test]
    fn a_device_is_known_by_its_name_or_its_alias() {
        assert!(is_named("My-Pi", "my-pi", "my-pi"));
        assert!(is_named("kitchen", "my-pi", "kitchen"));
        assert!(!is_named("my-pi", "", "AA-BB-CC-DD-EE-FF"));
        assert!(!is_named("my-pi", "attic", "attic"));
    }

    #[test]
    fn reads_gatt_channels() {
        assert_eq!(eatt_channels(""), None);
        assert_eq!(eatt_channels("[GATT]\n#Channels = 3\n"), None);
        assert_eq!(eatt_channels("[GATT]\nChannels = 1\n"), Some(1));
        assert_eq!(
            eatt_channels("[General]\nChannels=2\n[GATT]\nCache = always\n"),
            None
        );
        assert_eq!(eatt_channels("[GATT]\nChannels=3\n[LE]\n"), Some(3));
    }
}
