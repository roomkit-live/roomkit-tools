//! Each group of adapters serves a single host-scoped UI session.
use roomkit::model::Metadata;
use roomkit_ai::{AiTool, Tool, ToolFuture};
use roomkit_tools_ui::UiSession;

use crate::bridge::{ai_tool, anyone, serve, tool_error};

macro_rules! ui_adapter {
    ($name:ident, $definition:ident, $method:ident) => {
        #[doc = concat!("Expose `", stringify!($method), "` on the configured surface.")]
        #[derive(Clone, Debug)]
        pub struct $name {
            session: UiSession,
        }

        impl $name {
            /// Pass clones of a session dedicated to this conversation and agent.
            pub fn new(session: UiSession) -> Self {
                Self { session }
            }
        }

        impl Tool for $name {
            fn definition(&self) -> AiTool {
                ai_tool(UiSession::$definition())
            }

            fn handler(&self, name: String, arguments: Metadata) -> ToolFuture {
                let session = self.session.clone();
                serve(
                    stringify!($method),
                    name,
                    arguments,
                    anyone,
                    move |(), input, cancel| async move {
                        session
                            .$method(input, &cancel)
                            .await
                            .map_err(|e| tool_error(&e))
                    },
                )
            }
        }
    };
}

ui_adapter!(ShowUi, show_ui_definition, show_ui);
ui_adapter!(UpdateUi, update_ui_definition, update_ui);
ui_adapter!(DismissUi, dismiss_ui_definition, dismiss_ui);
