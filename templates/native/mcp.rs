use super::*;

pub(super) fn run(data: &Value, op: &Value, params: &Value, _: &Options) -> Result<Value> {
    let profile: crate::mcp::McpServerProfile = serde_json::from_value(data["profile"].clone())
        .map_err(|_| failure_code("INVALID_MCP_PROFILE", "invalid server profile"))?;
    let result = crate::mcp::client::call_tool_direct(&profile, string(&op["id"]), params)
        .map_err(|e| {
            let exit = e.exit_code.as_i32();
            let mut err = match exit {
                2 => usage(&e.code, &e.message),
                3 => invalid_code(&e.code, &e.message),
                4 => auth_err(&e.code, &e.message),
                5 => transient_err(&e.code, &e.message),
                6 => not_found_err(&e.code, &e.message),
                _ => failure_code(&e.code, &e.message),
            };
            if !e.recovery_hint.is_empty() {
                err = err.with_hint(&e.recovery_hint);
            }
            if !e.details.is_null() && e.details != json!({}) {
                err = err.with_details(e.details.clone());
            }
            err
        })?;
    for key in profile.header_env.values() {
        if let Ok(secret) = env::var(key)
            && !secret.is_empty()
            && result.to_string().contains(&secret)
        {
            return Err(failure_code(
                "CREDENTIAL_ECHO_BLOCKED",
                "withheld response containing credentials",
            ));
        }
    }
    Ok(result
        .get("structuredContent")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or(result))
}
