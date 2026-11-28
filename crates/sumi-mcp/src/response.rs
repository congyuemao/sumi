//! MCP JSON responses and tool errors.

use rmcp::ErrorData as McpError;
use rmcp::model::{CallToolResult, ContentBlock};

pub(super) type ToolResult = Result<CallToolResult, McpError>;

pub(super) fn ok_json(v: serde_json::Value) -> ToolResult {
    Ok(CallToolResult::success(vec![ContentBlock::text(
        v.to_string(),
    )]))
}

pub(super) fn tool_error(msg: impl std::fmt::Display) -> ToolResult {
    Ok(CallToolResult::error(vec![ContentBlock::text(
        msg.to_string(),
    )]))
}
