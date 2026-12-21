//! The session owns handles, bounds and lifetimes. OS objects never cross its boundary.

#[forbid(unsafe_code)]
mod control;
#[forbid(unsafe_code)]
mod cursor;
#[forbid(unsafe_code)]
mod mouse;
use control::{Binding, Permit, Snapshot};
#[cfg(all(target_os = "macos", feature = "macos-desktop"))]
pub use macos::desktop;
#[cfg(target_os = "macos")]
pub use macos::{ForegroundInput, PointerHold, PointerTravel};
pub use mouse::NativeMouse;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(test)]
mod tests;
#[cfg(any(test, target_os = "macos"))]
#[forbid(unsafe_code)]
mod tree;

use crate::{
    ComputerActInput, ComputerActResult, ComputerBackend, ComputerFuture,
    ComputerInspectWindowInput, ComputerInspectWindowResult, ComputerListWindowsInput,
    ComputerListWindowsResult, ComputerWindow, MAX_IMAGE, MAX_TEXT, capture::PixelSize, grid,
    window_list,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use roomkit_tools_core::{Output, ToolError};
use roomkit_tools_image::{ImageMime, ImagePayload};
use std::{
    collections::HashMap,
    fmt::{Debug, Formatter, Write as _},
    hash::BuildHasher,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

type Result<T> = std::result::Result<T, ToolError>;
const DEADLINE: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Target {
    pid: i32,
    started: (u64, u64),
    number: u32,
}

#[derive(Clone, PartialEq)]
struct Window {
    target: Target,
    application: Option<String>,
    title: String,
    // Global desktop points. Origins may be negative on secondary displays.
    frame: [f64; 4],
}

fn stale() -> ToolError {
    ToolError::UnsupportedResource("Window unavailable or changed. List windows again.".into())
}

fn check(cancel: &CancellationToken) -> Result<()> {
    if cancel.is_cancelled() {
        Err(ToolError::Cancelled)
    } else {
        Ok(())
    }
}

struct Delivery {
    message: &'static str,
    effect: &'static str,
}

impl Delivery {
    #[cfg(any(test, target_os = "macos"))]
    fn sent(message: &'static str) -> Self {
        Self {
            message,
            effect: "unverifiable",
        }
    }
}

/// Synchronous operations are run on bounded blocking workers. A capture
/// must target exactly the window inspected, never the front window or screen.
trait Platform: Send + Sync {
    fn windows(&self, cancel: &CancellationToken) -> Result<Vec<Window>>;
    fn current(&self, target: Target) -> Result<Window>;
    fn accessibility(&self, window: &Window, cancel: &CancellationToken) -> Result<(String, bool)>;
    fn perform(
        &self,
        snapshot: &Snapshot,
        input: &ComputerActInput,
        cancel: &CancellationToken,
    ) -> Result<Delivery>;
    fn capture(&self, window: &Window, cancel: &CancellationToken) -> Result<Vec<u8>>;
}

struct Session {
    platform: Option<Arc<dyn Platform>>,
    handles: Mutex<HashMap<String, Target>>,
    workers: Arc<Semaphore>,
    control: OnceLock<Binding>,
    cursor: OnceLock<cursor::Queue>,
    stop: CancellationToken,
}

/// Local desktop backend, read-only until the host enables one window.
/// Share the same driver (or a clone) between the observation and action
/// tools. Construction never observes the desktop.
#[derive(Clone)]
pub struct NativeDriver {
    session: Arc<Session>,
}

impl Debug for NativeDriver {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeDriver").finish_non_exhaustive()
    }
}

impl Default for NativeDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl NativeDriver {
    /// Use the local OS. Native desktop access currently requires macOS.
    #[must_use]
    pub fn new() -> Self {
        #[cfg(target_os = "macos")]
        let platform: Option<Arc<dyn Platform>> = Some(Arc::new(macos::Mac));
        #[cfg(not(target_os = "macos"))]
        let platform = None;
        Self::with_platform(platform)
    }

    fn with_platform(platform: Option<Arc<dyn Platform>>) -> Self {
        Self {
            session: Arc::new(Session {
                platform,
                handles: Mutex::default(),
                workers: Arc::new(Semaphore::new(2)),
                control: OnceLock::new(),
                cursor: OnceLock::new(),
                stop: CancellationToken::new(),
            }),
        }
    }

    async fn run<T: Send + 'static>(
        &self,
        cancel: &CancellationToken,
        work: impl FnOnce(&dyn Platform, &CancellationToken) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        check(cancel)?;
        let platform = self.session.platform.clone().ok_or_else(|| {
            ToolError::UnsupportedResource("Native desktop access requires macOS.".into())
        })?;
        let token = cancel.child_token();
        // Also stop the worker when the host drops its future without cancelling the token.
        let _guard = token.clone().drop_guard();
        let work = async {
            let permit = Arc::clone(&self.session.workers)
                .acquire_owned()
                .await
                .map_err(|_| ToolError::Cancelled)?;
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                check(&token)?;
                work(platform.as_ref(), &token)
            })
            .await
            .map_err(|_| ToolError::Io {
                operation: "access the local desktop",
                source: std::io::Error::other("desktop worker stopped"),
            })?
        };
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(ToolError::Cancelled),
            result = tokio::time::timeout(DEADLINE, work) => result.map_err(|_|
                ToolError::LimitExceeded("Native desktop operation exceeded 30 seconds.".into()))?,
        }
    }

    fn issue(&self, listed: Vec<Window>) -> Result<Output<ComputerListWindowsResult>> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut handles = self.session.handles.lock().map_err(|_| stale())?;
        let prior: HashMap<_, _> = handles.iter().map(|(id, key)| (*key, id.clone())).collect();
        let mut issued = Vec::new();
        let result = window_list(listed.into_iter().map(|w| {
            let id = prior.get(&w.target).cloned().unwrap_or_else(|| {
                // A per-map salt keeps a handle from a previous process
                // from aliasing the first issued handle after a restart.
                let fingerprint = handles.hasher().hash_one(w.target);
                let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
                format!("native-{fingerprint:x}-{sequence:x}")
            });
            issued.push(w.target);
            ComputerWindow {
                window_id: id,
                application: w.application,
                title: w.title,
            }
        }))?;
        // A title may have exceeded the byte budget. Issue only handles actually returned.
        *handles = result
            .data
            .windows
            .iter()
            .map(|w| w.window_id.clone())
            .zip(issued)
            .collect();
        Ok(result)
    }
}

