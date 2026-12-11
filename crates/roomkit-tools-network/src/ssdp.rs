//! A UPnP search (SSDP, UPnP Device Architecture 2.0 §1.3) from an ephemeral
//! port, then each device's description, read from the address that answered.
//!
//! A search response names a description URL: the device writes it, so it is
//! only read when it points at the address the response came from, through
//! the repository's checked HTTP client (no redirect, no proxy, a bounded
//! body), and parsed by a reader that resolves no external entity.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use quick_xml::events::Event;
use roomkit_tools_core::ToolError;
use roomkit_tools_http::{NetworkPolicy, checked_client, parse_url, read_body};
use tokio::net::UdpSocket;
use tokio::time::Instant;

use crate::events::Signal;
use crate::inventory::Announcement;
use crate::types::NetworkProtocol;

/// The SSDP group and port.
pub(crate) const GROUP: SocketAddr =
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(239, 255, 255, 250)), 1900);
const SEARCH: &str = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: ssdp:all\r\n\r\n";
const PACKET_BYTES: usize = 4_096;
const MAX_HEADERS: usize = 32;
const MAX_URL_BYTES: usize = 1_024;
/// The answers kept: one per device and description.
const MAX_ROOTS: usize = 256;
const MAX_KINDS: usize = 64;
/// The most descriptions read in one sweep, each within its own deadline.
const MAX_DESCRIPTIONS: usize = 64;
const DESCRIPTION_TIMEOUT: Duration = Duration::from_secs(3);
/// XML events read from one description, and how deep its elements go.
const MAX_XML_EVENTS: usize = 20_000;
const MAX_XML_DEPTH: usize = 32;

/// Search the network at `target` (the SSDP group, outside tests) for
/// `listen`, then read the descriptions of what answered.
pub(crate) async fn sweep(
    target: SocketAddr,
    listen: Duration,
    max_description_bytes: usize,
) -> Result<Vec<Announcement>, ToolError> {
    let socket = UdpSocket::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0))
        .await
        .map_err(|error| io("open a discovery socket", error))?;
    socket.set_multicast_ttl_v4(2).ok();
    let start = Instant::now();
    let deadline = start + listen;
    // UDP may lose a search: the specification asks for more than one.
    let mut searches = vec![start + listen / 3, start];
    let mut roots: BTreeMap<(IpAddr, String), Announcement> = BTreeMap::new();
    let mut packet = vec![0; PACKET_BYTES];
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        if searches.last().is_some_and(|at| now >= *at) {
            searches.pop();
            socket
                .send_to(SEARCH.as_bytes(), target)
                .await
                .map_err(|error| io("send a discovery query", error))?;
        }
        let wake = searches.last().map_or(deadline, |at| (*at).min(deadline));
        let Ok(Ok((length, from))) =
            tokio::time::timeout_at(wake, socket.recv_from(&mut packet)).await
        else {
            continue;
        };
        if let Some(response) = packet.get(..length).and_then(response) {
            add(&mut roots, from.ip(), response);
        }
    }
    let mut announcements: Vec<Announcement> = roots.into_values().collect();
    // Side by side, each within its own deadline; dropping the set (a
    // cancelled call) aborts the requests still running.
    let mut reading = tokio::task::JoinSet::new();
    for (index, root) in announcements.iter().enumerate().take(MAX_DESCRIPTIONS) {
        let (location, address) = (root.location.clone(), root.address);
        reading.spawn(async move {
            (
                index,
                describe(location, address, max_description_bytes).await,
            )
        });
    }
    while let Some(read) = reading.join_next().await {
        if let Ok((index, Some(description))) = read
            && let Some(root) = announcements.get_mut(index)
        {
            description.apply(root);
        }
    }
    Ok(announcements)
}

fn io(operation: &'static str, error: std::io::Error) -> ToolError {
    ToolError::Io {
        operation,
        source: error,
    }
}

/// What one search response says.
#[derive(Debug, Default, PartialEq, Eq)]
struct Response {
    kind: Option<String>,
    uuid: Option<String>,
    location: Option<String>,
}

