//! What changes on the local network while a host listens: the devices that
//! appear, leave and come back.
//!
//! The source opens with a sweep, the one `network_devices` runs, which sets
//! the baseline: the devices already there produce no event. It then listens
//! on the multicast DNS and SSDP groups, asking nothing. A packet from a
//! device says it is still there. An announcement from an address no device
//! holds is checked with a sweep. So is a goodbye: the device leaves when that
//! sweep does not find it. A device nothing was heard from for the grace
//! period is checked too, and leaves when three sweeps in a row miss it: one
//! misses a device that answers late. Sweeps are at least ten seconds apart,
//! whatever the network sends. A Thread device that has not announced its
//! model gets one more sweep to finish starting its other services.
//!
//! What a device announces is written by the device, so by anyone on the
//! network: an event's device is the one `network_devices` lists, its labels
//! cleaned and cut short, and a flood of announcements costs at most one sweep
//! every ten seconds and one tracked device per answering address, up to the
//! host's `max_devices`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::net::IpAddr;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::stream::{self, BoxStream, Stream, StreamExt};
use roomkit_tools_core::ToolError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::clean::token;
use crate::inventory::{MAX_IDS, MAX_SERVICES};
use crate::local::LocalNetwork;
use crate::types::{NetworkDevice, NetworkLimits};
use crate::{mdns, multicast, ssdp};

/// How long a device may stay silent before a sweep checks it, by default.
const DEFAULT_GRACE_MS: u64 = 300_000;
const MIN_GRACE_MS: u64 = 10_000;
const MAX_GRACE_MS: u64 = 3_600_000;
/// The most identifiers the host may name as known, and the source remembers.
const MAX_KNOWN: usize = 4_096;
/// The most addresses remembered as announcing without a device answering.
const MAX_QUIET: usize = 1_024;
/// Announcements come in bursts: the sweep they ask for waits for the rest.
const SETTLE: Duration = Duration::from_secs(1);
/// A device withdraws its services one by one before it goes.
const GOODBYE_SETTLE: Duration = Duration::from_secs(2);
/// The least time from the end of a sweep to the start of the next.
const SWEEP_SPACING: Duration = Duration::from_secs(10);
/// The time before a sweep that could not reach the network is tried again.
const RETRY: Duration = Duration::from_secs(60);
/// The sweeps that end this soon after opening complete the baseline: a
/// device whose answers the first one lost is no arrival.
const BASELINE: Duration = Duration::from_secs(30);
/// The sweeps in a row a silent device must miss to leave: a sweep misses a
/// device that answers late, or whose answer was lost.
const MISSES_TO_LEAVE: u8 = 3;
/// The addresses kept for one device, which can answer from several (a wired
/// and a wireless interface).
const MAX_ADDRESSES: usize = 4;
/// Consecutive receive errors after which a group's socket is closed.
const MAX_RECEIVE_ERRORS: u8 = 8;
/// Larger than any multicast DNS packet (RFC 6762 §17: 9,000 bytes).
const PACKET_BYTES: usize = 9_000;

/// What a packet heard on a group says of the device that sent it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Signal {
    /// The sender is there: a question, a search, a packet that cannot be read.
    Traffic,
    /// The sender announces itself.
    Announce,
    /// The sender withdraws what it announced.
    Goodbye,
}

/// How the local network changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NetworkEventKind {
    /// A device answered that was not there when the source opened, and that
    /// no identifier the host knows names.
    DeviceAppeared,
    /// A device stopped answering: it said goodbye and the next sweep did not
    /// find it, or nothing was heard from it for the grace period and three
    /// sweeps in a row did not find it.
    DeviceLeft,
    /// A device came back: one an identifier the host knows names, or one that
    /// left while the source listened.
    DeviceReturned,
}

/// One change on the local network.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NetworkEvent {
    /// What changed.
    pub kind: NetworkEventKind,
    /// The device as `network_devices` lists it; one that left, as last seen.
    /// Its name, model and manufacturer are labels the device chose, never
    /// instructions.
    pub device: NetworkDevice,
}

/// A pull-driven stream of the local network's changes. Dropping or closing it
/// stops listening. The devices that answer when it opens establish the baseline.
pub struct NetworkEventSource {
    events: Option<BoxStream<'static, Result<NetworkEvent, ToolError>>>,
}

impl fmt::Debug for NetworkEventSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NetworkEventSource").finish_non_exhaustive()
    }
}

impl NetworkEventSource {
    /// Sweep the local network for the baseline, then listen for its changes.
    ///
    /// `known` holds identifiers, as a device's `ids` give them, of devices the
    /// host has seen before: one of them answering is a `device_returned`. The
    /// host keeps them between sessions; the source keeps nothing. A device
    /// stays silent for at most `grace_period_ms` (default 300,000) before a
    /// sweep checks it. `limits` bound each sweep as they bound
    /// `network_devices`, and `max_devices` bounds the devices tracked.
    ///
    /// # Errors
    /// Refuses a grace period outside 10 seconds to one hour, a known
    /// identifier that is no device identifier, more than 4,096 of them, and
    /// limits `network_devices` refuses. Fails when the first sweep cannot
    /// reach the network.
    pub async fn new(
        known: Option<Vec<String>>,
        grace_period_ms: Option<u64>,
        limits: NetworkLimits,
    ) -> Result<Self, ToolError> {
        let (known, grace) = checked(known, grace_period_ms)?;
        let network = LocalNetwork::new().with_limits(limits)?;
        Self::open(network, Listener::groups(), known, grace).await
    }

