//! Expose individual operations from a host-scoped account.
use crate::bridge::{ai_tool, anyone, serve, tool_error};
use roomkit::model::Metadata;
use roomkit_ai::{AiTool, Tool, ToolFuture};
use roomkit_tools_accounts::{AppleMail, MicrosoftGraph};
use roomkit_tools_core::{Definition, ToolError};

macro_rules! account_adapter {
    ($adapter:ident, $provider:ident, $writes:expr) => {
        #[doc=concat!("One enabled operation on a ",stringify!($provider)," session.")]
        #[derive(Debug, Clone)]
        pub struct $adapter {
            session: $provider,
            contract: Definition,
        }
        impl $adapter {
            /// Select an operation without contacting the account.
            /// # Errors
            /// Rejects names outside this session's grant.
            pub fn new(session: $provider, name: &str) -> Result<Self, ToolError> {
                let contract = session
                    .definitions()
                    .into_iter()
                    .find(|d| d.name == name)
                    .ok_or_else(|| {
                        ToolError::InvalidInput("Account operation is not enabled".into())
                    })?;
                Ok(Self { session, contract })
            }
        }
        impl Tool for $adapter {
            fn definition(&self) -> AiTool {
                let mut tool = ai_tool(self.contract.clone());
                tool.changes_state = ($writes)(&self.session, &self.contract.name);
                tool
            }
            fn handler(&self, name: String, arguments: Metadata) -> ToolFuture {
                let session = self.session.clone();
                let op = self.contract.name.clone();
                serve(
                    op.clone(),
                    name,
                    arguments,
                    anyone,
                    move |(), input, cancel| async move {
                        session
                            .call(&op, input, &cancel)
                            .await
                            .map_err(|e| tool_error(&e))
                    },
                )
            }
        }
    };
}
account_adapter!(AppleMailTool, AppleMail, |_: &AppleMail, _: &str| false);
account_adapter!(
    MicrosoftGraphTool,
    MicrosoftGraph,
    MicrosoftGraph::changes_state
);
