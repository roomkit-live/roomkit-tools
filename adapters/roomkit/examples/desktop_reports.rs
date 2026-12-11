//! A conversation that uses the most recent typing report when asked.
//! Run with --live on macOS to replace the four fixture observations.
use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use futures_util::stream;
use roomkit::model::{ChannelId, ChannelType, EventType, InboundMessage, RoomId, TextContent};
use roomkit::sources::{AttachSourceOptions, SourceDelivery, SourceProvider, SourceRouting};
use roomkit::testing::{RecordingTransport, RecordingTransportOptions};
use roomkit::{
    AttachChannelOptions, CreateRoomOptions, ProcessInboundOptions, RoomKit, RoomKitOptions,
};
use roomkit_ai::speaking::{SpeakMode, SpeakingFuture};
use roomkit_ai::{
    AiChannel, AiChannelOptions, AiContext, AiProvider, AiResponse, ProviderError, SpeakDecision,
    SpeakPolicy, SpeakTurn,
};
use roomkit_tools_desktop::events::{
    DesktopContextEvent, DesktopContextKind, DesktopContextSource,
};
use roomkit_tools_roomkit::reported_events;
use tokio::sync::Notify;

const TERMINAL: &str = "com.googlecode.iterm2";
const BROWSER: &str = "com.google.Chrome";

fn computer(live: bool) -> Arc<dyn SourceProvider> {
    if live {
        return reported_events(
            "computer",
            || async {
                DesktopContextSource::with_browser_keyboard_activity(
                    vec![TERMINAL.into(), BROWSER.into()],
                    vec!["google.com".into(), "www.google.com".into()],
                    Some(true),
                )
            },
            None,
        );
    }
    reported_events(
        "computer",
        || async {
            use DesktopContextKind::{ForegroundChanged, KeyboardActivity};
            let event = |kind, app: &str, domain: Option<&str>| {
                Ok(DesktopContextEvent {
                    kind,
                    application: Some(app.into()),
                    domain: domain.map(str::to_owned),
                })
            };
            Ok(stream::iter([
                event(ForegroundChanged, TERMINAL, None),
                event(ForegroundChanged, BROWSER, Some("www.google.com")),
                event(KeyboardActivity, BROWSER, Some("www.google.com")),
                event(ForegroundChanged, TERMINAL, None),
            ]))
        },
        None,
    )
}

// The host decides when to ask the demo question and lets each report into
// the agent's history without generating a reply to it.
#[derive(Default)]
struct Listen {
    typed_in_browser: AtomicBool,
    back_in_terminal: Notify,
}

impl SpeakPolicy for Listen {
    fn decide<'a>(&'a self, turn: &'a SpeakTurn) -> SpeakingFuture<'a, SpeakDecision> {
        Box::pin(async move {
            let event = turn.event.snapshot();
            if event.r#type != EventType::Report {
                return Ok(SpeakMode::Speak.into());
            }
            let observation = &event.metadata["observation"];
            if observation["kind"] == "keyboard_activity" && observation["application"] == BROWSER {
                self.typed_in_browser.store(true, Ordering::Relaxed);
            }
            if observation["kind"] == "foreground_changed"
                && observation["application"] == TERMINAL
                && self.typed_in_browser.load(Ordering::Relaxed)
            {
                self.back_in_terminal.notify_one();
            }
            Ok(SpeakMode::Silent.into())
        })
    }
}

// An offline stand-in for a model. Its only input is the transcript RoomKit
// sends it. A missing keyboard report makes generation fail.
#[derive(Clone, Default)]
struct Reader(Arc<AtomicUsize>);

