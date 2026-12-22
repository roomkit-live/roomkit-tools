//! One user grant covers the monitor, pointer and keyboard. Only the desktop
//! can issue a replacement token or restore a previous grant.
use crate::{Error, Host, Result};
use futures_util::StreamExt;
use std::{collections::HashMap, io::Write, time::Duration};
use tokio::runtime::Handle;
use zbus::{
    Connection, Proxy,
    zvariant::{OwnedFd, OwnedObjectPath, OwnedValue, Value},
};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const ROOT: &str = "/org/freedesktop/portal/desktop";
const REMOTE: &str = "org.freedesktop.portal.RemoteDesktop";
const CAST: &str = "org.freedesktop.portal.ScreenCast";
const SESSION: &str = "org.freedesktop.portal.Session";
const REQUEST: &str = "org.freedesktop.portal.Request";
const UNAVAILABLE: Error = Error::SharingUnavailable;
const DENIED: Error = Error::AccessDenied;
const DEVICES: u32 = 1 | 2;
type Options<'a> = HashMap<&'a str, Value<'a>>;
type Properties = HashMap<String, OwnedValue>;

/// An open sharing session. Its calls wait for the desktop on the runtime that
/// opened it, so never use them from one of its tasks.
pub struct Portal {
    pub remote: Proxy<'static>,
    pub path: OwnedObjectPath,
    pub monitor: Monitor,
    pub(super) host: Host,
    pub(super) runtime: Handle,
    pub(super) pointer: super::pointer::Mapping,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Monitor {
    pub node: u32,
    pub size: (u32, u32),
    /// Top-left corner among all monitors, if the desktop reports it.
    pub position: Option<(i32, i32)>,
    explicit_logical_size: bool,
}

impl Monitor {
    #[cfg(test)]
    pub fn test(size: (u32, u32), position: Option<(i32, i32)>) -> Self {
        Self {
            node: 1,
            size,
            position,
            explicit_logical_size: false,
        }
    }

    fn selected(mut response: Properties) -> Option<Self> {
        let devices = u32::try_from(response.remove("devices")?).ok()?;
        if devices & DEVICES != DEVICES {
            return None;
        }
        let streams: Vec<(u32, Properties)> = response.remove("streams")?.try_into().ok()?;
        let [(node, mut info)] = streams.try_into().ok()?;
        let explicit_logical_size = info.contains_key("logical_size");
        let (w, h): (i32, i32) = info
            .remove("logical_size")
            .or_else(|| info.remove("size"))?
            .try_into()
            .ok()?;
        if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) || w * h > 34_000_000 {
            return None;
        }
        Some(Self {
            node,
            explicit_logical_size,
            position: info.remove("position").and_then(|p| p.try_into().ok()),
            size: (w as u32, h as u32),
        })
    }
}

pub fn saved_token(host: &Host) -> Option<String> {
    std::fs::read_to_string(host.grant.as_ref()?)
        .ok()
        .filter(|s| !s.is_empty() && s.len() <= 4096)
}

fn save_token(host: &Host, token: Option<String>) -> Option<()> {
    let path = host.grant.as_ref()?;
    let Some(token) = token else {
        let _ = std::fs::remove_file(path);
        return None;
    };
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent()?).ok()?;
    tmp.write_all(token.as_bytes()).ok()?;
    tmp.persist(path).ok()?;
    Some(())
}

async fn proxy(
    host: &Host,
    bus: &Connection,
    path: &str,
    interface: &'static str,
) -> Result<Proxy<'static>> {
    Proxy::new_owned(bus.clone(), PORTAL, path.to_owned(), interface)
        .await
        .map_err(host.logged(format_args!("portal · {interface}"), UNAVAILABLE))
}

// Subscribe before making the call. The portal can reply before the method
// returns, including on cancellation and automatic restoration.
async fn request(
    host: &Host,
    service: &Proxy<'_>,
    path: Option<&OwnedObjectPath>,
    method: &str,
    mut options: Options<'_>,
) -> Result<Properties> {
    let step = format!("portal · {method}");
    let unexpected = |cause| host.failed(&step, cause, UNAVAILABLE);
    let bus = service.connection();
    let sender = bus
        .unique_name()
        .ok_or_else(|| unexpected("no bus name"))?
        .trim_start_matches(':')
        .replace('.', "_");
    let token = format!("roomkit_{method}");
    let expected = format!("{ROOT}/request/{sender}/{token}");
    let request = proxy(host, bus, &expected, REQUEST).await?;
    let mut responses = request
        .receive_signal("Response")
        .await
        .map_err(host.logged(&step, UNAVAILABLE))?;
    options.insert("handle_token", Value::from(token));
    let handle: OwnedObjectPath = match path {
        None => service.call(method, &(options,)).await,
        Some(path) if method == "Start" => service.call(method, &(path, "", options)).await,
        Some(path) => service.call(method, &(path, options)).await,
    }
    .map_err(host.logged(&step, UNAVAILABLE))?;
    if handle.as_str() != expected {
        return Err(unexpected("unexpected request handle"));
    }
    let message = responses.next().await;
    let message = message.ok_or_else(|| unexpected("no response"))?;
    let (code, results): (u32, Properties) = message
        .body()
        .deserialize()
        .map_err(host.logged(&step, UNAVAILABLE))?;
    match code {
        0 => Ok(results),
        1 => Err(host.failed(&step, "cancelled in the system dialog", DENIED)),
        _ => Err(host.failed(&step, format_args!("response {code}"), DENIED)),
    }
}