/// A search response's headers, or None for anything else: a search sent by
/// another host, a notification, a packet that is no HTTP.
fn response(packet: &[u8]) -> Option<Response> {
    let text = std::str::from_utf8(packet).ok()?;
    let mut lines = text.split("\r\n");
    let status = lines.next()?;
    if !status.starts_with("HTTP/1.") || status.split(' ').nth(1) != Some("200") {
        return None;
    }
    let mut response = Response::default();
    for line in lines.take(MAX_HEADERS) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() || value.len() > MAX_URL_BYTES {
            continue;
        }
        match name.trim().to_ascii_lowercase().as_str() {
            "st" => response.kind = Some(value.to_owned()),
            "usn" => {
                let device = value.split("::").next().unwrap_or(value);
                response.uuid = device.strip_prefix("uuid:").map(str::to_owned);
            }
            "location" => response.location = Some(value.to_owned()),
            _ => {}
        }
    }
    Some(response)
}

/// What a packet heard on the group says of the device that sent it: a
/// notification announces the device (`ssdp:alive`, `ssdp:update`) or says it
/// is leaving (`ssdp:byebye`); a search, or anything else, says only that the
/// sender is there.
pub(crate) fn heard(packet: &[u8]) -> Signal {
    let Ok(text) = std::str::from_utf8(packet) else {
        return Signal::Traffic;
    };
    let mut lines = text.split("\r\n");
    if lines.next() != Some("NOTIFY * HTTP/1.1") {
        return Signal::Traffic;
    }
    for line in lines.take(MAX_HEADERS) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("nts") {
            return match value.trim().to_ascii_lowercase().as_str() {
                "ssdp:alive" | "ssdp:update" => Signal::Announce,
                "ssdp:byebye" => Signal::Goodbye,
                _ => Signal::Traffic,
            };
        }
    }
    Signal::Traffic
}

/// File a response under its device: the address it came from and its
/// description, else its UUID.
fn add(roots: &mut BTreeMap<(IpAddr, String), Announcement>, address: IpAddr, response: Response) {
    let Some(key) = response.location.clone().or_else(|| response.uuid.clone()) else {
        return;
    };
    let key = (address, key);
    if roots.len() == MAX_ROOTS && !roots.contains_key(&key) {
        return;
    }
    let root = roots.entry(key).or_insert_with(|| Announcement {
        address,
        protocol: NetworkProtocol::Upnp,
        location: response.location.clone(),
        ..Announcement::default()
    });
    if let Some(uuid) = response.uuid
        && root.uuid.is_none()
    {
        root.uuid = Some(uuid);
    }
    if let Some(kind) = response.kind {
        // `upnp:rootdevice` and `uuid:<device>` name no kind of service.
        let named = kind.starts_with("urn:");
        if named && root.kinds.len() < MAX_KINDS && !root.kinds.contains(&kind) {
            root.kinds.push(kind);
        }
    }
}

/// What a device description says of its root device.
#[derive(Debug, Default, PartialEq, Eq)]
struct Description {
    name: Option<String>,
    manufacturer: Option<String>,
    model: Option<String>,
    uuid: Option<String>,
    kinds: Vec<String>,
}

impl Description {
    fn apply(self, root: &mut Announcement) {
        root.name = self.name;
        root.manufacturer = self.manufacturer;
        root.model = self.model;
        if root.uuid.is_none() {
            root.uuid = self.uuid;
        }
        for kind in self.kinds {
            if root.kinds.len() < MAX_KINDS && !root.kinds.contains(&kind) {
                root.kinds.push(kind);
            }
        }
    }
}

/// Read the description at `location` when it points at `address`, the
/// address that answered, within its deadline; None otherwise.
async fn describe(
    location: Option<String>,
    address: IpAddr,
    max_bytes: usize,
) -> Option<Description> {
    let url = parse_url(&location?, MAX_URL_BYTES).ok()?;
    let host: IpAddr = url.host_str()?.trim_matches(['[', ']']).parse().ok()?;
    if host != address {
        return None;
    }
    let origin = url.origin().ascii_serialization();
    let policy = NetworkPolicy {
        allowed_origins: Some(vec![origin.clone()]),
        private_origins: vec![origin],
    };
    let read = async {
        let client = checked_client(&url, &policy).await.ok()?;
        let mut response = client.get(url).send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let body = read_body(&mut response, max_bytes).await.ok()?;
        description(&body)
    };
    tokio::time::timeout(DESCRIPTION_TIMEOUT, read)
        .await
        .ok()
        .flatten()
}

