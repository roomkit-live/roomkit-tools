//! The backend through `OcrTool`, against a local stand-in for `llama-server`.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "test assertions and temporary fixtures"
)]
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use roomkit_tools_core::ToolError;
use roomkit_tools_ocr::{OcrInput, OcrLimits, OcrTool};
use roomkit_tools_ocr_llama::{LlamaOcr, LlamaOcrConfig};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
use tokio_util::sync::CancellationToken;

const MARKER: &str = "<__media_fixture__>";

/// What the model wrote for `tests/fixtures/ocr/page.png`, shortened.
const PAGE: &str = "<|det|>title [24, 104, 198, 193]<|/det|>Shipping report\n\
    <|det|>text [24, 231, 443, 323]<|/det|>Order 1042: 2 notebooks and 1 pencil.";

struct Request {
    path: String,
    head: String,
    body: Vec<u8>,
}

/// Answers `/props` and `/completion`; `None` leaves a completion running.
struct Server {
    endpoint: String,
    requests: Arc<Mutex<Vec<Request>>>,
    /// A message when a completion starts, another when its client leaves.
    events: mpsc::UnboundedReceiver<&'static str>,
}

async fn read(stream: &mut TcpStream) -> Request {
    let mut bytes = Vec::new();
    let end = loop {
        assert_ne!(stream.read_buf(&mut bytes).await.unwrap(), 0);
        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            break end + 4;
        }
    };
    let head = String::from_utf8(bytes[..end].to_vec()).unwrap();
    let length = head
        .to_lowercase()
        .lines()
        .find_map(|line| line.strip_prefix("content-length: ")?.parse().ok())
        .unwrap_or(0);
    while bytes.len() < end + length {
        assert_ne!(stream.read_buf(&mut bytes).await.unwrap(), 0);
    }
    Request {
        path: head.split(' ').nth(1).unwrap().into(),
        head,
        body: bytes[end..].to_vec(),
    }
}

async fn server(props: (u16, String), completion: Option<(u16, String)>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let (sender, events) = mpsc::unbounded_channel();
    let seen = Arc::clone(&requests);
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request = read(&mut stream).await;
            let answer = if request.path.ends_with("/props") {
                Some(&props)
            } else {
                sender.send("started").unwrap();
                completion.as_ref()
            };
            seen.lock().unwrap().push(request);
            let Some((status, body)) = answer else {
                // Zero bytes or a reset: the client closed the connection.
                let left = stream.read(&mut [0; 1]).await;
                assert!(matches!(left, Ok(0) | Err(_)));
                sender.send("left").unwrap();
                continue;
            };
            let head = format!(
                "HTTP/1.1 {status} Fixture\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            // A client refusing the answer's size leaves before its end.
            drop(stream.write_all(head.as_bytes()).await);
            drop(stream.write_all(body.as_bytes()).await);
        }
    });
    Server {
        endpoint,
        requests,
        events,
    }
}

fn props() -> (u16, String) {
    let props = json!({"media_marker": MARKER, "modalities": {"vision": true, "audio": false}});
    (200, props.to_string())
}

fn completion(content: &str, stop_type: &str, truncated: bool) -> (u16, String) {
    let body = json!({"content": content, "stop_type": stop_type, "truncated": truncated});
    (200, body.to_string())
}

/// A 3x2 image whose left column is transparent red, the rest opaque blue.
fn workspace() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    image::RgbaImage::from_fn(3, 2, |x, _| {
        image::Rgba(if x == 0 {
            [255, 0, 0, 0]
        } else {
            [0, 0, 255, 255]
        })
    })
    .save(root.path().join("page.png"))
    .unwrap();
    root
}

async fn tool(root: &tempfile::TempDir, backend: LlamaOcr) -> OcrTool {
    OcrTool::new(root.path(), Arc::new(backend)).await.unwrap()
}

