//! Keep the validated request for checking the corresponding host receipt.
use pyo3::prelude::*;
use roomkit_tools_telephony::{
    TelephonyBlindTransferInput, TelephonyBlindTransferTool, TelephonyCallInput, TelephonyCallTool,
    TelephonyContract, TelephonyGetCallStatusInput, TelephonyGetCallStatusTool,
    TelephonyHangupInput, TelephonyHangupTool, TelephonyScope, TelephonySendDtmfInput,
    TelephonySendDtmfTool, decode,
};

type Renderer = dyn Fn(&str) -> PyResult<String> + Send + Sync;

#[pyclass(name = "_TelephonyRequest", module = "roomkit_tools._native", frozen)]
pub(crate) struct PythonTelephonyRequest {
    #[pyo3(get)]
    arguments: String,
    render: Box<Renderer>,
}

fn encode(value: &impl serde::Serialize) -> PyResult<String> {
    serde_json::to_string(value)
        .map_err(|_| crate::InvalidInputError::new_err("invalid telephony data"))
}

fn prepare<T: TelephonyContract + Send + Sync + 'static>(
    json: &str,
) -> PyResult<PythonTelephonyRequest> {
    let input = decode::<T>(json).map_err(|e| crate::tool_error(&e))?;
    Ok(PythonTelephonyRequest {
        arguments: encode(&input)?,
        render: Box::new(move |reply| input.render_json(reply).map_err(|e| crate::tool_error(&e))),
    })
}

fn unknown() -> PyErr {
    crate::InvalidInputError::new_err("unknown telephony tool")
}

#[pymethods]
impl PythonTelephonyRequest {
    #[staticmethod]
    fn validate_scope(room_id: String, caller_id: String, request_id: String) -> PyResult<()> {
        TelephonyScope {
            room_id,
            caller_id,
            request_id,
        }
        .validate()
        .map_err(|e| crate::tool_error(&e))
    }

    #[staticmethod]
    fn definition_json(name: &str) -> PyResult<String> {
        match name {
            "telephony_call" => encode(&TelephonyCallTool::definition()),
            "telephony_get_call_status" => encode(&TelephonyGetCallStatusTool::definition()),
            "telephony_hangup" => encode(&TelephonyHangupTool::definition()),
            "telephony_send_dtmf" => encode(&TelephonySendDtmfTool::definition()),
            "telephony_blind_transfer" => encode(&TelephonyBlindTransferTool::definition()),
            _ => Err(unknown()),
        }
    }

    #[new]
    fn new(name: &str, json: &str) -> PyResult<Self> {
        match name {
            "telephony_call" => prepare::<TelephonyCallInput>(json),
            "telephony_get_call_status" => prepare::<TelephonyGetCallStatusInput>(json),
            "telephony_hangup" => prepare::<TelephonyHangupInput>(json),
            "telephony_send_dtmf" => prepare::<TelephonySendDtmfInput>(json),
            "telephony_blind_transfer" => prepare::<TelephonyBlindTransferInput>(json),
            _ => Err(unknown()),
        }
    }
    fn output_json(&self, json: &str) -> PyResult<String> {
        (self.render)(json)
    }
}
