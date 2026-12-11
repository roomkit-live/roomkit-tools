# roomkit-tools-network

The devices of the local network, and the settings among them that deserve
the person's attention, for an assistant that helps at home as well as on the
computer:

| Tool | What it does |
| --- | --- |
| `network_devices` | Lists the devices that announce themselves through multicast DNS (Bonjour, Avahi) and UPnP: names, models, manufacturers, addresses, services and identifiers that survive an address change |
| `network_check` | Reads the same announcements for settings worth a look, each with why it matters and what to change |

A typical exchange: "what is on my network?" (`network_devices`), "is there
anything I should fix?" (`network_check`), then the assistant walks the person
through turning off WPS on the router or the wireless debugging left on a phone.

## What `network_check` finds

| Check | Severity | Finding |
| --- | --- | --- |
| `android_debugging_unpaired` | high | Android debugging over the network without pairing (`_adb._tcp`) |
| `telnet` | high | Telnet logins, passwords in clear text |
| `admin_without_login` | high | An administration page that opens without a password; a device probe, below |
| `upnp_port_mapping` | medium | A UPnP gateway that lets any device open a port to the Internet |
| `wps` | medium | Wi-Fi Protected Setup |
| `android_debugging` | medium | Android wireless debugging |
| `ftp` | medium | FTP, passwords and files in clear text |
| `screen_sharing` | medium | Screen sharing (VNC) |
| `matter_pairing_open` | medium | A Matter device waiting to be paired |
| `homekit_unpaired` | low | A HomeKit accessory not paired |
| `remote_login` | low | Remote logins (SSH) |
| `file_sharing` | low | File sharing (SMB, AFP, NFS) |

The checks read what devices announce. They are no security audit: a device
that announces nothing escapes them, and nothing is scanned.

## What devices announce is data

Any device on the network chooses its own name, model and manufacturer, and a
name can be a sentence written for a model. Every such value is cleaned of
control and invisible characters (bidirectional controls, zero-width
characters, Unicode tags), its white space collapsed, cut to 64 characters,
and quoted with JSON's escapes in the text a model reads, which calls them
labels, never instructions. Service types and identifiers keep only letters,
digits and `-_.:@`, so they hold no sentence.

A UPnP device's description is read only from the address that answered, over
the repository's checked HTTP client (no redirect, no proxy, a bounded body),
by an XML reader that reads no DTD and resolves no entity but XML's own.

## The local network

`LocalNetwork` sweeps the host's network for each call, in IPv4, through the
interface of the default multicast route, and listens for `listen_ms` (3
seconds by default). Its multicast DNS socket joins the group on port 5353
beside the system's responder (mDNSResponder, Avahi, Windows), which shares
the port: it hears every answer a device sends the group. A second socket of
its own port asks the same questions, for the devices that answer such a
querier directly (RFC 6762's legacy unicast); where the system will not share
port 5353, those are all it hears. The questions about each service type are
asked twice, as a querier repeats them, and what the answers left out
(a service's port, a host's address) is asked for. The UPnP search goes out
from a port of its own, which devices answer directly. Devices that are off,
asleep or on another network do not answer.

Device probes are off by default. `with_probe_devices(true)` lets
`network_check` confirm a finding with a read-only HTTP request, today a
Hubitat hub's device list, which must ask for a login. Nothing logs in,
guesses a password or scans a port.

## Changes on the network

`events::NetworkEventSource` reports the devices that appear on the local
network, leave it and come back (`device_appeared`, `device_left`,
`device_returned`). It opens with a sweep, whose devices are the baseline,
then listens to what devices send the multicast DNS and SSDP groups and asks
nothing: an announcement from a new address or a goodbye asks for a sweep, a
device silent for the grace period is checked with one, and sweeps are at
least ten seconds apart. The host names the identifiers it already knows, so
that a device it has seen before returns rather than appears.

```rust,no_run
use futures_util::StreamExt;
use roomkit_tools_network::NetworkLimits;
use roomkit_tools_network::events::NetworkEventSource;

# async fn example() -> Result<(), roomkit_tools_core::ToolError> {
let known = vec!["cast:0123456789abcdef".to_owned()];
let mut events = NetworkEventSource::new(Some(known), None, NetworkLimits::default()).await?;
while let Some(event) = events.next().await {
    let event = event?;
    println!("{:?} {}", event.kind, event.device.address);
}
# Ok(())
# }
```

## The host decides

The crate offers the mechanism. The host decides whether these tools are
offered, on which network device probes are allowed, whether the inventory may
reach a remote model, and asks the system's permission: macOS asks the person
before an application reaches the local network (a bundled application
declares `NSLocalNetworkUsageDescription`), Windows' firewall may ask too.
Without it, a sweep fails or hears nothing.

```rust,no_run
use std::sync::Arc;
use roomkit_tools_network::{
    LocalNetwork, NetworkBackend, NetworkCheckInput, NetworkCheckTool, NetworkDevicesInput,
    NetworkDevicesTool,
};
use tokio_util::sync::CancellationToken;

# async fn example() -> Result<(), roomkit_tools_core::ToolError> {
let network: Arc<dyn NetworkBackend> = Arc::new(LocalNetwork::new().with_probe_devices(true));
let cancel = CancellationToken::new();
let devices = NetworkDevicesTool::new(Arc::clone(&network))
    .call(NetworkDevicesInput {}, &cancel)
    .await?;
println!("{}", devices.text);
let findings = NetworkCheckTool::new(network)
    .call(NetworkCheckInput {}, &cancel)
    .await?;
println!("{}", findings.text);
# Ok(())
# }
```

Hosts can implement `NetworkBackend` for another network, a remote site for
example; each action it does not implement reports an unsupported resource.
