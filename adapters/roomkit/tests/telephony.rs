//! The live RoomKit adapter derives the scope and returns a structured copy.
#![cfg(feature = "telephony")]

mod call;

use std::sync::Arc;

use roomkit::model::Metadata;
use roomkit_ai::{Tool, ToolError, ToolResult};
use roomkit_tools_roomkit::TelephonySendDtmf;
use roomkit_tools_telephony::{
    CallInfo, DtmfReceipt, TelephonyBackend, TelephonyCallInput, TelephonyFuture,
    TelephonyGetCallStatusInput, TelephonyHangupInput, TelephonyScope, TelephonySendDtmfInput,
    TelephonySendDtmfTool,
};
use serde_json::json;
use tokio_util::sync::CancellationToken;

#[derive(Debug)]
struct Line;
impl TelephonyBackend for Line {
    fn dial<'a>(
        &'a self,
        _: &'a TelephonyScope,
        _: &'a TelephonyCallInput,
        _: &'a CancellationToken,
    ) -> TelephonyFuture<'a, CallInfo> {
        unreachable!()
    }
    fn get_call_status<'a>(
        &'a self,
        _: &'a TelephonyScope,
        _: &'a TelephonyGetCallStatusInput,
        _: &'a CancellationToken,
    ) -> TelephonyFuture<'a, CallInfo> {
        unreachable!()
    }
    fn hangup<'a>(
        &'a self,
        _: &'a TelephonyScope,
        _: &'a TelephonyHangupInput,
        _: &'a CancellationToken,
    ) -> TelephonyFuture<'a, CallInfo> {
        unreachable!()
    }
    fn send_dtmf<'a>(
        &'a self,
        scope: &'a TelephonyScope,
        input: &'a TelephonySendDtmfInput,
        _: &'a CancellationToken,
    ) -> TelephonyFuture<'a, DtmfReceipt> {
        Box::pin(async move {
            assert_eq!(scope.room_id, "private");
            assert_eq!(scope.caller_id, "operator");
            assert_eq!(scope.request_id, "call");
            assert_eq!(input.digits, "00#");
            Ok(DtmfReceipt {
                call_id: input.call_id.clone(),
                sent_count: 3,
            })
        })
    }
}

#[tokio::test]
async fn keys_are_scoped_and_absent_from_the_answer() {
    let tool = TelephonySendDtmf::new(TelephonySendDtmfTool::new(Arc::new(Line)));
    let name = "telephony_send_dtmf";
    assert!(matches!(
        tool.handler(name.into(), Metadata::new()).await,
        Err(ToolError::Refused(_))
    ));
    let answer = call::run(
        &tool,
        "private",
        "operator",
        name,
        json!({"call_id":"phone","digits":"00#"}),
    )
    .await;
    assert_eq!(
        answer,
        Ok((
            ToolResult::Text("Submitted 3 of 3 DTMF keys.".into()),
            json!({"call_id":"phone","sent_count":3})
        ))
    );
}
