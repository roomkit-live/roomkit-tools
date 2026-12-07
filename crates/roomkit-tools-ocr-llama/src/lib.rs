//! OCR by a vision model the host serves with llama.cpp's `llama-server`.
//! Nothing is downloaded or started: the host runs the server and names it.
//!
//! The server takes the prompt as it is, whatever its chat template, and the
//! transcription is parsed as data. A transcription that did not finish, has
//! text with no position or repeats itself is an error, not a partial result.

#![forbid(unsafe_code)]

mod unlimited;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{
    ExtendedColorType, ImageEncoder as _,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use reqwest::{
    RequestBuilder, Url,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue},
};
use roomkit_tools_core::ToolError;
use roomkit_tools_http::{NetworkPolicy, checked_client, io_error, parse_url, read_body};
use roomkit_tools_ocr::{DecodedImage, OcrBackend, OcrFuture, OcrIdentity};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio_util::sync::CancellationToken;

/// Bytes accepted from one response, far above a page's transcription.
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// The server and the model it runs, Python's
/// `LlamaOcr(endpoint, *, model_name, max_tokens, api_key)`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LlamaOcrConfig {
    /// Base URL of a `llama-server` running Unlimited-OCR with its projector,
    /// for example `http://127.0.0.1:8080`. The only origin contacted, private
    /// or not; images are sent to it.
    pub endpoint: String,
    /// Host label reported with each result. Default: `unlimited-ocr`.
    #[serde(default = "default_model_name")]
    pub model_name: String,
    /// Tokens one transcription may take, 1..=32768; a longer one fails.
    /// Default: 8192.
    #[serde(default = "default_max_tokens")]
    pub max_tokens: usize,
}

impl LlamaOcrConfig {
    /// The server at `endpoint`, with the default label and token limit.
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            model_name: default_model_name(),
            max_tokens: default_max_tokens(),
        }
    }
}

fn default_model_name() -> String {
    "unlimited-ocr".into()
}
const fn default_max_tokens() -> usize {
    8192
}

/// Recognition by a `llama-server` the host runs.
///
/// Cancellation and the tool's deadline close the connection, which stops the
/// server's generation.
#[derive(Clone, Debug)]
pub struct LlamaOcr {
    props: Url,
    completion: Url,
    policy: NetworkPolicy,
    headers: HeaderMap,
    model_name: String,
    max_tokens: usize,
}

/// What the server says of itself.
#[derive(Deserialize)]
struct Props {
    /// Stands for the image in a prompt; drawn at random when a server starts.
    media_marker: Option<String>,
    #[serde(default)]
    modalities: Modalities,
}
#[derive(Default, Deserialize)]
struct Modalities {
    #[serde(default)]
    vision: bool,
}

#[derive(Serialize)]
struct Request {
    prompt: Prompt,
    n_predict: usize,
    temperature: u8,
    cache_prompt: bool,
    response_fields: [&'static str; 3],
    /// What the model needs beyond the fields above.
    #[serde(flatten)]
    options: serde_json::Value,
}
#[derive(Serialize)]
struct Prompt {
    prompt_string: String,
    multimodal_data: [String; 1],
}

#[derive(Deserialize)]
struct Completion {
    content: String,
    stop_type: String,
    truncated: bool,
}

impl LlamaOcr {
    /// Validate the configuration, without I/O.
    ///
    /// # Errors
    /// Rejects an invalid endpoint, label or token limit.
    pub fn new(config: LlamaOcrConfig) -> Result<Self, ToolError> {
        let base = parse_url(&config.endpoint, 8192)?;
        if base.query().is_some() || config.endpoint.contains('#') {
            return Err(ToolError::InvalidInput(
                "the llama-server endpoint cannot contain a query or fragment".into(),
            ));
        }
        if config.model_name.is_empty()
            || config.model_name.len() > 256
            || !(1..=32_768).contains(&config.max_tokens)
        {
            return Err(ToolError::InvalidInput(
                "invalid llama-server model label or token limit".into(),
            ));
        }
        let route = |name: &str| {
            let mut url = base.clone();
            url.set_path(&format!("{}/{name}", base.path().trim_end_matches('/')));
            url
        };
        let origin = base.origin().ascii_serialization();
        Ok(Self {
            props: route("props"),
            completion: route("completion"),
            policy: NetworkPolicy {
                allowed_origins: Some(vec![origin.clone()]),
                private_origins: vec![origin],
            },
            headers: HeaderMap::new(),
            model_name: config.model_name,
            max_tokens: config.max_tokens,
        })
    }

