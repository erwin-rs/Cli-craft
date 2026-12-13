use super::*;
pub(super) fn run(data: &Value, op: &Value, params: &Value, _: &Options) -> Result<Value> {
    let profile: crate::mcp::McpServerProfile = serde_json::from_value(data["profile"].clone())
        .map_err(|_| failure("invalid server profile"))?;
    let result = crate::mcp::client::call_tool_direct(&profile, string(&op["id"]), params)
        .map_err(|e| (e.exit_code.as_i32(), e.code.clone()))?;
    for key in profile.header_env.values() {
        if let Ok(secret) = env::var(key)
            && !secret.is_empty()
            && result.to_string().contains(&secret)
        {
            return Err(failure("withheld response containing credentials"));
        }
    }
    Ok(result.get("structuredContent").cloned().unwrap_or(result))
}