impl Portal {
    pub async fn connect(
        host: &Host,
        token: Option<String>,
    ) -> Result<(Self, zbus::proxy::SignalStream<'static>)> {
        let bus = Connection::session()
            .await
            .map_err(host.logged("portal · session bus", UNAVAILABLE))?;
        let remote = proxy(host, &bus, ROOT, REMOTE).await?;
        let cast = proxy(host, &bus, ROOT, CAST).await?;
        let version: u32 = remote
            .get_property("version")
            .await
            .map_err(host.logged("portal · version", UNAVAILABLE))?;
        let options = Options::from([("session_handle_token", Value::from("roomkit"))]);
        let mut created = request(host, &remote, None, "CreateSession", options).await?;
        let path = created
            .remove("session_handle")
            .and_then(|handle| String::try_from(handle).ok())
            .and_then(|s| OwnedObjectPath::try_from(s).ok())
            .ok_or_else(|| {
                host.failed("portal · CreateSession", "no session handle", UNAVAILABLE)
            })?;
        let session = proxy(host, &bus, &path, SESSION).await?;
        let closed = session
            .receive_signal("Closed")
            .await
            .map_err(host.logged("portal · Closed", UNAVAILABLE))?;
        let mut devices = Options::from([("types", Value::from(DEVICES))]);
        if version >= 2 {
            devices.insert("persist_mode", Value::from(2u32));
            if let Some(token) = token {
                // Restore tokens are single use. A rejected restore should
                // return to Settings, not prompt on every subsequent launch.
                save_token(host, None);
                devices.insert("restore_token", Value::from(token));
            }
        }
        request(host, &remote, Some(&path), "SelectDevices", devices).await?;
        let monitor = Options::from([
            ("types", Value::from(1u32)),
            ("multiple", Value::from(false)),
        ]);
        request(host, &cast, Some(&path), "SelectSources", monitor).await?;
        let mut results = request(host, &remote, Some(&path), "Start", Options::new()).await?;
        let token = results
            .remove("restore_token")
            .and_then(|t| String::try_from(t).ok());
        let monitor = Monitor::selected(results)
            .ok_or_else(|| host.failed("portal · Start", "no usable monitor", DENIED))?;
        save_token(host, token);
        Ok((
            Self {
                remote,
                path,
                pointer: super::pointer::Mapping::new(
                    host.clone(),
                    monitor.size,
                    monitor.explicit_logical_size,
                ),
                monitor,
                host: host.clone(),
                runtime: Handle::current(),
            },
            closed,
        ))
    }

    pub fn open_video(&self) -> Result<std::os::fd::OwnedFd> {
        let Self { host, .. } = self;
        self.runtime.block_on(async {
            let cast = proxy(host, self.remote.connection(), ROOT, CAST).await?;
            let fd: OwnedFd = tokio::time::timeout(
                Duration::from_secs(3),
                cast.call("OpenPipeWireRemote", &(&self.path, Options::new())),
            )
            .await
            .map_err(host.logged("portal · OpenPipeWireRemote", UNAVAILABLE))?
            .map_err(host.logged("portal · OpenPipeWireRemote", UNAVAILABLE))?;
            Ok(fd.into())
        })
    }

    #[cfg(feature = "fixture")]
    pub async fn close(&self) -> Result<()> {
        let session = proxy(&self.host, self.remote.connection(), &self.path, SESSION).await?;
        let closed = session.call::<_, _, ()>("Close", &()).await;
        closed.map_err(self.host.logged("portal · Close", UNAVAILABLE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(devices: u32, size: (i32, i32), count: usize) -> Properties {
        let streams: Vec<_> = (0..count)
            .map(|i| (i as u32 + 1, Options::from([("size", Value::from(size))])))
            .collect();
        Properties::from([
            ("devices".into(), OwnedValue::from(devices)),
            (
                "streams".into(),
                OwnedValue::try_from(Value::from(streams)).unwrap(),
            ),
        ])
    }

    #[test]
    fn only_a_single_bounded_monitor_with_both_devices_is_ready() {
        assert_eq!(
            Monitor::selected(grant(3, (1920, 1080), 1)),
            Some(Monitor {
                node: 1,
                explicit_logical_size: false,
                position: None,
                size: (1920, 1080)
            })
        );
        for bad in [
            grant(1, (100, 100), 1),
            grant(2, (100, 100), 1),
            grant(3, (100, 100), 2),
            grant(3, (0, 10), 1),
            grant(3, (16000, 16000), 1),
        ] {
            assert!(Monitor::selected(bad).is_none());
        }
    }
}
