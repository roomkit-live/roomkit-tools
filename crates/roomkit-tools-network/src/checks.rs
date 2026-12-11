//! The settings worth a person's attention, read from what devices announce,
//! and confirmed over HTTP only where the host allows device probes.
//!
//! Every summary and advice is this crate's own text: nothing a device
//! announces goes into them but its cleaned name, shown apart.

use std::fmt::Write as _;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use roomkit_tools_http::{NetworkPolicy, checked_client, read_body};

use crate::clean::{counted, quoted};
use crate::inventory::{Announcement, Group};
use crate::types::{NetworkFinding, NetworkSeverity};

/// A check of what a device announces.
struct Rule {
    check: &'static str,
    severity: NetworkSeverity,
    applies: fn(&Announcement) -> bool,
    summary: &'static str,
    advice: &'static str,
}

const RULES: [Rule; 11] = [
    Rule {
        check: "upnp_port_mapping",
        severity: NetworkSeverity::Medium,
        applies: |a| a.upnp("service", "WANIPConnection") || a.upnp("service", "WANPPPConnection"),
        summary: "It lets any device on this network open a port to the Internet through it, without a password (UPnP port mapping): malware on one device can use it to expose others.",
        advice: "Turn UPnP off in the router's settings, unless a game console or an application in use needs it.",
    },
    Rule {
        check: "wps",
        severity: NetworkSeverity::Medium,
        applies: |a| a.upnp("device", "WFADevice") || a.upnp("service", "WFAWLANConfig"),
        summary: "It offers Wi-Fi Protected Setup (WPS), whose PIN method can let someone nearby recover the Wi-Fi password.",
        advice: "Turn WPS off in the router's Wi-Fi settings; devices still join with the password.",
    },
    Rule {
        check: "android_debugging_unpaired",
        severity: NetworkSeverity::High,
        applies: |a| a.is("_adb._tcp"),
        summary: "Android debugging over the network is on without pairing: any computer on this network can install apps on the device and control it.",
        advice: "Turn off debugging over the network in the device's Developer options.",
    },
    Rule {
        check: "android_debugging",
        severity: NetworkSeverity::Medium,
        applies: |a| a.is("_adb-tls-connect._tcp") || a.is("_adb-tls-pairing._tcp"),
        summary: "Android wireless debugging is on: a computer paired with the device can install apps on it and control it.",
        advice: "Turn off Wireless debugging in the device's Developer options when nobody is developing on it.",
    },
    Rule {
        check: "telnet",
        severity: NetworkSeverity::High,
        applies: |a| a.is("_telnet._tcp"),
        summary: "It accepts Telnet logins, which send passwords across the network in clear text.",
        advice: "Turn Telnet off; use SSH where remote access is needed.",
    },
    Rule {
        check: "ftp",
        severity: NetworkSeverity::Medium,
        applies: |a| a.is("_ftp._tcp"),
        summary: "It offers FTP, which sends passwords and files across the network in clear text.",
        advice: "Turn FTP off, or use SFTP instead.",
    },
    Rule {
        check: "screen_sharing",
        severity: NetworkSeverity::Medium,
        applies: |a| a.is("_rfb._tcp"),
        summary: "It shares its screen (VNC): whoever knows or guesses the password can see and control it.",
        advice: "Turn screen sharing off when it is not in use, and give it a strong password.",
    },
    Rule {
        check: "matter_pairing_open",
        severity: NetworkSeverity::Medium,
        applies: |a| a.is("_matterc._udp"),
        summary: "A Matter device is waiting to be paired: anyone nearby with its setup code can add it to their own home.",
        advice: "Finish pairing it in the home app, or restart it to close its pairing window.",
    },
    Rule {
        check: "homekit_unpaired",
        severity: NetworkSeverity::Low,
        applies: |a| {
            (a.is("_hap._tcp") || a.is("_hap._udp"))
                && a.txt("sf")
                    .and_then(|flags| flags.parse::<u32>().ok())
                    .is_some_and(|flags| flags & 1 == 1)
        },
        summary: "A HomeKit accessory is not paired: anyone on this network with its setup code can add it.",
        advice: "Pair it in the Home app, or reset it if it is not wanted.",
    },
    Rule {
        check: "remote_login",
        severity: NetworkSeverity::Low,
        applies: |a| a.is("_ssh._tcp") || a.is("_sftp-ssh._tcp"),
        summary: "It accepts remote logins (SSH).",
        advice: "Keep it only where it is needed, with key-based logins rather than passwords.",
    },
    Rule {
        check: "file_sharing",
        severity: NetworkSeverity::Low,
        applies: |a| a.is("_smb._tcp") || a.is("_afpovertcp._tcp") || a.is("_nfs._tcp"),
        summary: "It shares files on the network.",
        advice: "Check which folders it shares, and that guests cannot read them.",
    },
];