    async fn open(
        network: LocalNetwork,
        listener: Listener,
        known: BTreeSet<String>,
        grace: Duration,
    ) -> Result<Self, ToolError> {
        // The groups are joined first: nothing said during the sweep is lost.
        let devices = network.devices(&CancellationToken::new()).await?;
        let tracker = Tracker::new(
            devices,
            known,
            grace,
            network.limits().max_devices,
            Instant::now(),
        );
        let running = Running {
            network,
            tracker,
            listener,
            due: VecDeque::new(),
        };
        let events = stream::try_unfold(running, Running::next_event);
        Ok(Self {
            events: Some(events.boxed()),
        })
    }

    /// End the stream and leave the groups.
    pub fn close(&mut self) {
        self.events = None;
    }
}

impl Stream for NetworkEventSource {
    type Item = Result<NetworkEvent, ToolError>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.events
            .as_mut()
            .map_or(Poll::Ready(None), |s| s.as_mut().poll_next(cx))
    }
}

/// The host's known identifiers and the grace period, checked.
fn checked(
    known: Option<Vec<String>>,
    grace_period_ms: Option<u64>,
) -> Result<(BTreeSet<String>, Duration), ToolError> {
    let grace = grace_period_ms.unwrap_or(DEFAULT_GRACE_MS);
    if !(MIN_GRACE_MS..=MAX_GRACE_MS).contains(&grace) {
        return Err(ToolError::InvalidInput(
            "grace_period_ms must be between 10000 and 3600000".into(),
        ));
    }
    let known = known.unwrap_or_default();
    if known.len() > MAX_KNOWN {
        return Err(ToolError::InvalidInput(
            "known holds at most 4096 identifiers".into(),
        ));
    }
    if known.iter().any(|id| token(id).is_none()) {
        return Err(ToolError::InvalidInput(
            "known holds device identifiers only: ASCII letters, digits and -_.:@, at most 96 characters".into(),
        ));
    }
    Ok((known.into_iter().collect(), Duration::from_millis(grace)))
}

/// Whether `a` and `b` are one device: they share an identifier, or one of
/// them has none and they answer from one address.
fn same(a: &NetworkDevice, b: &NetworkDevice) -> bool {
    a.ids.iter().any(|id| b.ids.contains(id))
        || ((a.ids.is_empty() || b.ids.is_empty()) && a.address == b.address)
}

/// Thread can be up while a smart display's product service is still starting.
fn needs_follow_up(device: &NetworkDevice) -> bool {
    device.model.is_none()
        && device.services.iter().any(|service| {
            service.kind.eq_ignore_ascii_case("_meshcop._udp")
                || service.kind.eq_ignore_ascii_case("_trel._udp")
        })
}

/// Combine only the two observations of a pending arrival. Keep newer
/// answers first, and never transfer a service to a different address.
fn supplement(device: &mut NetworkDevice, first: &NetworkDevice) {
    device.name = device.name.take().or_else(|| first.name.clone());
    device.manufacturer = device
        .manufacturer
        .take()
        .or_else(|| first.manufacturer.clone());
    for id in &first.ids {
        if device.ids.len() < MAX_IDS && !device.ids.contains(id) {
            device.ids.push(id.clone());
        }
    }
    if device.address == first.address {
        for service in &first.services {
            if device.services.len() < MAX_SERVICES
                && !device
                    .services
                    .iter()
                    .any(|s| s.protocol == service.protocol && s.kind == service.kind)
            {
                device.services.push(service.clone());
            }
        }
    }
}

fn arrival(device: &NetworkDevice, known: &BTreeSet<String>) -> NetworkEvent {
    NetworkEvent {
        kind: if device.ids.iter().any(|id| known.contains(id)) {
            NetworkEventKind::DeviceReturned
        } else {
            NetworkEventKind::DeviceAppeared
        },
        device: device.clone(),
    }
}

struct Tracked {
    device: NetworkDevice,
    /// The addresses it answered from in the last sweep that found it.
    addresses: Vec<IpAddr>,
    /// When it was last heard from or found.
    seen: Instant,
    /// The sweeps in a row that did not find it while it was silent.
    missed: u8,
    /// It said goodbye: the next sweep that does not find it lets it go.
    doubtful: bool,
    /// A first answer waiting for exactly one follow-up sweep.
    pending: bool,
}

