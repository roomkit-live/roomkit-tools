//! Cross-language receipts and refusal boundaries without any transport.
#![allow(
    clippy::unwrap_used,
    reason = "invalid fixture data must fail the test"
)]
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use roomkit_tools_core::ToolError;
use roomkit_tools_telephony::*;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Default)]
struct Line(AtomicUsize);

fn owner() -> TelephonyScope {
    TelephonyScope {
        room_id: "room".into(),
        caller_id: "ai".into(),
        request_id: "request".into(),
    }
}

macro_rules! operation {
    ($method:ident, $input:ty, $output:ty, $index:expr) => {
        fn $method<'a>(
            &'a self,
            scope: &'a TelephonyScope,
            input: &'a $input,
            cancel: &'a CancellationToken,
        ) -> TelephonyFuture<'a, $output> {
            Box::pin(async move {
                self.0.fetch_add(1, Ordering::Relaxed);
                assert_eq!(scope, &owner());
                assert!(!cancel.is_cancelled());
                let fixture = cases();
                let case = fixture.get($index).unwrap();
                assert_eq!(
                    serde_json::to_value(input).unwrap(),
                    serde_json::to_value(
                        serde_json::from_value::<$input>(case["input"].clone()).unwrap()
                    )
                    .unwrap()
                );
                Ok(serde_json::from_value(case["data"].clone()).unwrap())
            })
        }
    };
}

impl TelephonyBackend for Line {
    operation!(dial, TelephonyCallInput, CallInfo, 0);
    operation!(get_call_status, TelephonyGetCallStatusInput, CallInfo, 1);
    operation!(hangup, TelephonyHangupInput, CallInfo, 2);
    operation!(send_dtmf, TelephonySendDtmfInput, DtmfReceipt, 3);
    operation!(blind_transfer, TelephonyBlindTransferInput, CallInfo, 4);
}

fn cases() -> Value {
    serde_json::from_str(include_str!("fixtures/operations.json")).unwrap()
}

#[tokio::test]
async fn all_tools_share_the_python_receipts() {
    let line = Arc::new(Line::default());
    let cancel = CancellationToken::new();
    macro_rules! run {
        ($tool:ident, $index:expr) => {{
            let fixture = cases();
            let case = fixture.get($index).unwrap();
            assert_eq!($tool::definition().name, case["name"]);
            let input = serde_json::from_value(case["input"].clone()).unwrap();
            let out = $tool::new(Arc::<Line>::clone(&line))
                .call(&owner(), input, &cancel)
                .await
                .unwrap();
            assert_eq!(serde_json::to_value(out.data).unwrap(), case["data"]);
            assert_eq!(out.text, case["text"]);
        }};
    }
    run!(TelephonyCallTool, 0);
    run!(TelephonyGetCallStatusTool, 1);
    run!(TelephonyHangupTool, 2);
    run!(TelephonySendDtmfTool, 3);
    run!(TelephonyBlindTransferTool, 4);
    assert_eq!(line.0.load(Ordering::Relaxed), 5);
}

#[tokio::test]
async fn validate_and_cancel_before_submission() {
    let line = Arc::new(Line::default());
    let cancel = CancellationToken::new();
    let tool = TelephonyCallTool::new(Arc::<Line>::clone(&line));
    let mut input = TelephonyCallInput {
        contact: None,
        phone_number: None,
        goal: "Ask Marie".into(),
    };
    assert!(tool.call(&owner(), input.clone(), &cancel).await.is_err());
    input.phone_number = Some("+15145550123".into());
    let invalid = TelephonyScope {
        request_id: String::new(),
        ..owner()
    };
    assert!(tool.call(&invalid, input.clone(), &cancel).await.is_err());
    cancel.cancel();
    assert!(matches!(
        tool.call(&owner(), input, &cancel).await,
        Err(ToolError::Cancelled)
    ));
    let keys = TelephonySendDtmfInput {
        call_id: "line-1".into(),
        digits: "7249,".into(),
    };
    assert!(!format!("{keys:?}").contains("7249"));
    assert!(
        TelephonySendDtmfTool::new(Arc::<Line>::clone(&line))
            .call(&owner(), keys, &CancellationToken::new())
            .await
            .is_err()
    );
    assert_eq!(line.0.load(Ordering::Relaxed), 0);
}

#[test]
fn reject_invalid_transfers_and_mismatched_receipts() {
    for target in [
        json!({}),
        json!({"contact":"sip:user@example.org"}),
        json!({"phone_number":"1234"}),
        json!({"phone_number":"+112","contact":"Marie"}),
        json!({"contact":"Marie","attended":true}),
    ] {
        let mut data = target;
        data["call_id"] = json!("line-1");
        assert!(decode::<TelephonyBlindTransferInput>(&data.to_string()).is_err());
    }
    let transfer = TelephonyBlindTransferInput {
        call_id: "line-1".into(),
        contact: Some("Reception".into()),
        phone_number: None,
    };
    for status in [
        CallState::Transferring,
        CallState::Transferred,
        CallState::TransferFailed,
        CallState::Unknown,
    ] {
        let info = CallInfo {
            call_id: "line-1".into(),
            status,
            reply: None,
        };
        assert_eq!(transfer.render(info.clone()).unwrap().data, info);
        assert!(
            transfer
                .render(CallInfo {
                    call_id: "wrong".into(),
                    ..info
                })
                .is_err()
        );
    }
    let keys = TelephonySendDtmfInput {
        call_id: "line-1".into(),
        digits: "007#".into(),
    };
    let partial = keys
        .render(DtmfReceipt {
            call_id: "line-1".into(),
            sent_count: 2,
        })
        .unwrap();
    assert_eq!(partial.text, "Submitted 2 of 4 DTMF keys.");
    assert!(
        keys.render(DtmfReceipt {
            call_id: "line-1".into(),
            sent_count: 5
        })
        .is_err()
    );
}