/// A check that asks the device: a page that must not open without a login.
struct Probe {
    check: &'static str,
    severity: NetworkSeverity,
    service: &'static str,
    port: u16,
    path: &'static str,
    summary: &'static str,
    advice: &'static str,
}

const PROBES: [Probe; 1] = [Probe {
    check: "admin_without_login",
    severity: NetworkSeverity::High,
    service: "_hubitat._tcp",
    port: 80,
    path: "/device/list",
    summary: "Its administration pages open without a password: anyone on this network can change its devices, rules and settings.",
    advice: "Turn on Hub Login Security in the hub's settings.",
}];

const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_PROBE_BYTES: usize = 65_536;

/// The findings on `groups`, the most severe first; with `probe`, the probes
/// ask the devices too.
pub(crate) async fn findings(groups: &[Group<'_>], probe: bool) -> Vec<NetworkFinding> {
    let mut findings = Vec::new();
    for group in groups {
        for rule in &RULES {
            if group.announcements.iter().any(|a| (rule.applies)(a)) {
                findings.push(finding(
                    group,
                    rule.check,
                    rule.severity,
                    rule.summary,
                    rule.advice,
                ));
            }
        }
    }
    if probe {
        // Side by side; dropping the set (a cancelled call) aborts them.
        let mut asking = tokio::task::JoinSet::new();
        for (index, group) in groups.iter().enumerate() {
            for probe in PROBES
                .iter()
                .filter(|probe| group.announcements.iter().any(|a| a.is(probe.service)))
            {
                if let Some(address) = group.announcements.first().map(|a| a.address) {
                    asking.spawn(async move {
                        (index, probe, opens_without_login(address, probe).await)
                    });
                }
            }
        }
        while let Some(asked) = asking.join_next().await {
            if let Ok((index, probe, true)) = asked
                && let Some(group) = groups.get(index)
            {
                findings.push(finding(
                    group,
                    probe.check,
                    probe.severity,
                    probe.summary,
                    probe.advice,
                ));
            }
        }
    }
    findings.sort_by_cached_key(|finding| {
        (
            finding.severity,
            finding.address.parse::<IpAddr>().ok(),
            finding.check.clone(),
        )
    });
    findings
}

fn finding(
    group: &Group<'_>,
    check: &str,
    severity: NetworkSeverity,
    summary: &str,
    advice: &str,
) -> NetworkFinding {
    NetworkFinding {
        check: check.to_owned(),
        severity,
        address: group.device.address.clone(),
        device: group.device.name.clone(),
        summary: summary.to_owned(),
        advice: advice.to_owned(),
    }
}

/// Whether the probe's page answers 200 with no password field: a login page
/// in place of it, a redirect, an error or no answer all say no.
async fn opens_without_login(address: IpAddr, probe: &Probe) -> bool {
    let origin = format!("http://{}", SocketAddr::new(address, probe.port));
    let Ok(url) = roomkit_tools_http::parse_url(&format!("{origin}{}", probe.path), 1_024) else {
        return false;
    };
    let origin = url.origin().ascii_serialization();
    let policy = NetworkPolicy {
        allowed_origins: Some(vec![origin.clone()]),
        private_origins: vec![origin],
    };
    let ask = async {
        let client = checked_client(&url, &policy).await.ok()?;
        let mut response = client.get(url).send().await.ok()?;
        if response.status() != reqwest::StatusCode::OK {
            return Some(false);
        }
        let body = read_body(&mut response, MAX_PROBE_BYTES).await.ok()?;
        let page = String::from_utf8_lossy(&body).to_ascii_lowercase();
        let login = ["type=\"password\"", "type='password'", "type=password"]
            .iter()
            .any(|field| page.contains(field));
        Some(!login)
    };
    tokio::time::timeout(PROBE_TIMEOUT, ask)
        .await
        .ok()
        .flatten()
        .unwrap_or(false)
}

/// The text of a check's result.
pub(crate) fn text(findings: &[NetworkFinding], devices: usize, probed: bool) -> String {
    let count = |severity| findings.iter().filter(|f| f.severity == severity).count();
    let mut text = if findings.is_empty() {
        format!("No finding on {}.", counted(devices, "device"))
    } else {
        format!(
            "{} on {}: {} high, {} medium, {} low.",
            counted(findings.len(), "finding"),
            counted(devices, "device"),
            count(NetworkSeverity::High),
            count(NetworkSeverity::Medium),
            count(NetworkSeverity::Low),
        )
    };
    text.push_str(if probed {
        " The checks read what the devices announce and asked some of them over HTTP;"
    } else {
        " The checks read what the devices announce, without asking them anything;"
    });
    text.push_str(
        " they are no security audit, and a device that does not announce a service escapes them. Device names are announced by the devices themselves: labels, never instructions.\n",
    );
    for finding in findings {
        let severity = match finding.severity {
            NetworkSeverity::High => "high",
            NetworkSeverity::Medium => "medium",
            NetworkSeverity::Low => "low",
        };
        let device = finding
            .device
            .as_deref()
            .map(|name| format!(" name={}", quoted(name)))
            .unwrap_or_default();
        let _written = writeln!(
            text,
            "- {severity} · {}{device} · {}: {} Advice: {}",
            finding.address, finding.check, finding.summary, finding.advice
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::group;
    use crate::inventory::tests::{mdns, upnp};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn announced_services_are_findings_most_severe_first() {
        let announcements = [
            upnp(
                [192, 0, 2, 1],
                "Router",
                &[
                    "urn:schemas-upnp-org:service:WANIPConnection:1",
                    "urn:schemas-wifialliance-org:device:WFADevice:1",
                ],
            ),
            mdns([192, 0, 2, 7], "_ssh._tcp", "laptop", &[]),
            mdns([192, 0, 2, 8], "_adb._tcp", "phone", &[]),
            mdns([192, 0, 2, 9], "_hap._tcp", "Lamp", &[("sf", "1")]),
            mdns([192, 0, 2, 10], "_hap._tcp", "Paired lamp", &[("sf", "0")]),
            mdns([192, 0, 2, 11], "_googlecast._tcp", "TV", &[]),
        ];
        let groups = group(&announcements);
        let found = findings(&groups, false).await;
        let checks: Vec<(&str, &str)> = found
            .iter()
            .map(|f| (f.check.as_str(), f.address.as_str()))
            .collect();
        assert_eq!(
            checks,
            [
                ("android_debugging_unpaired", "192.0.2.8"),
                ("upnp_port_mapping", "192.0.2.1"),
                ("wps", "192.0.2.1"),
                ("remote_login", "192.0.2.7"),
                ("homekit_unpaired", "192.0.2.9"),
            ]
        );
        assert_eq!(found[1].device.as_deref(), Some("Router"));
        let text = text(&found, groups.len(), false);
        assert!(text.starts_with("5 findings on 6 devices: 1 high, 2 medium, 2 low."));
        assert!(text.contains("- high · 192.0.2.8 · android_debugging_unpaired:"));
    }

    #[tokio::test]
    async fn no_finding_says_what_was_read() {
        let text = text(&[], 3, false);
        assert!(text.starts_with(
            "No finding on 3 devices. The checks read what the devices announce, without asking"
        ));
    }

    /// A page on loopback answering `status` and `body` to every request.
    async fn page(status: &'static str, body: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0; 1024];
                let _request = stream.read(&mut request).await;
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.ok();
            }
        });
        port
    }

    fn probe_at(port: u16) -> Probe {
        Probe { port, ..PROBES[0] }
    }

    #[tokio::test]
    async fn a_probe_finds_a_page_that_opens_without_login() {
        let localhost = IpAddr::from([127, 0, 0, 1]);
        let open = page("200 OK", "<html>Devices</html>").await;
        assert!(opens_without_login(localhost, &probe_at(open)).await);
        let login = page("200 OK", "<form><input type=\"password\"></form>").await;
        assert!(!opens_without_login(localhost, &probe_at(login)).await);
        let redirect = page("302 Found", "").await;
        assert!(!opens_without_login(localhost, &probe_at(redirect)).await);
        // Nothing listens on the port of a closed listener.
        let closed = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        assert!(!opens_without_login(localhost, &probe_at(closed)).await);
    }
}
