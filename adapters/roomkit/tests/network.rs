//! The optional network adapters answer the tool's text, as Python's
//! `NetworkDevices` and `NetworkCheck`; arguments the tools do not take are
//! refused before the network is asked.
#![cfg(feature = "network")]
#![expect(clippy::unwrap_used, reason = "fixture errors must fail tests")]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use roomkit::model::Metadata;
use roomkit_ai::{Tool, ToolResult};
use roomkit_tools_core::Output;
use roomkit_tools_network::{
    NetworkBackend, NetworkCheckInput, NetworkCheckResult, NetworkCheckTool, NetworkDevicesInput,
    NetworkDevicesResult, NetworkDevicesTool, NetworkFuture,
};
use roomkit_tools_roomkit::{NetworkCheck, NetworkDevices};
use tokio_util::sync::CancellationToken;

/// A network that answers with no device and counts the sweeps it was asked for.
#[derive(Debug, Default)]
struct Quiet {
    sweeps: AtomicUsize,
}

impl NetworkBackend for Quiet {
    fn list_devices<'a>(
        &'a self,
        _arguments: NetworkDevicesInput,
        _cancel: &'a CancellationToken,
    ) -> NetworkFuture<'a, NetworkDevicesResult> {
        self.sweeps.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(Output::new(
                NetworkDevicesResult {
                    devices: Vec::new(),
                    omitted: 0,
                },
                "No device answered.",
            ))
        })
    }

    fn check<'a>(
        &'a self,
        _arguments: NetworkCheckInput,
        _cancel: &'a CancellationToken,
    ) -> NetworkFuture<'a, NetworkCheckResult> {
        self.sweeps.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(Output::new(
                NetworkCheckResult {
                    findings: Vec::new(),
                    devices: 0,
                    probed: false,
                },
                "No finding on 0 devices.",
            ))
        })
    }
}

fn arguments(value: serde_json::Value) -> Metadata {
    serde_json::from_value(value).unwrap()
}

#[tokio::test]
async fn each_tool_answers_its_text_and_another_name_is_unserved() {
    let network = Arc::new(Quiet::default());
    let devices = NetworkDevices::new(NetworkDevicesTool::new(network.clone()));
    assert_eq!(devices.definition().name, "network_devices");
    let served = devices
        .handler("network_devices".into(), arguments(serde_json::json!({})))
        .await;
    assert!(matches!(served, Ok(ToolResult::Text(ref text)) if text == "No device answered."));
    let check = NetworkCheck::new(NetworkCheckTool::new(network.clone()));
    assert_eq!(check.definition().name, "network_check");
    let served = check
        .handler("network_check".into(), arguments(serde_json::json!({})))
        .await;
    assert!(matches!(served, Ok(ToolResult::Text(ref text)) if text == "No finding on 0 devices."));
    let unserved = devices
        .handler("network_check".into(), arguments(serde_json::json!({})))
        .await;
    assert!(unserved.is_err());
    assert_eq!(network.sweeps.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn arguments_are_refused_before_the_network_is_asked() {
    let network = Arc::new(Quiet::default());
    let devices = NetworkDevices::new(NetworkDevicesTool::new(network.clone()));
    let subnet = arguments(serde_json::json!({"subnet": "192.0.2.0/24"}));
    assert!(
        devices
            .handler("network_devices".into(), subnet)
            .await
            .is_err()
    );
    let check = NetworkCheck::new(NetworkCheckTool::new(network.clone()));
    let probe = arguments(serde_json::json!({"probe": true}));
    assert!(check.handler("network_check".into(), probe).await.is_err());
    assert_eq!(network.sweeps.load(Ordering::SeqCst), 0);
}
