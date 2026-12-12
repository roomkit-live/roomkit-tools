//! Source lifecycle, filtering and file observations in a real RoomKit room.
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream;
use roomkit::model::{
    ChannelId, ChannelType, EventReport, EventType, InboundMessage, RoomId, TextContent,
};
use roomkit::sources::{
    AttachSourceOptions, SourceDelivery, SourceProvider, SourceRouting, SourceStatus,
};
use roomkit::testing::{RecordingTransport, RecordingTransportOptions};
use roomkit::{
    AttachChannelOptions, ConversationStore, CreateRoomOptions, RoomKit, RoomKitOptions,
};
use roomkit_tools_fs::events::FolderEventSource;
use roomkit_tools_roomkit::reported_events;
use serde_json::{Value, json};
use tokio::sync::Notify;

struct Conversation {
    kit: RoomKit,
    room: RoomId,
}

impl Conversation {
    async fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let kit = RoomKit::new(RoomKitOptions::default());
        let chat = ChannelId::new("chat")?;
        let room = RoomId::new("work")?;
        kit.register_channel(RecordingTransport::new(
            chat.clone(),
            ChannelType::WEBSOCKET,
            RecordingTransportOptions::default(),
        ))?;
        kit.create_room(CreateRoomOptions {
            room_id: Some(room.clone()),
            ..Default::default()
        })
        .await?;
        kit.attach_channel(&room, &chat, AttachChannelOptions::default())
            .await?;
        Ok(Self { kit, room })
    }

    async fn attach(
        &self,
        source: Arc<dyn SourceProvider>,
    ) -> Result<ChannelId, Box<dyn std::error::Error>> {
        let id = ChannelId::new(source.name())?;
        let mut delivery = SourceDelivery::new(self.room.clone());
        delivery.silent = true;
        self.kit
            .attach_source(
                id.clone(),
                source,
                AttachSourceOptions {
                    delivery: Some(SourceRouting::Fixed(delivery)),
                    auto_restart: false,
                    ..Default::default()
                },
            )
            .await?;
        Ok(id)
    }

    async fn reports(
        &self,
        count: usize,
    ) -> Result<Vec<roomkit::model::RoomEvent>, Box<dyn std::error::Error>> {
        Ok(tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let history = self
                    .kit
                    .store()
                    .list_events(&self.room, roomkit::store::ListEventsOptions::default())
                    .await?;
                let reports: Vec<_> = history
                    .into_iter()
                    .filter(|e| e.r#type == EventType::Report)
                    .collect();
                if reports.len() >= count {
                    return Ok::<_, roomkit::StoreError>(reports);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await??)
    }
}

#[tokio::test]
async fn a_file_report_carries_its_metadata_and_detach_releases_the_stream()
-> Result<(), Box<dyn std::error::Error>> {
    let room = Conversation::new().await?;
    let directory = tempfile::tempdir()?;
    let path = directory.path().to_owned();
    let ready = Arc::new(Notify::new());
    let opened = ready.clone();
    let source = reported_events(
        "files",
        move || {
            let path = path.clone();
            let ready = opened.clone();
            async move {
                let stream = FolderEventSource::new(path, None, Some(50)).await?;
                ready.notify_one();
                Ok(stream)
            }
        },
        None,
    );
    let id = room.attach(source.clone()).await?;
    tokio::time::timeout(Duration::from_secs(5), ready.notified()).await?;
    std::fs::write(directory.path().join("café.txt"), "private")?;
    let reports = room.reports(1).await?;
    assert_eq!(reports.len(), 1);
    let report = &reports[0];
    assert_eq!(report.metadata["report"]["source"], "files");
    assert_eq!(report.metadata["report"]["kind"], "file_created");
    assert_eq!(
        report.metadata["observation"],
        json!({"kind":"file_created","name":"café.txt","size_bytes":7})
    );
    assert_eq!(
        report.content,
        TextContent::new(r#"{"kind": "file_created", "name": "caf\u00e9.txt", "size_bytes": 7}"#)
            .into()
    );
    let health = source.healthcheck().await?;
    assert_eq!(health.status, SourceStatus::Connected);
    assert!(health.connected_at.is_some() && health.last_message_at.is_some());
    assert_eq!(health.messages_received, 1);
    room.kit.detach_source(&id).await?;
    assert_eq!(source.status(), SourceStatus::Stopped);
    let id = room.attach(source).await?;
    tokio::time::timeout(Duration::from_secs(5), ready.notified()).await?;
    std::fs::write(directory.path().join("second.txt"), "")?;
    assert_eq!(
        room.reports(2).await?[1].metadata["observation"]["name"],
        "second.txt"
    );
    room.kit.detach_source(&id).await?;
    room.kit.close().await?;
    Ok(())
}

#[tokio::test]
async fn schedule_preserves_the_due_instant_in_the_room() -> Result<(), Box<dyn std::error::Error>>
{
    use roomkit_tools_schedule::{ScheduleEvent, ScheduleEventKind};

    let room = Conversation::new().await?;
    let source = reported_events(
        "weekday",
        || async {
            Ok(stream::iter([Ok(ScheduleEvent {
                kind: ScheduleEventKind::ScheduleDue,
                scheduled_at: "2026-03-09T12:00:00Z".into(),
            })]))
        },
        None,
    );
    room.attach(source).await?;
    let reports = room.reports(1).await?;
    assert_eq!(reports[0].metadata["report"]["kind"], "schedule_due");
    assert_eq!(
        reports[0].metadata["observation"]["scheduled_at"],
        "2026-03-09T12:00:00Z"
    );
    room.kit.close().await?;
    Ok(())
}

#[cfg(feature = "network")]
#[tokio::test]
async fn a_network_change_is_reported_with_its_device() -> Result<(), Box<dyn std::error::Error>> {
    use roomkit_tools_network::NetworkDevice;
    use roomkit_tools_network::events::{NetworkEvent, NetworkEventKind};
    let room = Conversation::new().await?;
    let device = NetworkDevice {
        address: "192.0.2.20".into(),
        name: Some("Living room TV".into()),
        model: None,
        manufacturer: None,
        ids: vec!["cast:0123".into()],
        services: Vec::new(),
    };
    let source = reported_events(
        "network",
        move || {
            let device = device.clone();
            async move {
                Ok(stream::iter([Ok(NetworkEvent {
                    kind: NetworkEventKind::DeviceReturned,
                    device,
                })]))
            }
        },
        None,
    );
    room.attach(source).await?;
    let reports = room.reports(1).await?;
    assert_eq!(reports[0].metadata["report"]["kind"], "device_returned");
    assert_eq!(
        reports[0].metadata["observation"]["device"]["name"],
        "Living room TV"
    );
    room.kit.close().await?;
    Ok(())
}

#[tokio::test]
async fn the_host_filters_and_redacts_before_room_history() -> Result<(), Box<dyn std::error::Error>>
{
    let room = Conversation::new().await?;
    let source = reported_events(
        "computer",
        || async {
            Ok(stream::iter([
                Ok(json!({"kind":"keyboard_activity","domain":"private.invalid"})),
                Ok(json!({"kind":"domain_changed","domain":"other.invalid"})),
            ]))
        },
        Some(Arc::new(|event: Value| {
            Box::pin(async move {
                if event["kind"] == "keyboard_activity" {
                    return Ok(None);
                }
                let mut message = InboundMessage::new(
                    ChannelId::new("computer").map_err(|e| e.to_string())?,
                    "computer",
                    TextContent::new("Approved site changed."),
                );
                let mut report = EventReport::new("computer");
                report.kind = "site_changed".into();
                message.report = Some(report);
                Ok(Some(message))
            })
        })),
    );
    room.attach(source.clone()).await?;
    let reports = room.reports(1).await?;
    assert_eq!(reports.len(), 1);
    assert_eq!(
        reports[0].content,
        TextContent::new("Approved site changed.").into()
    );
    assert_eq!(reports[0].metadata["report"]["kind"], "site_changed");
    assert!(reports[0].metadata.get("observation").is_none());
    assert!(!serde_json::to_string(&reports)?.contains(".invalid"));
    assert_eq!(source.healthcheck().await?.messages_received, 1);
    room.kit.close().await?;
    Ok(())
}

#[tokio::test]
async fn detaching_drops_a_pending_mapping_without_delivering()
-> Result<(), Box<dyn std::error::Error>> {
    use std::future::pending;
    use tokio_util::sync::CancellationToken;
    let room = Conversation::new().await?;
    let entered = Arc::new(Notify::new());
    let dropped = CancellationToken::new();
    let (mapping, cleanup) = (entered.clone(), dropped.clone());
    let source = reported_events(
        "stoppable",
        || async { Ok(stream::iter([Ok(json!({"kind": "keyboard_activity"}))])) },
        Some(Arc::new(move |_| {
            let cleanup = cleanup.clone();
            let mapping = mapping.clone();
            Box::pin(async move {
                let _drop = cleanup.drop_guard();
                mapping.notify_one();
                pending().await
            })
        })),
    );
    let id = room.attach(source.clone()).await?;
    tokio::time::timeout(Duration::from_secs(5), entered.notified()).await?;
    room.kit.detach_source(&id).await?;
    assert!(dropped.is_cancelled());
    assert_eq!(source.healthcheck().await?.messages_received, 0);
    assert_eq!(room.reports(0).await?.len(), 0);
    room.kit.close().await?;
    Ok(())
}

#[tokio::test]
async fn plain_inbound_messages_cannot_turn_a_report_into_user_input()
-> Result<(), Box<dyn std::error::Error>> {
    let room = Conversation::new().await?;
    let source = reported_events(
        "misconfigured",
        || async { Ok(stream::iter([Ok(json!({"kind": "file_created"}))])) },
        Some(Arc::new(|_| {
            Box::pin(async {
                let id = ChannelId::new("files").map_err(|e| e.to_string())?;
                Ok(Some(InboundMessage::new(
                    id,
                    "files",
                    TextContent::new("hello"),
                )))
            })
        })),
    );
    room.attach(source.clone()).await?;
    tokio::time::timeout(Duration::from_secs(5), async {
        while source.status() != SourceStatus::Error {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    let health = source.healthcheck().await?;
    assert_eq!(health.messages_received, 0);
    assert!(
        health
            .error
            .is_some_and(|error| error.contains("with a report"))
    );
    assert_eq!(room.reports(0).await?.len(), 0);
    room.kit.close().await?;
    Ok(())
}
