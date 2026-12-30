//! Generic Agent Client Protocol (ACP) stdio client shared by ACP-based adapters
//! (`agy acp --stdio`, `kimi acp`). Wire parsing lives in [`protocol`], the JSON-RPC
//! process client in [`client`].
pub mod client;
pub mod protocol;

pub use aio_agent::types;
pub use client::{AcpClient, AcpSpawn, InitializeInfo, PromptOutcome, SessionStartResult};
pub use protocol::{
    IncomingMessage, OutgoingNotification, OutgoingRequest, OutgoingResponse, RpcError,
    config_slot, parse_config_state, parse_incoming_line, parse_permission_request,
    parse_session_list, parse_session_update, parse_tool_call,
};