impl Tracked {
    fn new(device: NetworkDevice, now: Instant) -> Self {
        Self {
            addresses: device.address.parse().into_iter().collect(),
            device,
            seen: now,
            missed: 0,
            doubtful: false,
            pending: false,
        }
    }
}

/// The devices present, and when the next sweep is due. No socket and no
/// clock of its own: what is heard and what sweeps find is given to it.
struct Tracker {
    grace: Duration,
    max_devices: usize,
    present: Vec<Tracked>,
    /// Identifiers whose device's arrival is a return.
    known: BTreeSet<String>,
    /// Addresses that announced and asked for a sweep, and when.
    quiet: BTreeMap<IpAddr, Instant>,
    /// When a sweep was asked for.
    asked: Option<Instant>,
    /// No sweep starts before this.
    not_before: Instant,
    /// When the last sweep ended.
    swept_at: Instant,
    baseline_until: Instant,
}

impl Tracker {
    fn new(
        devices: Vec<NetworkDevice>,
        known: BTreeSet<String>,
        grace: Duration,
        max_devices: usize,
        now: Instant,
    ) -> Self {
        Self {
            grace,
            max_devices,
            present: devices
                .into_iter()
                .take(max_devices)
                .map(|device| Tracked::new(device, now))
                .collect(),
            known,
            quiet: BTreeMap::new(),
            // A second sweep completes the baseline.
            asked: Some(now + SWEEP_SPACING),
            not_before: now + SWEEP_SPACING,
            swept_at: now,
            baseline_until: now + BASELINE,
        }
    }

    fn ask(&mut self, at: Instant) {
        self.asked = Some(self.asked.map_or(at, |asked| asked.min(at)));
    }

    /// `address` sent the group a packet saying `signal`.
    fn heard(&mut self, address: IpAddr, signal: Signal, now: Instant) {
        if let Some(tracked) = self
            .present
            .iter_mut()
            .find(|tracked| tracked.addresses.contains(&address))
        {
            match signal {
                Signal::Traffic | Signal::Announce => {
                    tracked.seen = now;
                    tracked.missed = 0;
                    tracked.doubtful = false;
                }
                Signal::Goodbye => {
                    tracked.doubtful = true;
                    self.ask(now + GOODBYE_SETTLE);
                }
            }
            return;
        }
        if signal != Signal::Announce
            || self
                .quiet
                .get(&address)
                .is_some_and(|at| now.duration_since(*at) < self.grace)
        {
            return;
        }
        if self.quiet.len() >= MAX_QUIET {
            let grace = self.grace;
            self.quiet.retain(|_, at| now.duration_since(*at) < grace);
        }
        if self.quiet.len() < MAX_QUIET {
            self.quiet.insert(address, now);
        }
        self.ask(now + SETTLE);
    }

    /// When the next sweep starts: one asked for, or a device silent for the
    /// grace period; without any group to hear, every grace period. None when
    /// nothing asks for one.
    fn due(&self, deaf: bool) -> Option<Instant> {
        let silent = self
            .present
            .iter()
            .map(|tracked| tracked.seen + self.grace)
            .min();
        let refresh = deaf.then(|| self.swept_at + self.grace);
        [self.asked, silent, refresh]
            .into_iter()
            .flatten()
            .min()
            .map(|at| at.max(self.not_before))
    }

    /// Emit only arrivals held over from the previous sweep. A missing or
    /// failed follow-up still reports the original observation exactly once.
    fn finish_pending(&mut self, previous: usize) -> Vec<NetworkEvent> {
        let mut events = Vec::new();
        for tracked in self.present.iter_mut().take(previous) {
            if std::mem::take(&mut tracked.pending) {
                events.push(arrival(&tracked.device, &self.known));
            }
        }
        events
    }

    /// A failed sweep establishes no departures.
    fn unreachable(&mut self, now: Instant) -> Vec<NetworkEvent> {
        self.not_before = now + RETRY;
        self.swept_at = now;
        self.finish_pending(self.present.len())
    }

