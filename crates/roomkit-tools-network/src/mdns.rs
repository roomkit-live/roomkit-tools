//! A multicast DNS sweep (RFC 6762, DNS-SD RFC 6763).
//!
//! The sweep joins the mDNS group on port 5353, beside the system's own
//! responder (mDNSResponder, Avahi, Windows), which it shares the port with:
//! it asks there, and hears the answers every device sends the group. Where
//! the port cannot be shared, it asks from a port of its own and hears the
//! devices that answer such a "legacy unicast" querier directly (RFC 6762
//! §6.7); some do not (Java's `JmDNS`, Android's debugging service, Windows).

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use roomkit_tools_core::ToolError;
use tokio::net::UdpSocket;
use tokio::time::Instant;

use crate::dns::{self, Data, Name, Record};
use crate::events::Signal;
use crate::inventory::Announcement;
use crate::multicast;
use crate::types::NetworkProtocol;

/// The mDNS group and port.
pub(crate) const GROUP: SocketAddr =
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(224, 0, 0, 251)), 5353);
/// DNS-SD's list of the service types announced (RFC 6763 §9).
const SERVICE_TYPES: &str = "_services._dns-sd._udp.local";
/// Types asked for directly too, for devices that do not answer the list.
const COMMON_TYPES: [&str; 28] = [
    "_googlecast._tcp",
    "_airplay._tcp",
    "_raop._tcp",
    "_hap._tcp",
    "_hap._udp",
    "_matter._tcp",
    "_matterc._udp",
    "_ipp._tcp",
    "_ipps._tcp",
    "_printer._tcp",
    "_pdl-datastream._tcp",
    "_http._tcp",
    "_https._tcp",
    "_ssh._tcp",
    "_sftp-ssh._tcp",
    "_smb._tcp",
    "_afpovertcp._tcp",
    "_nfs._tcp",
    "_ftp._tcp",
    "_rfb._tcp",
    "_telnet._tcp",
    "_spotify-connect._tcp",
    "_androidtvremote2._tcp",
    "_adb._tcp",
    "_adb-tls-connect._tcp",
    "_adb-tls-pairing._tcp",
    "_hue._tcp",
    "_home-assistant._tcp",
];
const QUERY_ID: u16 = 0x6e74;
const MAX_TYPES: usize = 128;
const MAX_INSTANCES: usize = 1_024;
const MAX_QUERIES: usize = 512;
const MAX_HOST_ADDRESSES: usize = 4;
/// Larger than any mDNS packet (RFC 6762 §17: 9,000 bytes).
const PACKET_BYTES: usize = 9_000;

/// Ask the network at `target` (the mDNS group, outside tests) for every
/// service it announces, for `listen`, and return what answered.
pub(crate) async fn sweep(
    target: SocketAddr,
    listen: Duration,
) -> Result<Vec<Announcement>, ToolError> {
    // The group's port only for the group: a responder on loopback, in tests,
    // answers the port that asked.
    let group = match target {
        SocketAddr::V4(group) if group.ip().is_multicast() => {
            multicast::shared_socket(*group.ip(), group.port()).ok()
        }
        SocketAddr::V4(_) | SocketAddr::V6(_) => None,
    };
    let unicast = UdpSocket::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0))
        .await
        .map_err(|error| io("open a discovery socket", error))?;
    // RFC 6762 §11: multicast DNS packets go with an IP TTL of 255.
    unicast.set_multicast_ttl_v4(255).ok();
    let mut sweep = Sweep::new(target, unicast, group);
    let start = Instant::now();
    let deadline = start + listen;
    // Answers get lost on a busy network: the types are asked again once,
    // as a querier repeats its questions (RFC 6762 §5.2), and what the
    // answers left out is asked for twice.
    let mut follow_ups = vec![
        (start + listen * 7 / 10, false),
        (start + listen * 2 / 5, true),
    ];
    sweep.ask(&Name::dotted(SERVICE_TYPES), dns::PTR).await?;
    for kind in COMMON_TYPES {
        sweep
            .add_type(Name::dotted(&format!("{kind}.local")))
            .await?;
    }
    let mut unicast_packet = vec![0; PACKET_BYTES];
    let mut group_packet = vec![0; PACKET_BYTES];
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        if let Some(&(at, again)) = follow_ups.last()
            && now >= at
        {
            follow_ups.pop();
            sweep.follow_up(again).await?;
        }
        let wake = follow_ups
            .last()
            .map_or(deadline, |(at, _)| (*at).min(deadline));
        // A failed receive (an ICMP error a system reports on the socket)
        // ends nothing: answers from other devices keep coming.
        let heard = tokio::select! {
            received = sweep.unicast.recv_from(&mut unicast_packet) => {
                received.ok().and_then(|(length, from)| Some((unicast_packet.get(..length)?, from)))
            }
            received = multicast::receive(sweep.group.as_ref(), &mut group_packet) => {
                received.ok().and_then(|(length, from)| Some((group_packet.get(..length)?, from)))
            }
            () = tokio::time::sleep_until(wake) => None,
        };
        let Some((packet, from)) = heard else {
            continue;
        };
        if from.port() != target.port() {
            continue;
        }
        if let Some(records) = dns::records(packet) {
            sweep.read(records, from.ip()).await?;
        }
    }
    Ok(sweep.announcements())
}

