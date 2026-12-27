use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, Read, Write};

pub const WIRE_VERSION: u16 = 1;
pub const REQUEST_CAP: usize = 64 * 1024;
pub const RESPONSE_CAP: usize = 512 * 1024;
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireRequest {
    pub v: u16,
    pub id: String,
    pub token: Option<String>,
    pub client: ClientInfoWire,
    pub op: WireOp,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientInfoWire {
    pub name: String,
    pub version: String,
    pub instance: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum WireOp {
    Hello,
    Call { tool: String, arguments: Value },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireResponse {
    pub v: u16,
    pub id: String,
    pub outcome: WireOutcome,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WireOutcome {
    Hello {
        client_status: String,
    },
    Ok {
        content: Value,
        items: u32,
        truncated: bool,
        /// Ids of the projects the content names, for the audit log. Never sent.
        #[serde(skip)]
        projects: Vec<String>,
    },
    Pending {
        request_id: String,
        message: String,
    },
    Denied {
        reason: String,
        message: String,
    },
    Error {
        code: WireErrorCode,
        message: String,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireErrorCode {
    ProtocolMismatch,
    InvalidArguments,
    UnknownTool,
    Busy,
    Internal,
}
pub fn read_frame<T: serde::de::DeserializeOwned>(
    reader: &mut impl Read,
    cap: usize,
) -> io::Result<T> {
    let mut size = [0; 4];
    reader.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size) as usize;
    if size == 0 || size > cap {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame size exceeds limit",
        ));
    }
    let mut bytes = vec![0; size];
    reader.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}
pub fn write_frame<T: Serialize>(writer: &mut impl Write, value: &T, cap: usize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > cap {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame size exceeds limit",
        ));
    }
    writer.write_all(&(bytes.len() as u32).to_be_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_ids_for_the_audit_log_are_never_sent() {
        let outcome = WireOutcome::Ok {
            content: serde_json::json!({"data":{}}),
            items: 0,
            truncated: false,
            projects: vec!["prj_1".into()],
        };
        assert_eq!(
            serde_json::to_value(&outcome).unwrap(),
            serde_json::json!({"status":"ok","content":{"data":{}},"items":0,"truncated":false})
        );
    }
    #[test]
    fn frames_are_bounded_and_round_trip() {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &serde_json::json!({"v":1}), 100).unwrap();
        let got: Value = read_frame(&mut bytes.as_slice(), 100).unwrap();
        assert_eq!(got["v"], 1);
        assert!(read_frame::<Value>(&mut (1000u32.to_be_bytes()).as_slice(), 10).is_err());
    }
}
