//! Optional RustO/RTen backend. No downloads, Python, RoomKit or global pool changes.
//! Model files are trusted host configuration and must remain unchanged during load.
//! Models load on the first call's blocking worker; share a backend across OCR tools.

#![forbid(unsafe_code)]

mod session;

use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use roomkit_tools_core::ToolError;
use roomkit_tools_image::DecodedImage;
use roomkit_tools_ocr::{OcrBackend, OcrBlock, OcrFuture, OcrIdentity, OcrPoint};
use rusto::{DetectTextResult, InferenceSession, InitializeConfig, OcrRunOptions, RustO};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

/// A PP-OCRv6 models directory and host execution budgets, Python's
/// `RustoOcr(models, *, model_name, threads, detection_max_edge)`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RustoConfig {
    /// Trusted directory holding the ONNX or `RTen` detector model `det.onnx`,
    /// the recognizer model `rec.onnx` and its UTF-8 vocabulary `dict.txt`.
    pub models: PathBuf,
    /// Host label, for example `ppocrv6-tiny`. Default: `ppocrv6`.
    #[serde(default = "default_model_name")]
    pub model_name: String,
    /// Threads per dedicated inference/preprocessing pool, 1..=16. Default: 2.
    #[serde(default = "default_threads")]
    pub threads: usize,
    /// Maximum detector input edge, 32..=2048; avoids default short-edge
    /// upscaling. Default: 960.
    #[serde(default = "default_edge")]
    pub detection_max_edge: usize,
}

impl RustoConfig {
    /// The models in `models`, with the default label, threads and edge.
    pub fn new(models: impl Into<PathBuf>) -> Self {
        Self {
            models: models.into(),
            model_name: default_model_name(),
            threads: default_threads(),
            detection_max_edge: default_edge(),
        }
    }

    fn detection_model(&self) -> PathBuf {
        self.models.join("det.onnx")
    }

    fn recognition_model(&self) -> PathBuf {
        self.models.join("rec.onnx")
    }

    fn dictionary(&self) -> PathBuf {
        self.models.join("dict.txt")
    }
}

fn default_model_name() -> String {
    "ppocrv6".into()
}
const fn default_threads() -> usize {
    2
}
const fn default_edge() -> usize {
    960
}

/// PP-OCRv6 recognition on CPU, with thread pools private to this backend.
///
/// The models load on the first call's worker, and a failed load is tried
/// again. Each model is capped at 256 MiB and the dictionary at 4 MiB; each file
/// is read once, and the bytes used are those checked and fingerprinted.
///
/// Calls across all tools sharing this backend run one at a time. An inference
/// cannot be interrupted: a cancelled one keeps its turn until it ends.
#[derive(Debug)]
pub struct RustoOcr {
    config: RustoConfig,
    identity: Arc<Mutex<OcrIdentity>>,
    /// The loaded models, locked for a worker's whole run.
    models: Arc<tokio::sync::Mutex<Option<Models>>>,
}

impl RustoOcr {
    /// Validate the configuration, without reading the models.
    ///
    /// # Errors
    /// Rejects an invalid label, thread count or detector edge.
    pub fn new(config: RustoConfig) -> Result<Self, ToolError> {
        validate(&config)?;
        let identity = OcrIdentity {
            provider: "rusto".into(),
            model: config.model_name.clone(),
            revision: None,
        };
        Ok(Self {
            config,
            identity: Arc::new(Mutex::new(identity)),
            models: Arc::default(),
        })
    }
}

impl OcrBackend for RustoOcr {
    /// The models' fingerprint is known once they are loaded.
    fn identity(&self) -> OcrIdentity {
        lock(&self.identity).clone()
    }

    fn recognize<'a>(
        &'a self,
        image: DecodedImage,
        cancel: &'a CancellationToken,
    ) -> OcrFuture<'a> {
        Box::pin(async move {
            let mut slot = Arc::clone(&self.models).lock_owned().await;
            let (config, identity) = (self.config.clone(), Arc::clone(&self.identity));
            let cancel = cancel.clone();
            tokio::task::spawn_blocking(move || {
                if cancel.is_cancelled() {
                    return Err(ToolError::Cancelled);
                }
                // Taken for the run: models a panic left half-used are loaded again.
                let mut models = if let Some(models) = slot.take() {
                    models
                } else {
                    let (models, revision) = Models::load(&config)?;
                    lock(&identity).revision = Some(revision);
                    models
                };
                let blocks = models.recognize(&image);
                *slot = Some(models);
                blocks
            })
            .await
            .map_err(|_| ToolError::UnsupportedResource("RustO worker failed".into()))?
        })
    }
}