/// The failure of one call to a server answering this.
async fn failure(props: (u16, String), completion: (u16, String)) -> ToolError {
    let root = workspace();
    let server = server(props, Some(completion)).await;
    let backend = LlamaOcr::new(LlamaOcrConfig::new(&server.endpoint)).unwrap();
    tool(&root, backend)
        .await
        .ocr(OcrInput::new("page.png"), &CancellationToken::new())
        .await
        .unwrap_err()
}

#[tokio::test]
async fn the_model_gets_the_oriented_image_and_its_exact_prompt() {
    let root = workspace();
    let server = server(props(), Some(completion(PAGE, "eos", false))).await;
    let backend = LlamaOcr::new(LlamaOcrConfig {
        model_name: "scanner".into(),
        max_tokens: 99,
        ..LlamaOcrConfig::new(format!("{}/llama/", server.endpoint))
    })
    .unwrap()
    .with_api_key("fixture-key")
    .unwrap();
    assert!(!format!("{backend:?}").contains("fixture-key"));
    let input = OcrInput {
        rotation_degrees: 90,
        ..OcrInput::new("page.png")
    };
    let output = tool(&root, backend)
        .await
        .ocr(input, &CancellationToken::new())
        .await
        .unwrap();

    assert_eq!(
        output.data.text,
        "Shipping report\nOrder 1042: 2 notebooks and 1 pencil."
    );
    assert!(!output.data.truncated);
    assert_eq!(output.data.backend.provider, "llama");
    assert_eq!(output.data.backend.model, "scanner");
    assert_eq!((output.data.width, output.data.height), (2, 3));
    let corner = output.data.blocks[0].polygon[2];
    assert!((corner.x - 198.0 / 999.0 * 2.0).abs() < 1e-5);
    assert!((corner.y - 193.0 / 999.0 * 3.0).abs() < 1e-5);

    let requests = server.requests.lock().unwrap();
    let paths: Vec<_> = requests.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(paths, ["/llama/props", "/llama/completion"]);
    for request in requests.iter() {
        assert!(
            request
                .head
                .contains("authorization: Bearer fixture-key\r\n")
        );
    }
    let body: Value = serde_json::from_slice(&requests[1].body).unwrap();
    assert_eq!(
        body["prompt"]["prompt_string"],
        format!("{MARKER}document parsing.")
    );
    assert_eq!(body["n_predict"], 99);
    assert_eq!(body["temperature"], 0);
    // Without the cells' tags, the server joins a table's numbers.
    assert_eq!(
        body["preserved_tokens"],
        json!(["<|det|>", "<|/det|>", "<tr>", "</tr>", "<td>", "</td>"])
    );
    let sent = STANDARD
        .decode(body["prompt"]["multimodal_data"][0].as_str().unwrap())
        .unwrap();
    let sent = image::load_from_memory(&sent).unwrap().into_rgb8();
    assert_eq!(sent.dimensions(), (2, 3));
    // Rotated clockwise, transparency on white.
    assert_eq!(sent.get_pixel(0, 0).0, [255, 255, 255]);
    assert_eq!(sent.get_pixel(1, 2).0, [0, 0, 255]);
}

#[tokio::test]
async fn an_unfinished_or_unreliable_transcription_is_no_result() {
    for unfinished in [
        completion(PAGE, "limit", false),
        completion(PAGE, "eos", true),
    ] {
        assert!(matches!(
            failure(props(), unfinished).await,
            ToolError::LimitExceeded(message) if message.contains("max_tokens")
        ));
    }
    for (content, stop_type, expected) in [
        (PAGE, "none", "malformed"),
        ("The image contains no text.", "eos", "without a position"),
        (&format!("{PAGE}\n").repeat(3), "eos", "repeated itself"),
    ] {
        assert!(matches!(
            failure(props(), completion(content, stop_type, false)).await,
            ToolError::UnsupportedResource(message) if message.contains(expected)
        ));
    }
}