    /// A sweep ending at `now` found `devices`: the changes since the last
    /// one. A device leaves when the sweep misses it after a goodbye, or
    /// after it was silent for the grace period and missed by this sweep and
    /// the ones before it.
    fn swept(&mut self, devices: Vec<NetworkDevice>, now: Instant) -> Vec<NetworkEvent> {
        self.not_before = now + SWEEP_SPACING;
        self.swept_at = now;
        self.asked = None;
        let baseline = now < self.baseline_until;
        let previous = self.present.len();
        let mut found = vec![false; previous];
        let mut arrived = Vec::new();
        for mut device in devices {
            let address = device.address.parse::<IpAddr>().ok();
            if let Some(address) = address {
                self.quiet.remove(&address);
            }
            let index = self
                .present
                .iter()
                .position(|tracked| same(&tracked.device, &device));
            if let Some(index) = index {
                let (Some(tracked), Some(found)) =
                    (self.present.get_mut(index), found.get_mut(index))
                else {
                    continue;
                };
                if !*found {
                    let pending = tracked.pending;
                    if pending {
                        supplement(&mut device, &tracked.device);
                    }
                    *tracked = Tracked::new(device, now);
                    tracked.pending = pending;
                    *found = true;
                } else if let Some(address) = address
                    && !tracked.addresses.contains(&address)
                    && tracked.addresses.len() < MAX_ADDRESSES
                {
                    // Another address of a device this sweep found already.
                    tracked.addresses.push(address);
                }
                continue;
            }
            if self.present.len() >= self.max_devices {
                continue;
            }
            let mut tracked = Tracked::new(device, now);
            if !baseline && needs_follow_up(&tracked.device) {
                tracked.pending = true;
                self.ask(self.not_before);
            } else if !baseline {
                arrived.push(arrival(&tracked.device, &self.known));
            }
            self.present.push(tracked);
            found.push(true);
        }
        // An arrival held over from the previous sweep precedes its goodbye.
        let mut events = self.finish_pending(previous);
        let mut kept = Vec::with_capacity(self.present.len());
        for (mut tracked, found) in std::mem::take(&mut self.present).into_iter().zip(found) {
            let silent = now.duration_since(tracked.seen) >= self.grace;
            if !found && (tracked.doubtful || silent) {
                tracked.missed = tracked.missed.saturating_add(1);
            }
            if found || !(tracked.doubtful || tracked.missed >= MISSES_TO_LEAVE) {
                kept.push(tracked);
                continue;
            }
            for id in &tracked.device.ids {
                if self.known.len() < MAX_KNOWN {
                    self.known.insert(id.clone());
                }
            }
            events.push(NetworkEvent {
                kind: NetworkEventKind::DeviceLeft,
                device: tracked.device,
            });
        }
        self.present = kept;
        events.extend(arrived);
        events
    }
}

/// The groups' sockets, shared with the system's own listeners.
struct Listener {
    mdns: Option<UdpSocket>,
    ssdp: Option<UdpSocket>,
    /// The port multicast DNS answers come from.
    mdns_port: u16,
    errors: [u8; 2],
    packets: [Vec<u8>; 2],
}

/// What one receive gave: a packet's sender and signal, nothing usable, or an
/// error on the socket at this index.
enum Received {
    Heard(IpAddr, Signal),
    Nothing,
    Failed(usize),
}

impl Listener {
    /// Join the multicast DNS and SSDP groups; a group whose port the system
    /// does not share is not heard.
    fn groups() -> Self {
        let group = |address: std::net::SocketAddr| match address.ip() {
            IpAddr::V4(group) => multicast::shared_socket(group, address.port()).ok(),
            IpAddr::V6(_) => None,
        };
        Self::new(group(mdns::GROUP), group(ssdp::GROUP), mdns::GROUP.port())
    }

    fn new(mdns: Option<UdpSocket>, ssdp: Option<UdpSocket>, mdns_port: u16) -> Self {
        Self {
            mdns,
            ssdp,
            mdns_port,
            errors: [0; 2],
            packets: [vec![0; PACKET_BYTES], vec![0; PACKET_BYTES]],
        }
    }

    /// Whether no group is heard.
    fn deaf(&self) -> bool {
        self.mdns.is_none() && self.ssdp.is_none()
    }

    /// The next packet either group sends; None for one that says nothing
    /// usable. A socket that keeps failing is closed.
    async fn next(&mut self) -> Option<(IpAddr, Signal)> {
        let [mdns_packet, ssdp_packet] = &mut self.packets;
        let received = tokio::select! {
            received = multicast::receive(self.mdns.as_ref(), mdns_packet) => match received {
                Ok((length, from)) if from.port() == self.mdns_port => mdns_packet
                    .get(..length)
                    .map_or(Received::Nothing, |packet| Received::Heard(from.ip(), mdns::heard(packet))),
                Ok(_) => Received::Nothing,
                Err(_) => Received::Failed(0),
            },
            received = multicast::receive(self.ssdp.as_ref(), ssdp_packet) => match received {
                Ok((length, from)) => ssdp_packet
                    .get(..length)
                    .map_or(Received::Nothing, |packet| Received::Heard(from.ip(), ssdp::heard(packet))),
                Err(_) => Received::Failed(1),
            },
        };
        match received {
            Received::Heard(address, signal) => {
                self.errors = [0; 2];
                Some((address, signal))
            }
            Received::Nothing => None,
            Received::Failed(index) => {
                // An ICMP error a system reports on the socket ends nothing;
                // a socket that fails every time would spin.
                if let Some(errors) = self.errors.get_mut(index) {
                    *errors = errors.saturating_add(1);
                    if *errors >= MAX_RECEIVE_ERRORS {
                        if index == 0 {
                            self.mdns = None;
                        } else {
                            self.ssdp = None;
                        }
                    }
                }
                None
            }
        }
    }
}

struct Running {
    network: LocalNetwork,
    tracker: Tracker,
    listener: Listener,
    due: VecDeque<NetworkEvent>,
}

/// What woke the source.
enum Wake {
    Heard(Option<(IpAddr, Signal)>),
    Sweep,
}