fn lock(identity: &Mutex<OcrIdentity>) -> MutexGuard<'_, OcrIdentity> {
    identity.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The loaded models and the pools they run on.
struct Models {
    engine: RustO,
    pool: rayon::ThreadPool,
    options: OcrRunOptions,
}

impl std::fmt::Debug for Models {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Models").finish_non_exhaustive()
    }
}

impl Models {
    /// Load the configured files, and give their fingerprint.
    fn load(config: &RustoConfig) -> Result<(Self, String), ToolError> {
        let detection = read_file(&config.detection_model(), 256 * 1024 * 1024)?;
        let recognition = read_file(&config.recognition_model(), 256 * 1024 * 1024)?;
        let dictionary = read_file(&config.dictionary(), 4 * 1024 * 1024)?;
        let characters = vocabulary(
            std::str::from_utf8(&dictionary)
                .map_err(|_| ToolError::InvalidInput("OCR dictionary must be UTF-8".into()))?,
        );
        let mut digest = Sha256::new();
        for bytes in [&detection, &recognition, &dictionary] {
            digest.update((bytes.len() as u64).to_le_bytes());
            digest.update(bytes);
        }
        let pool = Arc::new(rten::ThreadPool::with_num_threads(config.threads));
        let det = session::Session {
            model: rten::Model::load(detection).map_err(|_| model_error())?,
            pool: Arc::clone(&pool),
        };
        let rec = session::Session {
            model: rten::Model::load(recognition).map_err(|_| model_error())?,
            pool,
        };
        let models = Self::new(config, engine(config, det, rec, characters)?)?;
        let revision = roomkit_tools_core::revision::sha256(&digest.finalize());
        Ok((models, revision))
    }

