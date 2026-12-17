//! macOS display and pointer overlay sessions. Rust owns process lifetimes,
//! framing, freshness and event delivery. The embedded bridges use Apple APIs.
use roomkit_tools_core::ToolError;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    process::Stdio,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::{Mutex as AsyncMutex, watch},
    task::JoinHandle,
    time::timeout,
};
type Result<T> = std::result::Result<T, ToolError>;
fn failed(message: &str) -> ToolError {
    ToolError::UnsupportedResource(message.into())
}
fn locked<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}
fn start(source: &str) -> Result<(Child, ChildStdin, BufReader<ChildStdout>)> {
    if !cfg!(target_os = "macos") {
        return Err(failed("Desktop capture and overlay require macOS"));
    }
    let mut command = Command::new("/usr/bin/xcrun");
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .args(["swift", "-e", source])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| failed("Could not launch the macOS bridge"))?;
    let input = child
        .stdin
        .take()
        .ok_or_else(|| failed("Bridge input unavailable"))?;
    let output = child
        .stdout
        .take()
        .ok_or_else(|| failed("Bridge output unavailable"))?;
    Ok((child, input, BufReader::new(output)))
}
async fn finish(mut child: Child) {
    if timeout(Duration::from_secs(2), child.wait()).await.is_err() {
        drop(child.kill().await);
    }
}

struct Frame {
    sequence: u64,
    data: Vec<u8>,
    width: u32,
    height: u32,
}
async fn read_frames<R: AsyncRead + Unpin>(
    mut output: BufReader<R>,
    tx: watch::Sender<Option<Frame>>,
) {
    let mut sequence = 0;
    loop {
        let mut header = String::new();
        if !matches!((&mut output).take(64).read_line(&mut header).await, Ok(1..))
            || !header.ends_with('\n')
        {
            break;
        }
        let mut fields = header.split_ascii_whitespace().map(str::parse::<u32>);
        let (Some(Ok(w @ 1..=8192)), Some(Ok(h @ 1..=8192)), Some(Ok(n @ 1..=16_777_216)), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            break;
        };
        let mut data = vec![0; n as usize];
        if output.read_exact(&mut data).await.is_err() {
            break;
        }
        sequence += 1;
        if tx
            .send(Some(Frame {
                sequence,
                data,
                width: w,
                height: h,
            }))
            .is_err()
        {
            break;
        }
    }
}
struct Stream {
    frames: watch::Receiver<Option<Frame>>,
    reader: JoinHandle<()>,
    child: Child,
    input: Option<ChildStdin>,
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.reader.abort();
    }
}
type Sample = (Vec<u8>, u32, u32);
fn latest(rx: &watch::Receiver<Option<Frame>>) -> Result<Sample> {
    if rx.has_changed().is_err() {
        return Err(failed("Screen sharing stopped"));
    }
    rx.borrow()
        .as_ref()
        .map(|f| (f.data.clone(), f.width, f.height))
        .ok_or_else(|| failed("No screen frame"))
}
async fn newer(mut rx: watch::Receiver<Option<Frame>>, after: u64) -> Result<Sample> {
    rx.wait_for(|v| v.as_ref().is_some_and(|f| f.sequence > after))
        .await
        .map_err(|_| failed("Screen sharing stopped"))?;
    latest(&rx)
}

/// One local display stream. Starting it requires macOS Screen Recording permission.
#[derive(Default)]
pub struct NativeScreen(Mutex<Option<Stream>>);
impl std::fmt::Debug for NativeScreen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NativeScreen").finish_non_exhaustive()
    }
}
impl NativeScreen {
    /// Create a closed session without accessing any device.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
    /// Start local capture and wait for a complete frame.
    /// # Errors
    /// Fails on denied access, a stopped bridge or timeout.
    pub async fn start(&self) -> Result<()> {
        let (child, input, output) = start(include_str!("screen.swift"))?;
        let (tx, frames) = watch::channel(None);
        let stream = Stream {
            child,
            input: Some(input),
            frames,
            reader: tokio::spawn(read_frames(output, tx)),
        };
        timeout(Duration::from_secs(15), newer(stream.frames.clone(), 0))
            .await
            .map_err(|_| failed("No frame. Check Screen Recording permission."))??;
        let mut state = locked(&self.0);
        if state.is_some() {
            return Err(failed("Capture already started"));
        }
        *state = Some(stream);
        Ok(())
    }
    fn frames(&self) -> Result<watch::Receiver<Option<Frame>>> {
        locked(&self.0)
            .as_ref()
            .map(|s| s.frames.clone())
            .ok_or_else(|| failed("Screen sharing stopped"))
    }
    /// Counter for the latest complete image.
    #[must_use]
    pub fn sequence(&self) -> u64 {
        self.frames()
            .map_or(0, |rx| rx.borrow().as_ref().map_or(0, |f| f.sequence))
    }
    /// Check the current stream without copying an image.
    /// # Errors
    /// Returns an error when capture has stopped.
    pub fn check(&self) -> Result<()> {
        self.frames()?
            .has_changed()
            .map(|_| ())
            .map_err(|_| failed("Screen sharing stopped"))
    }
    /// Copy the latest JPEG and its image dimensions.
    /// # Errors
    /// No complete sample is available.
    pub fn frame(&self) -> Result<(Vec<u8>, u32, u32)> {
        latest(&self.frames()?)
    }
    /// Wait up to 450 ms for a complete image newer than the supplied counter.
    /// # Errors
    /// The stream stopped or no new frame arrived.
    pub async fn fresh_frame(&self, after: u64) -> Result<(Vec<u8>, u32, u32)> {
        timeout(Duration::from_millis(450), newer(self.frames()?, after))
            .await
            .map_err(|_| failed("No newer screen frame"))?
    }
    /// Release the display stream and any retained image.
    pub async fn close(&self) {
        let state = locked(&self.0).take();
        if let Some(mut stream) = state {
            stream.input.take();
            if timeout(Duration::from_secs(2), stream.child.wait())
                .await
                .is_err()
            {
                drop(stream.child.kill().await);
            }
        }
    }
}