impl AiProvider for Reader {
    fn model_name(&self) -> &'static str {
        "local-report-reader"
    }

    fn generate(
        &self,
        context: &AiContext,
    ) -> impl Future<Output = Result<AiResponse, ProviderError>> + Send {
        self.0.fetch_add(1, Ordering::Relaxed);
        for message in context.messages.iter().rev() {
            let text = message.text();
            for (start, tag) in text.rmatch_indices("<reported_event>\n") {
                let block = &text[start + tag.len()..];
                let Some((body, _)) = block.split_once("\n</reported_event>") else {
                    continue;
                };
                let Ok(event) = serde_json::from_str::<DesktopContextEvent>(body) else {
                    continue;
                };
                if event.kind == DesktopContextKind::KeyboardActivity
                    && let Some(app) = event.application
                {
                    return std::future::ready(Ok(AiResponse::new(match event.domain {
                        Some(domain) => format!("You were typing in {app} on {domain}."),
                        None => format!("You were typing in {app}."),
                    })));
                }
            }
        }
        std::future::ready(Err(ProviderError::from(
            "no typing report in the model request".to_owned(),
        )))
    }
}

async fn conversation(kit: &RoomKit, live: bool) -> Result<String, Box<dyn Error>> {
    let room = RoomId::new("work")?;
    let chat = ChannelId::new("chat")?;
    let agent = ChannelId::new("assistant")?;
    let listen = Arc::new(Listen::default());
    let reader = Reader::default();
    kit.register_channel(RecordingTransport::new(
        chat.clone(),
        ChannelType::WEBSOCKET,
        RecordingTransportOptions::default(),
    ))?;
    kit.register_channel(AiChannel::new(
        agent.clone(),
        reader.clone(),
        AiChannelOptions {
            speak_policy: Some(listen.clone()),
            ..Default::default()
        },
    )?)?;
    kit.create_room(CreateRoomOptions {
        room_id: Some(room.clone()),
        ..Default::default()
    })
    .await?;
    for channel in [&chat, &agent] {
        kit.attach_channel(&room, channel, AttachChannelOptions::default())
            .await?;
    }
    let source = computer(live);
    let mut delivery = SourceDelivery::new(room.clone());
    delivery.addressed_to = Some(vec![agent]);
    kit.attach_source(
        ChannelId::new("computer")?,
        source,
        AttachSourceOptions {
            delivery: Some(SourceRouting::Fixed(delivery)),
            auto_restart: false,
            ..Default::default()
        },
    )
    .await?;
    if live {
        println!(
            "Type on google.com or www.google.com in Chrome, then bring iTerm2 back to the front."
        );
    }
    tokio::time::timeout(
        Duration::from_secs(if live { 120 } else { 5 }),
        listen.back_in_terminal.notified(),
    )
    .await?;
    assert_eq!(
        reader.0.load(Ordering::Relaxed),
        0,
        "the model was called before the question"
    );
    let question = "Where was I typing?";
    println!("{question}");
    let result = kit
        .process_inbound(
            InboundMessage::new(chat, "person", TextContent::new(question)),
            ProcessInboundOptions {
                room_id: Some(room),
                ..Default::default()
            },
        )
        .await?;
    let response = result
        .response_events
        .first()
        .ok_or("no answer to the question")?;
    let roomkit::model::EventContent::Text(text) = &response.content else {
        return Err("expected a text answer".into());
    };
    assert_eq!(reader.0.load(Ordering::Relaxed), 1);
    Ok(text.body.clone())
}

async fn run(live: bool) -> Result<String, Box<dyn Error>> {
    if live && !cfg!(target_os = "macos") {
        return Err("live desktop context requires macOS".into());
    }
    let kit = RoomKit::new(RoomKitOptions::default());
    let result = conversation(&kit, live).await;
    kit.close().await?;
    result
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let live = match args.as_slice() {
        [] => false,
        [flag] if flag == "--live" => true,
        _ => return Err("usage: desktop_reports [--live]".into()),
    };
    println!("{}", run(live).await?);
    Ok(())
}

#[tokio::test]
async fn the_next_user_turn_recalls_the_browser_after_returning_to_the_terminal()
-> Result<(), Box<dyn Error>> {
    assert_eq!(
        run(false).await?,
        "You were typing in com.google.Chrome on www.google.com."
    );
    Ok(())
}