impl ComputerBackend for NativeDriver {
    fn is_available(&self) -> bool {
        self.session.platform.is_some()
    }

    fn list_windows<'a>(
        &'a self,
        _: ComputerListWindowsInput,
        cancel: &'a CancellationToken,
    ) -> ComputerFuture<'a, ComputerListWindowsResult> {
        Box::pin(async move {
            let listed = self.run(cancel, |os, token| os.windows(token)).await?;
            self.issue(listed)
        })
    }

    fn inspect_window<'a>(
        &'a self,
        input: ComputerInspectWindowInput,
        cancel: &'a CancellationToken,
    ) -> ComputerFuture<'a, ComputerInspectWindowResult> {
        Box::pin(async move {
            check(cancel)?;
            if input.coordinate_grid && !input.include_screenshot {
                return Err(ToolError::InvalidInput(
                    "A coordinate grid requires include_screenshot=true.".into(),
                ));
            }
            let target = self.target(&input.window_id)?;
            let permit = self.permit(&input.window_id, cancel).await?;
            self.inspect_locked(input, target, permit, cancel).await
        })
    }

    fn act<'a>(
        &'a self,
        input: ComputerActInput,
        cancel: &'a CancellationToken,
    ) -> ComputerFuture<'a, ComputerActResult> {
        Box::pin(async move {
            tokio::select! {
                biased;
                () = cancel.cancelled() => Err(ToolError::Cancelled),
                () = self.session.stop.cancelled() => Err(ToolError::Cancelled),
                result = self.send_action(input,cancel) => result,
            }
        })
    }
}

impl NativeDriver {
    async fn inspect_locked(
        &self,
        input: ComputerInspectWindowInput,
        target: Target,
        permit: Option<Permit>,
        cancel: &CancellationToken,
    ) -> Result<Output<ComputerInspectWindowResult>> {
        self.run(cancel, move |os, token| {
            observe(os, target, input, permit, token)
        })
        .await
    }
}

fn observe(
    os: &dyn Platform,
    target: Target,
    input: ComputerInspectWindowInput,
    mut permit: Option<Permit>,
    cancel: &CancellationToken,
) -> Result<Output<ComputerInspectWindowResult>> {
    if let Some(last) = permit.as_deref_mut() {
        *last = None;
    }
    let window = os.current(target)?;
    if window.target != target {
        return Err(stale());
    }
    let [x, y, w, h] = window.frame;
    let mut text = format!("Window frame in desktop units: x={x}, y={y}, width={w}, height={h}.\n");
    check(cancel)?;
    let (mut tree, partial) = os.accessibility(&window, cancel)?;
    let truncated = partial || tree.len() > MAX_TEXT;
    tree.truncate(tree.floor_char_boundary(MAX_TEXT));
    let recheck = || {
        check(cancel)?;
        if os.current(target)? != window {
            return Err(ToolError::UnsupportedResource(
                "Desktop window changed during inspection.".into(),
            ));
        }
        Ok(())
    };
    recheck()?;
    let mut pixels = None;
    let screenshot = if input.include_screenshot {
        let png = os.capture(&window, cancel)?;
        recheck()?;
        if png.len() > MAX_IMAGE {
            return Err(ToolError::LimitExceeded(
                "Window screenshot exceeds 4 MiB.".into(),
            ));
        }
        let size = PixelSize::png(&png).ok_or_else(|| {
            ToolError::UnsupportedResource("Missing PNG screenshot dimensions.".into())
        })?;
        let _ = writeln!(
            text,
            "Window pixels: {} x {}, origin at the top left.",
            size.width, size.height
        );
        let bytes = if input.coordinate_grid {
            text.push_str("Grid labels are in original window pixels.\n");
            grid::render(&png, &size)?
        } else {
            png
        };
        pixels = Some(size);
        Some(ImagePayload {
            mime_type: ImageMime::Png,
            base64: STANDARD.encode(bytes),
        })
    } else {
        None
    };
    text.push_str(&tree);
    if truncated {
        text.push_str("\n[accessibility tree truncated]");
    }
    check(cancel)?;
    if let Some(mut last) = permit {
        *last = Some(Snapshot::new(window, pixels, &tree));
    }
    Ok(Output::new(
        ComputerInspectWindowResult {
            window_id: input.window_id,
            accessibility_tree: tree,
            truncated,
            screenshot,
        },
        text,
    ))
}