/// What a packet heard on the group says of the device that sent it: an
/// answer announces its records, or withdraws them when every record it
/// carries has a zero TTL (RFC 6762 §10.1); a question, or a packet that
/// cannot be read, says only that the sender is there.
pub(crate) fn heard(packet: &[u8]) -> Signal {
    match dns::records(packet) {
        Some(records) if !records.is_empty() && records.iter().all(|r| r.ttl == 0) => {
            Signal::Goodbye
        }
        Some(records) if !records.is_empty() => Signal::Announce,
        Some(_) | None => Signal::Traffic,
    }
}

fn io(operation: &'static str, error: std::io::Error) -> ToolError {
    ToolError::Io {
        operation,
        source: error,
    }
}

/// `name` when it is a service type, `_<service>._tcp.local` or `._udp.local`.
fn service_type(name: &Name) -> bool {
    match name.labels() {
        [service, protocol, domain] => {
            service.starts_with('_')
                && (protocol.eq_ignore_ascii_case("_tcp") || protocol.eq_ignore_ascii_case("_udp"))
                && domain.eq_ignore_ascii_case("local")
        }
        _ => false,
    }
}

struct Instance {
    name: Name,
    source: IpAddr,
}

struct Sweep {
    target: SocketAddr,
    /// A port of the sweep's own, which devices answer directly.
    unicast: UdpSocket,
    /// The group's port, shared with the system's responder, where the
    /// answers sent to the group arrive; None where it cannot be shared.
    group: Option<UdpSocket>,
    queries: usize,
    types: BTreeMap<String, Name>,
    instances: BTreeMap<String, Instance>,
    services: BTreeMap<String, (u16, Name)>,
    texts: BTreeMap<String, Vec<(String, String)>>,
    hosts: BTreeMap<String, Vec<IpAddr>>,
}

impl Sweep {
    fn new(target: SocketAddr, unicast: UdpSocket, group: Option<UdpSocket>) -> Self {
        Self {
            target,
            unicast,
            group,
            queries: 0,
            types: BTreeMap::new(),
            instances: BTreeMap::new(),
            services: BTreeMap::new(),
            texts: BTreeMap::new(),
            hosts: BTreeMap::new(),
        }
    }

    /// Ask the questions, one packet from each socket; past the sweep's
    /// budget, nothing. A send fails the sweep only when no socket sent it.
    async fn ask_all(&mut self, questions: &[(&Name, u16)]) -> Result<(), ToolError> {
        if self.queries == MAX_QUERIES {
            return Ok(());
        }
        let Some(packet) = dns::query(QUERY_ID, questions) else {
            return Ok(());
        };
        self.queries += 1;
        let direct = self.unicast.send_to(&packet, self.target).await;
        let shared = match &self.group {
            Some(group) => group.send_to(&packet, self.target).await.is_ok(),
            None => false,
        };
        match direct {
            Err(error) if !shared => Err(io("send a discovery query", error)),
            Ok(_) | Err(_) => Ok(()),
        }
    }

    async fn ask(&mut self, name: &Name, kind: u16) -> Result<(), ToolError> {
        self.ask_all(&[(name, kind)]).await
    }

