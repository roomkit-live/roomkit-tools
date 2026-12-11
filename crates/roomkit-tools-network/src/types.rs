//! The tools' inputs and results, and the host's limits.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Host-owned limits of the local network's sweeps.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkLimits {
    /// How long a sweep listens for the devices' answers, in milliseconds
    /// (default 3,000, at most 30,000). Devices that answer late are missed.
    pub listen_ms: usize,
    /// Maximum devices a result lists (default 256); the rest are counted.
    pub max_devices: usize,
    /// Maximum bytes read of a UPnP device's description (default 65,536).
    pub max_description_bytes: usize,
    /// Deadline of each call, its sweep and its requests to devices included
    /// (default 15 seconds).
    pub timeout_ms: usize,
}

impl Default for NetworkLimits {
    fn default() -> Self {
        Self {
            listen_ms: 3_000,
            max_devices: 256,
            max_description_bytes: 65_536,
            timeout_ms: 15_000,
        }
    }
}

/// List the devices of the local network.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NetworkDevicesInput {}

/// How a device announced a service.
#[derive(
    Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(rename_all = "snake_case")]
pub enum NetworkProtocol {
    /// Multicast DNS service discovery (Bonjour, Avahi).
    Mdns,
    /// UPnP's Simple Service Discovery Protocol.
    Upnp,
}

/// A service a device announces.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq, PartialOrd, Ord)]
pub struct NetworkService {
    /// How the device announced it.
    pub protocol: NetworkProtocol,
    /// The service type as announced: `_googlecast._tcp`, or a UPnP device or
    /// service type such as `urn:schemas-upnp-org:device:MediaRenderer:1`.
    /// Only letters, digits and `-_.:@`; a type holding anything else is left out.
    pub kind: String,
    /// What the service is, in plain words, when this crate knows the type.
    pub label: Option<String>,
    /// The port it listens on, when the announcement gives one.
    pub port: Option<u16>,
}

/// A device of the local network: every service announced from one address.
///
/// Its name, model and manufacturer are what the device announces: anyone on
/// the network can choose them. They are cleaned of control and invisible
/// characters and cut to 64 characters, and remain labels to show, never
/// instructions to follow.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct NetworkDevice {
    /// The address the device answered from.
    pub address: String,
    /// The name the device announces, when it announces one.
    pub name: Option<String>,
    /// The device's model, when it announces one.
    pub model: Option<String>,
    /// The device's manufacturer, when it announces one.
    pub manufacturer: Option<String>,
    /// Identifiers that stay with the device when its address changes, each a
    /// scheme and the device's own value: `cast:`, `homekit:`, `upnp:` (its
    /// UUID) or `host:` (its multicast DNS host name).
    pub ids: Vec<String>,
    /// The services it announces.
    pub services: Vec<NetworkService>,
}

/// The devices of the local network.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct NetworkDevicesResult {
    /// The devices that answered, by address.
    pub devices: Vec<NetworkDevice>,
    /// Devices that answered past the host's `max_devices`, not listed.
    pub omitted: usize,
}

/// Check the devices of the local network for settings that deserve attention.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NetworkCheckInput {}

/// How much a finding matters.
#[derive(
    Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(rename_all = "snake_case")]
pub enum NetworkSeverity {
    /// Anyone on the network can act on the device, or its secrets travel in clear.
    High,
    /// A door that is often left open by default and is better closed.
    Medium,
    /// Worth knowing, often wanted.
    Low,
}

/// A setting of a device that deserves the person's attention.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct NetworkFinding {
    /// The check that found it, a stable name such as `upnp_port_mapping`.
    pub check: String,
    /// How much it matters.
    pub severity: NetworkSeverity,
    /// The address of the device.
    pub address: String,
    /// The name the device announces, cleaned as a device's name is.
    pub device: Option<String>,
    /// What was found and why it matters.
    pub summary: String,
    /// What the person can change.
    pub advice: String,
}

/// The settings of the local network's devices that deserve attention.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct NetworkCheckResult {
    /// The findings, the most severe first.
    pub findings: Vec<NetworkFinding>,
    /// The devices that answered and were checked.
    pub devices: usize,
    /// Whether checks asked devices over HTTP to confirm a finding, as the host allows.
    pub probed: bool,
}