/// The root device's name, manufacturer, model and UDN, and every device and
/// service type the description declares, or None for a document that is no
/// description or cannot be read within the bounds.
fn description(xml: &[u8]) -> Option<Description> {
    let mut reader = quick_xml::Reader::from_reader(xml);
    // Text is kept whole: a reference splits it, and its spaces belong to it.
    reader.config_mut().trim_text(false);
    let mut description = Description::default();
    // The path of element names to the current one, and the text read in it.
    let mut path: Vec<String> = Vec::new();
    let mut text = String::new();
    let mut root_device = None;
    for _ in 0..MAX_XML_EVENTS {
        match reader.read_event().ok()? {
            Event::Start(start) => {
                let name = start.local_name().as_ref().to_owned();
                if name == "device" && root_device.is_none() {
                    root_device = Some(path.len() + 1);
                }
                path.push(name);
                if path.len() > MAX_XML_DEPTH {
                    return None;
                }
                text.clear();
            }
            Event::Text(content) => push_bounded(&mut text, &content.xml10_content()),
            Event::CData(content) => push_bounded(&mut text, &content.xml10_content()),
            Event::GeneralRef(reference) => {
                let character = match reference.xml10_content().as_ref() {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    // Any other entity would need the DTD, which is never read.
                    _ => reference.resolve_char_ref().ok().flatten(),
                };
                if let Some(character) = character {
                    push_bounded(&mut text, character.encode_utf8(&mut [0; 4]));
                }
            }
            Event::End(_) => {
                let depth = path.len();
                let name = path.pop()?;
                let value = std::mem::take(&mut text);
                let value = value.trim();
                if value.is_empty() {
                    continue;
                }
                if matches!(name.as_str(), "deviceType" | "serviceType")
                    && description.kinds.len() < MAX_KINDS
                    && !description.kinds.iter().any(|kind| kind == value)
                {
                    description.kinds.push(value.to_owned());
                }
                // A field of the root device itself, not of an embedded one.
                if root_device.is_some_and(|device| depth == device + 1) {
                    let field = match name.as_str() {
                        "friendlyName" => &mut description.name,
                        "manufacturer" => &mut description.manufacturer,
                        "modelName" => &mut description.model,
                        "UDN" => &mut description.uuid,
                        _ => continue,
                    };
                    *field = Some(value.to_owned());
                }
            }
            Event::Eof => break,
            Event::Empty(_)
            | Event::Comment(_)
            | Event::Decl(_)
            | Event::PI(_)
            | Event::DocType(_) => {}
        }
    }
    description.uuid = description
        .uuid
        .map(|udn| udn.strip_prefix("uuid:").unwrap_or(&udn).to_owned());
    root_device.map(|_| description)
}