    async fn add_type(&mut self, kind: Name) -> Result<(), ToolError> {
        if !service_type(&kind)
            || self.types.len() == MAX_TYPES
            || self.types.contains_key(&kind.key())
        {
            return Ok(());
        }
        self.types.insert(kind.key(), kind.clone());
        self.ask(&kind, dns::PTR).await
    }

    async fn read(&mut self, records: Vec<Record>, source: IpAddr) -> Result<(), ToolError> {
        for record in records {
            if record.ttl == 0 {
                continue;
            }
            match record.data {
                Data::Ptr(target) if record.name.key() == SERVICE_TYPES => {
                    self.add_type(target).await?;
                }
                Data::Ptr(target) => {
                    if service_type(&target.parent())
                        && target.len() == 4
                        && self.instances.len() < MAX_INSTANCES
                    {
                        self.instances.entry(target.key()).or_insert(Instance {
                            name: target,
                            source,
                        });
                    }
                }
                Data::Srv { port, target } => {
                    if self.services.len() < MAX_INSTANCES {
                        self.services.insert(record.name.key(), (port, target));
                    }
                }
                Data::Txt(entries) => {
                    if self.texts.len() < MAX_INSTANCES {
                        self.texts.insert(record.name.key(), entries);
                    }
                }
                Data::A(address) => self.add_address(&record.name, IpAddr::V4(address)),
                Data::Aaaa(address) => self.add_address(&record.name, IpAddr::V6(address)),
                Data::Other => {}
            }
        }
        Ok(())
    }

    fn add_address(&mut self, host: &Name, address: IpAddr) {
        if self.hosts.len() == MAX_INSTANCES && !self.hosts.contains_key(&host.key()) {
            return;
        }
        let addresses = self.hosts.entry(host.key()).or_default();
        if addresses.len() < MAX_HOST_ADDRESSES && !addresses.contains(&address) {
            addresses.push(address);
        }
    }

    /// Ask again for what the answers left out: an instance's SRV and TXT
    /// records, and the addresses of the hosts they name; with `again`, every
    /// type's instances too.
    async fn follow_up(&mut self, again: bool) -> Result<(), ToolError> {
        if again {
            let types: Vec<Name> = self.types.values().cloned().collect();
            for kind in &types {
                self.ask(kind, dns::PTR).await?;
            }
        }
        let missing: Vec<Name> = self
            .instances
            .iter()
            .filter(|(key, _)| !self.services.contains_key(*key) || !self.texts.contains_key(*key))
            .map(|(_, instance)| instance.name.clone())
            .collect();
        for name in &missing {
            self.ask_all(&[(name, dns::SRV), (name, dns::TXT)]).await?;
        }
        let hosts: BTreeSet<Name> = self
            .services
            .values()
            .filter(|(_, target)| !self.hosts.contains_key(&target.key()))
            .map(|(_, target)| target.clone())
            .collect();
        for host in &hosts {
            self.ask(host, dns::A).await?;
        }
        Ok(())
    }

