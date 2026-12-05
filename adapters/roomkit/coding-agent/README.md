# Coding agent tools for RoomKit Rust

This private integration crate contains the tools previously shipped inside RoomKit Code. Its consumer supplies application services for session correspondence, executor inventory, approved plan revisions, conversation history and realtime voice. Model-facing schemas, argument decoding and tool dispatch live here. The host owns storage, authorization, UI, routing and profile selection.

The general-purpose test runner is available separately as `roomkit_tools_roomkit::RunTests` and `roomkit_tools.RunTests`. It uses the shell, process limits and output store selected by the host. The worker-specific `cargo_test` adds a fixed Cargo invocation and optional isolated checkout of a verified local revision.

Run `make roomkit-check` from the repository root to check the adapter workspace.
