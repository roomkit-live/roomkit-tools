//! Inspect one explicitly named window. Never save the screenshot.
#![forbid(unsafe_code)]
#![expect(clippy::print_stdout, reason = "command line demonstration")]

use roomkit_tools_computer_use::{
    ComputerBackend, ComputerInspectWindowInput, ComputerInspectWindowTool,
    ComputerListWindowsInput, ComputerListWindowsTool, NativeDriver,
};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let usage = "Pass an exact non-empty window title and optionally --screenshot or --grid.";
    let title = args.next().filter(|s| !s.trim().is_empty()).ok_or(usage)?;
    let option = args.next();
    if args.next().is_some() || !matches!(option.as_deref(), None | Some("--screenshot" | "--grid"))
    {
        return Err(usage.into());
    }
    let desktop: Arc<dyn ComputerBackend> = Arc::new(NativeDriver::new());
    let token = CancellationToken::new();
    let listing = ComputerListWindowsTool::new(Arc::clone(&desktop))
        .call(ComputerListWindowsInput {}, &token)
        .await?;
    let mut matches = listing.data.windows.iter().filter(|w| w.title == title);
    let window = matches
        .next()
        .ok_or("No visible window with that title. Check Screen Recording permission.")?;
    if listing.data.truncated || matches.next().is_some() {
        return Err("Cannot identify a unique window.".into());
    }
    let read = ComputerInspectWindowTool::new(desktop)
        .call(
            ComputerInspectWindowInput {
                window_id: window.window_id.clone(),
                include_screenshot: option.is_some(),
                coordinate_grid: option.as_deref() == Some("--grid"),
            },
            &token,
        )
        .await?;
    if read.data.screenshot.is_some() != option.is_some() {
        return Err("Unexpected image result.".into());
    }
    println!("{}", read.text);
    Ok(())
}
