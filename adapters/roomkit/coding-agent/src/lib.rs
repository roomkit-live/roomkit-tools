//! Tools for RoomKit coding-agent hosts. The host supplies application state and policy.
pub mod cargo_test;
pub mod checkout;
pub mod computer;
pub mod delegation;
pub mod inventory;
pub mod memory;
pub mod middleware;
pub mod modes;
pub mod peers;
pub mod sessions;
pub mod voice;

pub const RUN_TESTS: &str = "run_tests";
pub const CARGO_TEST: &str = "cargo_test";
pub const LIST_EXECUTORS: &str = "list_executors";
pub const ASK_PEER: &str = "ask_peer";
pub const ANSWER_PEER: &str = "answer_peer";
pub const SEND_MESSAGE: &str = "send_message";
pub const LIST_SESSIONS: &str = "list_sessions";
pub const COMPUTER_ACT: &str = "computer_act";
pub const COMPUTER_INSPECT_WINDOW: &str = "computer_inspect_window";
pub const COMPUTER_LIST_WINDOWS: &str = "computer_list_windows";
pub mod mcp;