    fn announcements(self) -> Vec<Announcement> {
        self.instances
            .into_iter()
            .map(|(key, instance)| {
                let service = self.services.get(&key);
                // A host on two networks (Ethernet and Wi-Fi) has an address
                // on each: the one it answered from, else its first IPv4.
                let address = service
                    .and_then(|(_, host)| self.hosts.get(&host.key()))
                    .and_then(|addresses| {
                        addresses
                            .iter()
                            .find(|address| **address == instance.source)
                            .or_else(|| addresses.iter().find(|address| address.is_ipv4()))
                            .or_else(|| addresses.first())
                    })
                    .copied()
                    .unwrap_or(instance.source);
                let kind = instance
                    .name
                    .labels()
                    .get(1..3)
                    .map(|labels| labels.join("."))
                    .unwrap_or_default();
                let host = service.and_then(|(_, host)| {
                    let labels = host.labels();
                    match labels {
                        [name, domain] if domain.eq_ignore_ascii_case("local") => {
                            Some(name.clone())
                        }
                        _ => None,
                    }
                });
                Announcement {
                    address,
                    protocol: NetworkProtocol::Mdns,
                    kinds: vec![kind],
                    port: service.map(|(port, _)| *port),
                    instance: instance.name.first().map(str::to_owned),
                    host,
                    txt: self.texts.get(&key).cloned().unwrap_or_default(),
                    ..Announcement::default()
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dns::tests::{encode, response};

    /// A responder on loopback answering every query with `answers`, the
    /// way a device answers a legacy unicast question: to the asking port.
    async fn responder(answers: Vec<Vec<u8>>) -> SocketAddr {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let address = socket.local_addr().unwrap();
        tokio::spawn(async move {
            let mut packet = vec![0; 1500];
            while let Ok((_, from)) = socket.recv_from(&mut packet).await {
                for answer in &answers {
                    socket.send_to(answer, from).await.ok();
                }
            }
        });
        address
    }

    #[tokio::test]
    async fn a_sweep_follows_types_to_instances_and_their_addresses() {
        let mut srv = vec![0, 0, 0, 0, 0x1F, 0x49];
        srv.extend(encode("host-1.local"));
        let answers = vec![
            response(&[(SERVICE_TYPES, dns::PTR, encode("_googlecast._tcp.local"))]),
            response(&[
                (
                    "_googlecast._tcp.local",
                    dns::PTR,
                    encode("Kitchen speaker._googlecast._tcp.local"),
                ),
                ("Kitchen speaker._googlecast._tcp.local", dns::SRV, srv),
                (
                    "Kitchen speaker._googlecast._tcp.local",
                    dns::TXT,
                    b"\x08fn=Hello\x06md=Box".to_vec(),
                ),
                ("host-1.local", dns::A, vec![192, 0, 2, 9]),
            ]),
        ];
        let target = responder(answers).await;
        let found = sweep(target, Duration::from_millis(400)).await.unwrap();
        assert_eq!(found.len(), 1);
        let speaker = &found[0];
        assert_eq!(speaker.address, IpAddr::V4(Ipv4Addr::new(192, 0, 2, 9)));
        assert_eq!(speaker.kinds, ["_googlecast._tcp"]);
        assert_eq!(speaker.port, Some(8009));
        assert_eq!(speaker.instance.as_deref(), Some("Kitchen speaker"));
        assert_eq!(speaker.host.as_deref(), Some("host-1"));
        assert!(speaker.txt.contains(&("fn".into(), "Hello".into())));
    }

    #[tokio::test]
    async fn an_instance_without_an_address_record_keeps_the_answering_address() {
        let answers = vec![response(&[(
            "_ssh._tcp.local",
            dns::PTR,
            encode("box._ssh._tcp.local"),
        )])];
        let target = responder(answers).await;
        let found = sweep(target, Duration::from_millis(300)).await.unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].address, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(found[0].port, None);
    }

    #[tokio::test]
    async fn goodbyes_and_other_ports_are_ignored() {
        let mut goodbye =
            response(&[("_ssh._tcp.local", dns::PTR, encode("gone._ssh._tcp.local"))]);
        // The record's TTL, after its name, type and class.
        let ttl = 12 + encode("_ssh._tcp.local").len() + 4;
        goodbye[ttl..ttl + 4].copy_from_slice(&[0, 0, 0, 0]);
        let target = responder(vec![goodbye]).await;
        assert_eq!(
            sweep(target, Duration::from_millis(300)).await.unwrap(),
            Vec::new()
        );
    }

    #[test]
    fn heard_packets_announce_withdraw_or_only_show_their_sender() {
        let announce = response(&[("_ssh._tcp.local", dns::PTR, encode("box._ssh._tcp.local"))]);
        assert_eq!(heard(&announce), Signal::Announce);
        let mut goodbye = announce.clone();
        let ttl = 12 + encode("_ssh._tcp.local").len() + 4;
        goodbye[ttl..ttl + 4].copy_from_slice(&[0, 0, 0, 0]);
        assert_eq!(heard(&goodbye), Signal::Goodbye);
        let question = dns::query(1, &[(&Name::dotted("_ssh._tcp.local"), dns::PTR)]).unwrap();
        assert_eq!(heard(&question), Signal::Traffic);
        assert_eq!(heard(&[0x84]), Signal::Traffic);
    }

    #[test]
    fn service_types_have_three_labels() {
        assert!(service_type(&Name::dotted("_hap._tcp.local")));
        assert!(service_type(&Name::dotted("_matterc._UDP.LOCAL")));
        assert!(!service_type(&Name::dotted("hap._tcp.local")));
        assert!(!service_type(&Name::dotted("_x._sub._hap._tcp.local")));
    }
}