#[tokio::test]
async fn a_server_that_cannot_serve_the_model_says_why() {
    let answer = || completion(PAGE, "eos", false);
    for (props, completion, expected) in [
        (
            (
                200,
                json!({"media_marker": MARKER, "modalities": {"vision": false}}).to_string(),
            ),
            answer(),
            "--mmproj",
        ),
        (
            (200, json!({"modalities": {"vision": true}}).to_string()),
            answer(),
            "newer version",
        ),
        ((503, String::new()), answer(), "still loading"),
        ((302, String::new()), answer(), "HTTP 302"),
        (props(), (400, String::new()), "HTTP 400"),
        (props(), (200, "{}".into()), "malformed"),
    ] {
        assert!(matches!(
            failure(props, completion).await,
            ToolError::UnsupportedResource(message) if message.contains(expected)
        ));
    }
    assert!(matches!(
        failure((401, String::new()), answer()).await,
        ToolError::AccessRefused(_)
    ));
    assert!(matches!(
        failure(props(), (200, " ".repeat(4 * 1024 * 1024 + 1))).await,
        ToolError::LimitExceeded(_)
    ));
    // Nothing listens on a port just released.
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", free.local_addr().unwrap());
    drop(free);
    let root = workspace();
    let backend = LlamaOcr::new(LlamaOcrConfig::new(endpoint)).unwrap();
    assert!(matches!(
        tool(&root, backend)
            .await
            .ocr(OcrInput::new("page.png"), &CancellationToken::new())
            .await,
        Err(ToolError::Io { .. })
    ));
}

#[tokio::test]
async fn cancellation_and_the_deadline_close_the_connection() {
    let root = workspace();
    let mut server = server(props(), None).await;
    let backend = LlamaOcr::new(LlamaOcrConfig::new(&server.endpoint)).unwrap();
    let tool = tool(&root, backend).await;

    let cancel = CancellationToken::new();
    let call = tokio::spawn({
        let (tool, cancel) = (tool.clone(), cancel.clone());
        async move { tool.ocr(OcrInput::new("page.png"), &cancel).await }
    });
    assert_eq!(server.events.recv().await, Some("started"));
    cancel.cancel();
    assert!(matches!(call.await.unwrap(), Err(ToolError::Cancelled)));
    let left = tokio::time::timeout(Duration::from_secs(10), server.events.recv()).await;
    assert_eq!(left.unwrap(), Some("left"));

    let hurried = tool
        .with_limits(OcrLimits {
            default_timeout_ms: 500,
            ..OcrLimits::default()
        })
        .unwrap();
    assert!(matches!(
        hurried
            .ocr(OcrInput::new("page.png"), &CancellationToken::new())
            .await,
        Err(ToolError::LimitExceeded(_))
    ));
    assert_eq!(server.events.recv().await, Some("started"));
    let left = tokio::time::timeout(Duration::from_secs(10), server.events.recv()).await;
    assert_eq!(left.unwrap(), Some("left"));
}

#[test]
fn invalid_host_configuration_is_refused_without_io() {
    let config = || LlamaOcrConfig::new("http://127.0.0.1:8080");
    for invalid in [
        LlamaOcrConfig::new("127.0.0.1:8080"),
        LlamaOcrConfig::new("file:///tmp"),
        LlamaOcrConfig::new("http://127.0.0.1:8080/?a=b"),
        LlamaOcrConfig::new("http://127.0.0.1:8080/#a"),
        LlamaOcrConfig {
            model_name: String::new(),
            ..config()
        },
        LlamaOcrConfig {
            max_tokens: 0,
            ..config()
        },
        LlamaOcrConfig {
            max_tokens: 32_769,
            ..config()
        },
    ] {
        assert!(matches!(
            LlamaOcr::new(invalid),
            Err(ToolError::InvalidInput(_))
        ));
    }
    for key in ["", " key", "key\n", "a\nb"] {
        assert!(matches!(
            LlamaOcr::new(config()).unwrap().with_api_key(key),
            Err(ToolError::InvalidInput(_))
        ));
    }
}