    fn new(config: &RustoConfig, engine: RustO) -> Result<Self, ToolError> {
        let options = OcrRunOptions {
            detection: Some(rusto::rusto_ocr::DetectionRunOptions {
                limit_side_len: Some(
                    i32::try_from(config.detection_max_edge).map_err(|_| model_error())?,
                ),
                limit_type: Some("max".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(config.threads)
            .build()
            .map_err(|_| model_error())?;
        Ok(Self {
            engine,
            pool,
            options,
        })
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "tool image dimensions are bounded; f32 is the upstream polygon coordinate type"
    )]
    fn recognize(&mut self, image: &DecodedImage) -> Result<Vec<OcrBlock>, ToolError> {
        let stride = image.width as usize * 3;
        let result = self
            .pool
            .install(|| {
                self.engine.detect_text_rgb(
                    &image.pixels,
                    image.width,
                    image.height,
                    stride,
                    &self.options,
                )
            })
            .map_err(|_| {
                ToolError::UnsupportedResource(
                    "RustO inference failed for the configured models/image".into(),
                )
            })?;
        let DetectTextResult::Structured(items) = result else {
            return Err(ToolError::UnsupportedResource(
                "RustO returned an unexpected output format".into(),
            ));
        };
        Ok(items
            .into_iter()
            .map(|item| OcrBlock {
                text: item.text,
                score: Some(item.score),
                // Detector expansions can extend just beyond an image boundary.
                polygon: item.box_points.map(|(x, y)| OcrPoint {
                    x: x.clamp(0.0, image.width as f32),
                    y: y.clamp(0.0, image.height as f32),
                }),
            })
            .collect())
    }
}

/// Split the validated dictionary into entries exactly as `RustO` reads a
/// dictionary file: one entry per line, `\n` or `\r\n` terminated.
fn vocabulary(text: &str) -> Vec<String> {
    text.lines().map(str::to_owned).collect()
}

/// Build the engine from loaded sessions and the validated dictionary entries.
/// No dictionary path is passed on, so the engine cannot read the file again.
fn engine(
    config: &RustoConfig,
    det: impl InferenceSession + 'static,
    rec: impl InferenceSession + 'static,
    characters: Vec<String>,
) -> Result<RustO, ToolError> {
    let mut preset = InitializeConfig::ppv6(
        config.detection_model(),
        config.recognition_model(),
        config.dictionary(),
    );
    preset.rec.rec_keys_path = None;
    let rec = session::Vocabulary {
        session: rec,
        characters,
    };
    RustO::with_custom_engines(preset, det, rec).map_err(|_| model_error())
}

fn validate(config: &RustoConfig) -> Result<(), ToolError> {
    if !(1..=16).contains(&config.threads)
        || !(32..=2048).contains(&config.detection_max_edge)
        || config.model_name.is_empty()
        || config.model_name.len() > 256
    {
        return Err(ToolError::InvalidInput(
            "invalid RustO model label or worker configuration".into(),
        ));
    }
    Ok(())
}

fn model_error() -> ToolError {
    ToolError::UnsupportedResource("unable to initialize the configured RustO models/pools".into())
}

fn read_file(path: &Path, maximum: u64) -> Result<Vec<u8>, ToolError> {
    let meta = std::fs::metadata(path).map_err(|source| ToolError::Io {
        operation: "inspect OCR model path",
        source,
    })?;
    if !meta.is_file() {
        return Err(ToolError::InvalidInput(
            "OCR models must be regular files".into(),
        ));
    }

    let file = File::open(path).map_err(|source| ToolError::Io {
        operation: "open OCR model file",
        source,
    })?;
    let meta = file.metadata().map_err(|source| ToolError::Io {
        operation: "inspect OCR model file",
        source,
    })?;
    if !meta.is_file() {
        return Err(ToolError::InvalidInput(
            "OCR models must be regular files".into(),
        ));
    }
    if meta.len() > maximum {
        return Err(ToolError::LimitExceeded(
            "OCR model file is too large".into(),
        ));
    }
    let mut bytes = Vec::new();
    file.take(maximum + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| ToolError::Io {
            operation: "read OCR model file",
            source,
        })?;
    if bytes.len() as u64 > maximum {
        return Err(ToolError::LimitExceeded(
            "OCR model file is too large".into(),
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ndarray::{ArrayD, IxDyn};
    use roomkit_tools_ocr::{OcrInput, OcrTool};
    use rusto::engine::EngineError;
    use rusto::image_impl::Mat;
    use std::collections::HashMap;

    /// Inference stub returning fixed recognizer scores.
    struct Scores(ArrayD<f32>);

    impl InferenceSession for Scores {
        fn run(&mut self, _input: ArrayD<f32>) -> Result<ArrayD<f32>, EngineError> {
            Ok(self.0.clone())
        }
        fn run_all(
            &mut self,
            _input: ArrayD<f32>,
        ) -> Result<HashMap<String, ArrayD<f32>>, EngineError> {
            Err(EngineError::OutputError("not used".into()))
        }
        fn run_with_inputs(
            &mut self,
            _inputs: HashMap<String, ArrayD<f32>>,
        ) -> Result<HashMap<String, ArrayD<f32>>, EngineError> {
            Err(EngineError::OutputError("not used".into()))
        }
    }

    fn config(models: &Path) -> RustoConfig {
        RustoConfig {
            model_name: "test".into(),
            threads: 1,
            ..RustoConfig::new(models)
        }
    }

    /// Scores selecting vocabulary entries 1 and 2, then the CTC blank.
    fn scores_for_first_two_entries() -> ArrayD<f32> {
        let mut scores = ArrayD::zeros(IxDyn(&[1, 3, 4]));
        scores[[0, 0, 1]] = 1.0;
        scores[[0, 1, 2]] = 1.0;
        scores[[0, 2, 0]] = 1.0;
        scores
    }

    #[test]
    fn recognizer_decodes_with_the_validated_dictionary_bytes() {
        // The configured file holds other content than the validated bytes, as
        // when the file changes after validation: decoding must not reread it.
        let models = tempfile::tempdir().unwrap();
        std::fs::write(models.path().join("dict.txt"), "x\ny\nz\n").unwrap();
        let validated = std::str::from_utf8(b"a\nb\n").unwrap();
        let mut engine = engine(
            &config(models.path()),
            Scores(ArrayD::zeros(IxDyn(&[1]))),
            Scores(scores_for_first_two_entries()),
            vocabulary(validated),
        )
        .unwrap();
        let line = Mat::from_rgb8(8, 8, vec![255; 8 * 8 * 3]).unwrap();
        let output = engine.rec.run(&[line], false).unwrap();
        assert_eq!(output.txts, ["ab"]);
    }

    /// A detector that says it started, then waits for its release.
    struct Blocking {
        started: Arc<tokio::sync::Notify>,
        release: std::sync::mpsc::Receiver<()>,
    }

    impl InferenceSession for Blocking {
        fn run(&mut self, _input: ArrayD<f32>) -> Result<ArrayD<f32>, EngineError> {
            self.started.notify_one();
            self.release.recv().unwrap();
            Err(EngineError::OutputError("released".into()))
        }
        fn run_all(
            &mut self,
            _input: ArrayD<f32>,
        ) -> Result<HashMap<String, ArrayD<f32>>, EngineError> {
            Err(EngineError::OutputError("not used".into()))
        }
        fn run_with_inputs(
            &mut self,
            _inputs: HashMap<String, ArrayD<f32>>,
        ) -> Result<HashMap<String, ArrayD<f32>>, EngineError> {
            Err(EngineError::OutputError("not used".into()))
        }
    }

    #[tokio::test]
    async fn a_cancelled_inference_keeps_its_turn_until_it_ends() {
        let root = tempfile::tempdir().unwrap();
        image::RgbImage::new(64, 64)
            .save(root.path().join("page.png"))
            .unwrap();
        let started = Arc::new(tokio::sync::Notify::new());
        let (release, receiver) = std::sync::mpsc::channel();
        let config = config(root.path());
        let backend = RustoOcr::new(config.clone()).unwrap();
        let blocking = Blocking {
            started: Arc::clone(&started),
            release: receiver,
        };
        let recognizer = Scores(scores_for_first_two_entries());
        let engine = engine(&config, blocking, recognizer, vocabulary("a\nb")).unwrap();
        *backend.models.lock().await = Some(Models::new(&config, engine).unwrap());
        let backend = Arc::new(backend);
        // Two tools sharing the backend.
        let tool = OcrTool::new(root.path(), Arc::<RustoOcr>::clone(&backend))
            .await
            .unwrap();
        let other = OcrTool::new(root.path(), backend).await.unwrap();

        let cancel = CancellationToken::new();
        let call = tokio::spawn({
            let cancel = cancel.clone();
            async move { tool.ocr(OcrInput::new("page.png"), &cancel).await }
        });
        started.notified().await;
        cancel.cancel();
        assert!(matches!(call.await.unwrap(), Err(ToolError::Cancelled)));
        let mut hurried = OcrInput::new("page.png");
        hurried.timeout_ms = std::num::NonZeroU64::new(50);
        assert!(matches!(
            other.ocr(hurried, &CancellationToken::new()).await,
            Err(ToolError::LimitExceeded(_))
        ));
        // Both inferences are released: the second one had its turn at last.
        release.send(()).unwrap();
        release.send(()).unwrap();
        assert!(matches!(
            other
                .ocr(OcrInput::new("page.png"), &CancellationToken::new())
                .await,
            Err(ToolError::UnsupportedResource(message)) if message.contains("inference failed")
        ));
    }

    #[test]
    fn vocabulary_matches_the_entries_rusto_reads_from_a_file() {
        let directory = tempfile::tempdir().unwrap();
        for text in [
            "",
            "a",
            "a\nb\n",
            "a\r\nb\r\n\nc",
            "é\n\n \nlast\r",
            "x\ry\n",
        ] {
            let path = directory.path().join("dict.txt");
            std::fs::write(&path, text).unwrap();
            let decoder = rusto::rec::CtcDecoder::from_file(&path).unwrap();
            let mut expected = vec!["blank".to_owned()];
            expected.extend(vocabulary(text));
            expected.push(" ".to_owned());
            assert_eq!(decoder.chars, expected, "{text:?}");
        }
    }
}

// The README's example is compiled as a doctest, not run: it loads models.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