/// A field's text, of which more than a field holds is dropped.
fn push_bounded(text: &mut String, more: &str) {
    const MAX_FIELD_BYTES: usize = 1_024;
    if text.len() + more.len() <= MAX_FIELD_BYTES {
        text.push_str(more);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const ROUTER: &str = r#"<?xml version="1.0"?>
<root xmlns="urn:schemas-upnp-org:device-1-0">
  <device>
    <deviceType>urn:schemas-upnp-org:device:InternetGatewayDevice:1</deviceType>
    <friendlyName>Home &amp; Office router</friendlyName>
    <manufacturer>Example Networks</manufacturer>
    <modelName>EX-100</modelName>
    <UDN>uuid:1234-abcd</UDN>
    <deviceList>
      <device>
        <deviceType>urn:schemas-upnp-org:device:WANDevice:1</deviceType>
        <friendlyName>Embedded</friendlyName>
        <serviceList><service>
          <serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>
        </service></serviceList>
      </device>
    </deviceList>
  </device>
</root>"#;

    #[test]
    fn descriptions_read_the_root_device_and_every_type() {
        let read = description(ROUTER.as_bytes()).unwrap();
        assert_eq!(read.name.as_deref(), Some("Home & Office router"));
        assert_eq!(read.manufacturer.as_deref(), Some("Example Networks"));
        assert_eq!(read.model.as_deref(), Some("EX-100"));
        assert_eq!(read.uuid.as_deref(), Some("1234-abcd"));
        assert_eq!(
            read.kinds,
            [
                "urn:schemas-upnp-org:device:InternetGatewayDevice:1",
                "urn:schemas-upnp-org:device:WANDevice:1",
                "urn:schemas-upnp-org:service:WANIPConnection:1",
            ]
        );
    }

    #[test]
    fn descriptions_resolve_no_entity_of_their_own() {
        let xml = r#"<?xml version="1.0"?>
<!DOCTYPE root [<!ENTITY secret SYSTEM "file:///etc/passwd"><!ENTITY big "AAAA">]>
<root><device><friendlyName>a&secret;&big;&#66;</friendlyName></device></root>"#;
        let read = description(xml.as_bytes()).unwrap();
        assert_eq!(read.name.as_deref(), Some("aB"));
    }

    #[test]
    fn unreadable_or_unbounded_documents_are_refused() {
        assert!(description(b"<root><device><friendlyName>x</root>").is_none());
        assert!(description(b"<html>no device</html>").is_none());
        let deep = format!("{}{}", "<a>".repeat(64), "</a>".repeat(64));
        assert!(description(deep.as_bytes()).is_none());
        let long = format!(
            "<root><device><friendlyName>{}</friendlyName></device></root>",
            "x".repeat(5_000)
        );
        assert_eq!(description(long.as_bytes()).unwrap().name, None);
    }

    #[test]
    fn search_responses_name_a_kind_a_device_and_a_description() {
        let packet = b"HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=1800\r\nLOCATION: http://192.0.2.1:8080/desc.xml\r\nST: urn:schemas-upnp-org:service:WANIPConnection:1\r\nUSN: uuid:1234-abcd::urn:schemas-upnp-org:service:WANIPConnection:1\r\n\r\n";
        assert_eq!(
            response(packet).unwrap(),
            Response {
                kind: Some("urn:schemas-upnp-org:service:WANIPConnection:1".into()),
                uuid: Some("1234-abcd".into()),
                location: Some("http://192.0.2.1:8080/desc.xml".into()),
            }
        );
        assert!(response(b"M-SEARCH * HTTP/1.1\r\nST: ssdp:all\r\n\r\n").is_none());
        assert!(response(b"HTTP/1.1 404 Not Found\r\n\r\n").is_none());
        assert!(response(&[0xff, 0xfe]).is_none());
    }

    #[test]
    fn notifications_announce_a_device_or_say_it_leaves() {
        let alive = b"NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nNT: upnp:rootdevice\r\nNTS: ssdp:alive\r\nUSN: uuid:9::upnp:rootdevice\r\n\r\n";
        assert_eq!(heard(alive), Signal::Announce);
        let byebye = b"NOTIFY * HTTP/1.1\r\nnts:  SSDP:BYEBYE \r\n\r\n";
        assert_eq!(heard(byebye), Signal::Goodbye);
        assert_eq!(heard(SEARCH.as_bytes()), Signal::Traffic);
        assert_eq!(
            heard(b"NOTIFY * HTTP/1.1\r\nNTS: other\r\n\r\n"),
            Signal::Traffic
        );
        assert_eq!(heard(&[0xff, 0xfe]), Signal::Traffic);
    }

    /// A device on loopback: its search response names a description it
    /// serves, or one on another address.
    async fn device(description_host: Option<&str>) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0; 1024];
                let _request = stream.read(&mut request).await;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ROUTER}",
                    ROUTER.len()
                );
                stream.write_all(reply.as_bytes()).await.ok();
            }
        });
        let host = description_host.map_or_else(
            || http.to_string(),
            |host| format!("{host}:{}", http.port()),
        );
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let address = socket.local_addr().unwrap();
        tokio::spawn(async move {
            let mut packet = vec![0; 1500];
            while let Ok((_, from)) = socket.recv_from(&mut packet).await {
                let answer = format!(
                    "HTTP/1.1 200 OK\r\nLOCATION: http://{host}/desc.xml\r\nST: upnp:rootdevice\r\nUSN: uuid:1234-abcd::upnp:rootdevice\r\n\r\n"
                );
                socket.send_to(answer.as_bytes(), from).await.ok();
            }
        });
        address
    }

    #[tokio::test]
    async fn a_sweep_reads_the_description_of_the_address_that_answered() {
        let target = device(None).await;
        let found = sweep(target, Duration::from_millis(300), 65_536)
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        let router = &found[0];
        assert_eq!(router.address, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(router.name.as_deref(), Some("Home & Office router"));
        assert_eq!(router.uuid.as_deref(), Some("1234-abcd"));
        assert!(
            router
                .kinds
                .iter()
                .any(|kind| kind.contains("WANIPConnection"))
        );
    }

    #[tokio::test]
    async fn a_description_elsewhere_than_the_answering_address_is_not_read() {
        let target = device(Some("192.0.2.1")).await;
        let found = sweep(target, Duration::from_millis(300), 65_536)
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, None);
        assert_eq!(found[0].kinds, Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_description_over_the_host_limit_is_not_read() {
        let target = device(None).await;
        let found = sweep(target, Duration::from_millis(300), 100)
            .await
            .unwrap();
        assert_eq!(found[0].name, None);
    }
}