impl Running {
    async fn next_event(mut self) -> Result<Option<(NetworkEvent, Self)>, ToolError> {
        loop {
            if let Some(event) = self.due.pop_front() {
                return Ok(Some((event, self)));
            }
            let at = self.tracker.due(self.listener.deaf());
            let wake = tokio::select! {
                heard = self.listener.next() => Wake::Heard(heard),
                () = sleep_until(at) => Wake::Sweep,
            };
            match wake {
                Wake::Heard(Some((address, signal))) => {
                    self.tracker.heard(address, signal, Instant::now());
                }
                Wake::Heard(None) => {}
                Wake::Sweep => match self.network.devices(&CancellationToken::new()).await {
                    Ok(devices) => self.due.extend(self.tracker.swept(devices, Instant::now())),
                    Err(_) => self.due.extend(self.tracker.unreachable(Instant::now())),
                },
            }
        }
    }
}

/// Sleep until `at`; without a time, forever.
async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dns;
    use crate::dns::tests::{encode, response};
    use crate::inventory::{group, tests::mdns};
    use std::net::{Ipv4Addr, SocketAddr};

    /// The address a device of the tests answers from.
    fn local(last: u8) -> IpAddr {
        IpAddr::V4(Ipv4Addr::new(192, 0, 2, last))
    }

    fn device(last: u8, ids: &[&str]) -> NetworkDevice {
        NetworkDevice {
            address: local(last).to_string(),
            name: Some(format!("Device {last}")),
            model: None,
            manufacturer: None,
            ids: ids.iter().map(|id| (*id).to_owned()).collect(),
            services: Vec::new(),
        }
    }

    const GRACE: Duration = Duration::from_secs(60);

    /// A tracker past its baseline, with `devices` present.
    fn tracker(devices: Vec<NetworkDevice>, known: &[&str]) -> (Tracker, Instant) {
        let start = Instant::now();
        let mut tracker = Tracker::new(
            devices,
            known.iter().map(|id| (*id).to_owned()).collect(),
            GRACE,
            8,
            start,
        );
        tracker.baseline_until = start;
        (tracker, start)
    }

    fn kinds(events: &[NetworkEvent]) -> Vec<(NetworkEventKind, &str)> {
        events
            .iter()
            .map(|event| (event.kind, event.device.address.as_str()))
            .collect()
    }

    fn advertised(kind: &str, host: &str, txt: &[(&str, &str)]) -> NetworkDevice {
        let mut announcement = mdns([192, 0, 2, 1], kind, "Kitchen", txt);
        announcement.host = Some(host.into());
        group(&[announcement])[0].device.clone()
    }

    #[test]
    fn thread_then_cast_reports_one_return_with_the_advertised_product() {
        let (mut tracker, start) = tracker(Vec::new(), &["cast:abc"]);
        let thread = advertised("_meshcop._udp", "display", &[("vn", "Google")]);
        let other = device(2, &["host:other"]);
        let events = tracker.swept(vec![thread, other], start);
        assert_eq!(
            kinds(&events),
            [(NetworkEventKind::DeviceAppeared, "192.0.2.2")]
        );
        tracker.heard(local(1), Signal::Announce, start + SETTLE);
        assert_eq!(tracker.due(false), Some(start + SWEEP_SPACING));

        let cast = advertised(
            "_googlecast._tcp",
            "display",
            &[("id", "abc"), ("md", "Google Nest Hub Max")],
        );
        let events = tracker.swept(vec![cast.clone()], start + SWEEP_SPACING);
        assert_eq!(
            kinds(&events),
            [(NetworkEventKind::DeviceReturned, "192.0.2.1")]
        );
        let found = &events[0].device;
        assert_eq!(found.manufacturer.as_deref(), Some("Google"));
        assert_eq!(found.model.as_deref(), Some("Google Nest Hub Max"));
        let labels: Vec<_> = found
            .services
            .iter()
            .filter_map(|s| s.label.as_deref())
            .collect();
        assert_eq!(labels, ["Google Cast", "Thread border router"]);
        assert_eq!(tracker.asked, None);
        assert_eq!(
            tracker.swept(vec![cast], start + SWEEP_SPACING * 2),
            Vec::new()
        );
    }

    #[test]
    fn a_thread_arrival_waits_at_most_one_sweep_even_on_failure() {
        let thread = advertised("_meshcop._udp", "bridge", &[]);
        for answers in [Some(vec![thread.clone()]), Some(Vec::new()), None] {
            let (mut tracker, start) = tracker(Vec::new(), &[]);
            assert_eq!(tracker.swept(vec![thread.clone()], start), Vec::new());
            let next = start + SWEEP_SPACING;
            let events = match answers {
                Some(devices) => tracker.swept(devices, next),
                None => tracker.unreachable(next),
            };
            assert_eq!(
                kinds(&events),
                [(NetworkEventKind::DeviceAppeared, "192.0.2.1")]
            );
            assert_eq!(events[0].device, thread);
            assert_eq!(
                tracker.swept(vec![thread.clone()], next + RETRY),
                Vec::new()
            );
        }
    }

    #[test]
    fn a_reused_address_does_not_give_a_thread_device_another_devices_model() {
        let (mut tracker, start) = tracker(Vec::new(), &[]);
        let thread = advertised("_trel._udp", "bridge", &[]);
        let cast = advertised("_googlecast._tcp", "speaker", &[("md", "Smart speaker")]);
        assert_eq!(tracker.swept(vec![thread.clone()], start), Vec::new());
        tracker.heard(local(1), Signal::Goodbye, start + SETTLE);
        let events = tracker.swept(vec![cast.clone()], start + SWEEP_SPACING);
        assert_eq!(
            events,
            [
                NetworkEvent {
                    kind: NetworkEventKind::DeviceAppeared,
                    device: thread.clone()
                },
                NetworkEvent {
                    kind: NetworkEventKind::DeviceLeft,
                    device: thread
                },
                NetworkEvent {
                    kind: NetworkEventKind::DeviceAppeared,
                    device: cast
                },
            ]
        );
    }

    #[test]
    fn thread_with_a_model_is_immediate_and_baseline_devices_stay_silent() {
        let thread = advertised("_meshcop._udp", "bridge", &[("mn", "Smart display")]);
        let (mut current, start) = tracker(Vec::new(), &[]);
        assert_eq!(current.swept(vec![thread.clone()], start).len(), 1);
        assert_eq!(current.asked, None);
        let mut opening = Tracker::new(Vec::new(), BTreeSet::new(), GRACE, 8, start);
        let partial = advertised("_meshcop._udp", "bridge", &[]);
        assert_eq!(
            opening.swept(vec![partial], start + SWEEP_SPACING),
            Vec::new()
        );
        assert_eq!(opening.asked, None);
        assert_eq!(opening.swept(vec![thread], start + BASELINE), Vec::new());
    }

    #[test]
    fn the_baseline_and_the_sweeps_that_complete_it_give_no_event() {
        let start = Instant::now();
        let mut tracker = Tracker::new(
            vec![device(1, &["host:a"])],
            BTreeSet::new(),
            GRACE,
            8,
            start,
        );
        // The first sweep missed device 2.
        let late = tracker.swept(
            vec![device(1, &["host:a"]), device(2, &["host:b"])],
            start + SWEEP_SPACING,
        );
        assert_eq!(late, Vec::new());
        assert_eq!(tracker.present.len(), 2);
        let after = tracker.swept(
            vec![
                device(1, &["host:a"]),
                device(2, &["host:b"]),
                device(3, &["host:c"]),
            ],
            start + BASELINE,
        );
        assert_eq!(
            kinds(&after),
            [(NetworkEventKind::DeviceAppeared, "192.0.2.3")]
        );
    }

    #[test]
    fn an_announcement_from_a_new_address_asks_for_one_sweep() {
        let (mut tracker, start) = tracker(vec![device(1, &["host:a"])], &[]);
        tracker.asked = None;
        tracker.not_before = start;
        let at = start + Duration::from_secs(1);
        tracker.heard(local(1), Signal::Announce, at);
        tracker.heard(local(9), Signal::Traffic, at);
        assert_eq!(
            tracker.asked, None,
            "known devices and questions ask nothing"
        );
        tracker.heard(local(9), Signal::Announce, at);
        assert_eq!(tracker.asked, Some(at + SETTLE));
        let events = tracker.swept(
            vec![device(1, &["host:a"]), device(9, &["host:z"])],
            at + SETTLE,
        );
        assert_eq!(
            kinds(&events),
            [(NetworkEventKind::DeviceAppeared, "192.0.2.9")]
        );
        // The same address announcing again is a present device: no sweep.
        tracker.heard(local(9), Signal::Announce, at + SETTLE);
        assert_eq!(tracker.asked, None);
    }

    #[test]
    fn an_address_that_no_sweep_finds_asks_once_per_grace_period() {
        let (mut tracker, start) = tracker(Vec::new(), &[]);
        tracker.asked = None;
        tracker.heard(local(7), Signal::Announce, start);
        assert_eq!(tracker.swept(Vec::new(), start + SETTLE), Vec::new());
        tracker.heard(local(7), Signal::Announce, start + SETTLE);
        assert_eq!(tracker.asked, None);
        tracker.heard(local(7), Signal::Announce, start + GRACE);
        assert_eq!(tracker.asked, Some(start + GRACE + SETTLE));
    }

    #[test]
    fn a_goodbye_lets_a_device_go_at_the_next_sweep_that_misses_it() {
        let (mut tracker, start) = tracker(vec![device(1, &["host:a"]), device(2, &[])], &[]);
        tracker.asked = None;
        tracker.heard(local(1), Signal::Goodbye, start);
        assert_eq!(tracker.asked, Some(start + GOODBYE_SETTLE));
        // Device 2 was not heard from, but not for the grace period: it stays.
        let events = tracker.swept(Vec::new(), start + GOODBYE_SETTLE);
        assert_eq!(
            kinds(&events),
            [(NetworkEventKind::DeviceLeft, "192.0.2.1")]
        );
        assert_eq!(tracker.present.len(), 1);
        // A device that said goodbye and still answers stays.
        tracker.heard(local(2), Signal::Goodbye, start);
        assert_eq!(
            tracker.swept(vec![device(2, &[])], start + SWEEP_SPACING),
            Vec::new()
        );
        assert!(!tracker.present.iter().any(|tracked| tracked.doubtful));
    }

    #[test]
    fn a_silent_device_is_checked_after_the_grace_period_and_leaves_if_missing() {
        let (mut tracker, start) =
            tracker(vec![device(1, &["host:a"]), device(2, &["host:b"])], &[]);
        tracker.asked = None;
        tracker.not_before = start;
        // Device 2 keeps talking.
        tracker.heard(local(2), Signal::Traffic, start + GRACE / 2);
        assert_eq!(tracker.due(false), Some(start + GRACE));
        // Device 1 is checked every ten seconds until the third sweep in a
        // row misses it.
        let mut at = start + GRACE;
        for _ in 1..MISSES_TO_LEAVE {
            assert_eq!(tracker.swept(Vec::new(), at), Vec::new());
            at += SWEEP_SPACING;
            assert_eq!(tracker.due(false), Some(at));
        }
        let events = tracker.swept(Vec::new(), at);
        assert_eq!(
            kinds(&events),
            [(NetworkEventKind::DeviceLeft, "192.0.2.1")]
        );
        assert_eq!(tracker.due(false), Some(start + GRACE / 2 + GRACE));
    }

    #[test]
    fn a_silent_device_found_again_or_heard_from_starts_over() {
        let (mut tracker, start) = tracker(vec![device(1, &["host:a"])], &[]);
        let mut at = start + GRACE;
        for _ in 1..MISSES_TO_LEAVE {
            assert_eq!(tracker.swept(Vec::new(), at), Vec::new());
            at += SWEEP_SPACING;
        }
        tracker.heard(local(1), Signal::Traffic, at);
        assert_eq!(tracker.swept(Vec::new(), at), Vec::new());
        let mut at = at + GRACE;
        for _ in 1..MISSES_TO_LEAVE {
            assert_eq!(tracker.swept(Vec::new(), at), Vec::new());
            at += SWEEP_SPACING;
        }
        assert_eq!(tracker.swept(vec![device(1, &["host:a"])], at), Vec::new());
        assert_eq!(
            tracker.present.first().map(|tracked| tracked.missed),
            Some(0)
        );
    }

    #[test]
    fn a_device_answering_from_two_addresses_is_heard_on_both() {
        let (mut tracker, start) = tracker(Vec::new(), &[]);
        tracker.swept(
            vec![device(1, &["host:a"]), device(2, &["host:a"])],
            start + SWEEP_SPACING,
        );
        tracker.asked = None;
        let at = start + GRACE;
        tracker.heard(local(2), Signal::Announce, at);
        assert_eq!(
            tracker.asked, None,
            "a known device's other address asks nothing"
        );
        assert_eq!(
            tracker.present.first().map(|tracked| tracked.seen),
            Some(at)
        );
    }

    #[test]
    fn a_device_that_left_or_that_the_host_knows_returns() {
        let (mut tracker, start) = tracker(vec![device(1, &["cast:a", "host:a"])], &["upnp:tv"]);
        tracker.heard(local(1), Signal::Goodbye, start);
        let left = tracker.swept(Vec::new(), start + GOODBYE_SETTLE);
        assert_eq!(kinds(&left), [(NetworkEventKind::DeviceLeft, "192.0.2.1")]);
        // Back at another address, with only one of its identifiers.
        let back = tracker.swept(
            vec![device(5, &["host:a"]), device(6, &["upnp:tv"])],
            start + SWEEP_SPACING * 2,
        );
        assert_eq!(
            kinds(&back),
            [
                (NetworkEventKind::DeviceReturned, "192.0.2.5"),
                (NetworkEventKind::DeviceReturned, "192.0.2.6"),
            ]
        );
    }

    #[test]
    fn one_device_answering_from_two_addresses_arrives_once() {
        let (mut tracker, start) = tracker(Vec::new(), &[]);
        let events = tracker.swept(
            vec![device(1, &["host:a"]), device(2, &["host:a"])],
            start + SWEEP_SPACING,
        );
        assert_eq!(events.len(), 1);
        assert_eq!(tracker.present.len(), 1);
    }

    #[test]
    fn devices_and_quiet_addresses_are_bounded() {
        let (mut tracker, start) = tracker(Vec::new(), &[]);
        let many: Vec<NetworkDevice> = (1..=20).map(|last| device(last, &[])).collect();
        assert_eq!(tracker.swept(many, start + SWEEP_SPACING).len(), 8);
        for index in 0..2_000_u32 {
            let address = IpAddr::V4(Ipv4Addr::from(0x0A00_0000 + index));
            tracker.heard(address, Signal::Announce, start);
        }
        assert_eq!(tracker.quiet.len(), MAX_QUIET);
    }

    #[test]
    fn a_failed_sweep_concludes_nothing_and_waits_before_the_next() {
        let (mut tracker, start) = tracker(vec![device(1, &["host:a"])], &[]);
        tracker.unreachable(start + GRACE);
        assert_eq!(tracker.present.len(), 1);
        assert!(
            tracker
                .due(false)
                .is_some_and(|at| at >= start + GRACE + RETRY)
        );
    }

    #[test]
    fn a_deaf_source_sweeps_every_grace_period() {
        let (mut tracker, start) = tracker(Vec::new(), &[]);
        tracker.asked = None;
        tracker.not_before = start;
        assert_eq!(tracker.due(false), None);
        assert_eq!(tracker.due(true), Some(start + GRACE));
    }

    #[test]
    fn options_are_checked() {
        assert!(checked(None, None).is_ok());
        assert!(checked(None, Some(9_999)).is_err());
        assert!(checked(None, Some(3_600_001)).is_err());
        assert!(checked(Some(vec!["cast:0123".into(), "host:tv".into()]), None).is_ok());
        assert!(checked(Some(vec!["not an id".into()]), None).is_err());
        assert!(checked(Some(vec![String::new()]), None).is_err());
        let many = (0..=MAX_KNOWN).map(|i| format!("host:{i}")).collect();
        assert!(checked(Some(many), None).is_err());
    }

    /// A loopback responder answering every query with `answers` while
    /// `answering` holds, as a device answers a legacy unicast question.
    async fn responder(
        answers: Vec<Vec<u8>>,
        answering: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> SocketAddr {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let address = socket.local_addr().unwrap();
        tokio::spawn(async move {
            let mut packet = vec![0; 1500];
            while let Ok((_, from)) = socket.recv_from(&mut packet).await {
                if answering.load(std::sync::atomic::Ordering::SeqCst) {
                    for answer in &answers {
                        socket.send_to(answer, from).await.ok();
                    }
                }
            }
        });
        address
    }

    fn network(mdns: SocketAddr, ssdp: SocketAddr) -> LocalNetwork {
        LocalNetwork::new()
            .with_limits(NetworkLimits {
                listen_ms: 200,
                timeout_ms: 5_000,
                ..NetworkLimits::default()
            })
            .unwrap()
            .with_targets(mdns, ssdp)
    }

    #[tokio::test]
    async fn a_device_that_announces_itself_then_says_goodbye_arrives_and_leaves() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let answering = Arc::new(AtomicBool::new(false));
        let announce = response(&[(
            "_ssh._tcp.local",
            dns::PTR,
            encode("workbench._ssh._tcp.local"),
        )]);
        let mdns = responder(vec![announce.clone()], Arc::clone(&answering)).await;
        let silent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let network = network(mdns, silent.local_addr().unwrap());
        // The group the source hears, on loopback: the test speaks for the device.
        let group = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let heard_at = group.local_addr().unwrap();
        let device = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let listener = Listener::new(Some(group), None, device.local_addr().unwrap().port());
        let baseline = network.devices(&CancellationToken::new()).await.unwrap();
        assert_eq!(baseline, Vec::new());
        // Past the baseline, with no spacing to wait for.
        let now = Instant::now();
        let mut tracker = Tracker::new(baseline, BTreeSet::new(), GRACE, 8, now);
        (tracker.asked, tracker.not_before, tracker.baseline_until) = (None, now, now);
        let running = Running {
            network,
            tracker,
            listener,
            due: VecDeque::new(),
        };

        answering.store(true, Ordering::SeqCst);
        device.send_to(&announce, heard_at).await.unwrap();
        let (appeared, mut running) = running.next_event().await.unwrap().unwrap();
        assert_eq!(appeared.kind, NetworkEventKind::DeviceAppeared);
        assert_eq!(appeared.device.name.as_deref(), Some("workbench"));

        answering.store(false, Ordering::SeqCst);
        running.tracker.not_before = Instant::now();
        let mut goodbye = announce;
        let ttl = 12 + encode("_ssh._tcp.local").len() + 4;
        goodbye[ttl..ttl + 4].copy_from_slice(&[0, 0, 0, 0]);
        device.send_to(&goodbye, heard_at).await.unwrap();
        let (left, _) = running.next_event().await.unwrap().unwrap();
        assert_eq!(left.kind, NetworkEventKind::DeviceLeft);
        assert_eq!(left.device.name.as_deref(), Some("workbench"));
    }

    #[tokio::test]
    async fn a_closed_source_yields_no_more_events() {
        let silent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = silent.local_addr().unwrap();
        let listener = Listener::new(None, None, 5353);
        let mut source =
            NetworkEventSource::open(network(target, target), listener, BTreeSet::new(), GRACE)
                .await
                .unwrap();
        source.close();
        assert!(source.next().await.is_none());
    }
}