    /// Send the key the server was started with (`--api-key`).
    ///
    /// # Errors
    /// Rejects an empty key, surrounding whitespace and bytes no header holds.
    pub fn with_api_key(mut self, api_key: &str) -> Result<Self, ToolError> {
        if api_key.is_empty() || api_key.trim() != api_key {
            return Err(ToolError::InvalidInput(
                "llama-server API key must be nonempty without surrounding whitespace".into(),
            ));
        }
        let mut value = HeaderValue::from_str(&format!("Bearer {api_key}"))
            .map_err(|_| ToolError::InvalidInput("invalid llama-server API key".into()))?;
        value.set_sensitive(true);
        self.headers.insert(AUTHORIZATION, value);
        Ok(self)
    }

    /// The model's complete transcription of a PNG.
    async fn transcribe(&self, png: &[u8]) -> Result<String, ToolError> {
        let client = checked_client(&self.completion, &self.policy).await?;
        let props: Props = self.send(client.get(self.props.clone())).await?;
        if !props.modalities.vision {
            return Err(ToolError::UnsupportedResource(
                "llama-server runs no vision model: start it with the model's --mmproj".into(),
            ));
        }
        let marker = props.media_marker.ok_or_else(|| {
            ToolError::UnsupportedResource(
                "llama-server reports no media marker: a newer version is required".into(),
            )
        })?;
        let body = serde_json::to_vec(&Request {
            prompt: Prompt {
                prompt_string: format!("{marker}{}", unlimited::PROMPT),
                multimodal_data: [STANDARD.encode(png)],
            },
            n_predict: self.max_tokens,
            temperature: 0,
            cache_prompt: false,
            response_fields: ["content", "stop_type", "truncated"],
            options: unlimited::options(),
        })
        .map_err(|_| ToolError::InvalidInput("invalid llama-server request".into()))?;
        let request = client
            .post(self.completion.clone())
            .header(CONTENT_TYPE, "application/json")
            .body(body);
        let completion: Completion = self.send(request).await?;
        if completion.truncated || completion.stop_type == "limit" {
            return Err(ToolError::LimitExceeded(
                "the transcription exceeds max_tokens or the server's context".into(),
            ));
        }
        if completion.stop_type != "eos" {
            return Err(malformed());
        }
        Ok(completion.content)
    }

    async fn send<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<T, ToolError> {
        let mut response = request
            .headers(self.headers.clone())
            .send()
            .await
            .map_err(|e| io_error("reach llama-server", e))?;
        match response.status().as_u16() {
            200..=299 => (),
            401 | 403 => {
                return Err(ToolError::AccessRefused(
                    "llama-server refused the API key".into(),
                ));
            }
            503 => {
                return Err(ToolError::UnsupportedResource(
                    "llama-server is not ready: its model is still loading".into(),
                ));
            }
            status => {
                return Err(ToolError::UnsupportedResource(format!(
                    "llama-server returned HTTP {status}"
                )));
            }
        }
        let bytes = read_body(&mut response, MAX_RESPONSE_BYTES).await?;
        serde_json::from_slice(&bytes).map_err(|_| malformed())
    }
}

impl OcrBackend for LlamaOcr {
    fn identity(&self) -> OcrIdentity {
        OcrIdentity {
            provider: "llama".into(),
            model: self.model_name.clone(),
            revision: None,
        }
    }

    fn recognize<'a>(
        &'a self,
        image: DecodedImage,
        cancel: &'a CancellationToken,
    ) -> OcrFuture<'a> {
        Box::pin(async move {
            let (width, height) = (image.width, image.height);
            let recognition = async {
                let png = tokio::task::spawn_blocking(move || png(&image))
                    .await
                    .map_err(|e| io_error("encode the image for llama-server", e))??;
                unlimited::blocks(&self.transcribe(&png).await?, width, height)
            };
            tokio::select! {
                biased;
                () = cancel.cancelled() => Err(ToolError::Cancelled),
                result = recognition => result,
            }
        })
    }
}

fn png(image: &DecodedImage) -> Result<Vec<u8>, ToolError> {
    // The encoder panics on another length.
    if image.pixels.len() as u64 != u64::from(image.width) * u64::from(image.height) * 3 {
        return Err(ToolError::InvalidInput(
            "the decoded image's pixels do not match its size".into(),
        ));
    }
    let mut bytes = Vec::new();
    PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, FilterType::Adaptive)
        .write_image(
            &image.pixels,
            image.width,
            image.height,
            ExtendedColorType::Rgb8,
        )
        .map_err(|e| io_error("encode the image for llama-server", e))?;
    Ok(bytes)
}

fn malformed() -> ToolError {
    ToolError::UnsupportedResource("unsupported or malformed llama-server response".into())
}

// The README's example is compiled as a doctest, not run: it needs a server.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