/// Agent events rendered by the macOS overlay.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorStatus {
    /// Waiting for speech.
    #[serde(rename = "idle")]
    Listening,
    /// Decoding the microphone.
    Transcribing,
    /// Waiting for the planner.
    Thinking,
    /// Reading a view.
    #[serde(rename = "looking")]
    Observing,
    /// A tool is in progress.
    #[serde(rename = "acting")]
    Executing,
    /// Pointer movement.
    Moving,
    /// A click is in progress.
    Clicking,
    /// The tool loop ended.
    Completed,
    /// The turn was interrupted.
    Interrupted,
    /// Starting a session.
    Connecting,
    /// Speech detected.
    Hearing,
    /// Playing an answer.
    Speaking,
    /// Verifying an observation.
    Checking,
    /// Opening an application.
    Opening,
    /// Sending keyboard input.
    Typing,
    /// Sending a double-click.
    DoubleClicking,
    /// Scrolling a view.
    Scrolling,
    /// Dragging the pointer.
    Dragging,
    /// Awaiting an answer.
    Confirm,
    /// Input was blocked.
    Blocked,
    /// The session ended.
    Stopped,
}

/// Host-side controller of a click-through `AppKit` panel.
#[derive(Debug, Default)]
pub struct NativeCursor {
    child: Mutex<Option<Child>>,
    input: AsyncMutex<Option<ChildStdin>>,
}
impl NativeCursor {
    /// Construct without displaying a panel.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
    /// Show the local panel and await its readiness signal.
    /// # Errors
    /// Fails if the application cannot create a panel.
    pub async fn start(&self) -> Result<()> {
        let mut slot = self.input.lock().await;
        if slot.is_some() {
            return Err(failed("Overlay already started"));
        }
        let (child, input, mut output) = start(include_str!("cursor.swift"))?;
        let mut ready = [0; 6];
        if !matches!(
            timeout(Duration::from_secs(15), output.read_exact(&mut ready)).await,
            Ok(Ok(_))
        ) || &ready != b"ready\n"
        {
            return Err(failed("The cursor panel did not start"));
        }
        *locked(&self.child) = Some(child);
        *slot = Some(input);
        Ok(())
    }
    /// Check that the overlay is still running.
    /// # Errors
    /// A missing overlay stops further desktop actions.
    pub fn check(&self) -> Result<()> {
        if matches!(
            locked(&self.child).as_mut().map(Child::try_wait),
            Some(Ok(None))
        ) {
            Ok(())
        } else {
            Err(failed("Cursor panel closed"))
        }
    }
    /// Render a native driver event or a caption on the panel.
    /// # Errors
    /// Fails on malformed events or a disconnected panel.
    pub async fn draw(&self, event: Value) -> Result<()> {
        if event
            .get("frame")
            .and_then(Value::as_array)
            .is_none_or(|a| a.len() != 4)
            || event
                .get("point")
                .and_then(Value::as_array)
                .is_some_and(|a| a.len() != 2)
        {
            return Err(ToolError::InvalidInput("Invalid cursor geometry".into()));
        }
        let mut bytes = serde_json::to_vec(&event).map_err(|_| failed("Invalid cursor event"))?;
        bytes.push(b'\n');
        let mut slot = self.input.lock().await;
        let mut out = slot.take().ok_or_else(|| failed("Cursor panel closed"))?;
        out.write_all(&bytes)
            .await
            .map_err(|_| failed("Cursor panel disconnected"))?;
        *slot = Some(out);
        Ok(())
    }
    /// Display a status and optionally a streaming or final caption.
    /// # Errors
    /// The panel stopped before accepting the event.
    pub async fn update(
        &self,
        status: CursorStatus,
        text: Option<&str>,
        complete: bool,
    ) -> Result<()> {
        self.draw(json!({"phase":"status","action":status,"window":0,"frame":[0,0,0,0]}))
            .await?;
        if let Some(text) = text {
            self.draw(json!({"phase":"caption","action":if complete {"final"}else{"partial"},"text":text,"window":0,"frame":[0,0,0,0]})).await?;
        }
        Ok(())
    }
    /// Dismiss the panel and reap the helper.
    pub async fn close(&self) {
        let mut input = self.input.lock().await;
        input.take();
        let child = locked(&self.child).take();
        if let Some(child) = child {
            finish(child).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn complete_frames_only() -> Result<()> {
        let (mut write, read) = tokio::io::duplex(128);
        let (tx, mut rx) = watch::channel(None);
        let task = tokio::spawn(read_frames(BufReader::new(read), tx));
        write
            .write_all(b"640 480 3\nold800 600 4\nne")
            .await
            .map_err(|_| failed("pipe"))?;
        rx.changed().await.map_err(|_| failed("stream"))?;
        assert_eq!(latest(&rx)?.0, b"old");
        write.write_all(b"xt").await.map_err(|_| failed("pipe"))?;
        assert_eq!(newer(rx.clone(), 1).await?, (b"next".to_vec(), 800, 600));
        drop(write);
        task.await.map_err(|_| failed("task"))?;
        assert!(latest(&rx).is_err());
        Ok(())
    }
}
