use super::*;
use std::process::{Command, Stdio};

pub(super) fn plan(doc: &Value, file: Option<&Path>) -> Result<Value> {
    let mut seen = BTreeSet::new();
    let commands = doc["commands"].as_array().context("missing commands")?;
    let mut rows = vec![];
    if let Some(input) = file {
        let raw = document(input)?;
        let unsupported = doc["unsupported_operations"].as_array();
        for entry in raw.as_array().context("expected inventory array")? {
            let id = entry["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("missing inventory id")?;
            ensure!(seen.insert(id.to_string()), "duplicate inventory id");
            let status = if let Some(cmd) = entry["command"].as_str() {
                ensure!(
                    commands.iter().any(|op| op["command"] == cmd),
                    "unknown inventory command {cmd}"
                );
                "mapped"
            } else {
                "gap"
            };
            let mut row = json!({"id":id,"command":entry["command"],"status":status});
            if status == "gap"
                && let Some(reason) = unsupported
                    .and_then(|arr| arr.iter().find(|u| u["id"] == id))
                    .and_then(|u| u["reason"].as_str())
            {
                row["reason"] = json!(reason);
            }
            rows.push(row);
        }
    }
    for op in commands {
        if !rows.iter().any(|r| r["command"] == op["command"]) {
            ensure!(
                file.is_none(),
                "inventory does not include {}",
                op["command"]
            );
            rows.push(json!({"id":op["command"],"command":op["command"],"status":"mapped"}));
        }
    }
    if let Some(unsupported) = doc["unsupported_operations"].as_array() {
        for item in unsupported {
            let id = item["id"].as_str().unwrap_or("unsupported");
            if seen.insert(id.to_string()) {
                rows.push(json!({
                    "id": id,
                    "command": null,
                    "status": "gap",
                    "reason": item["reason"],
                }));
            }
        }
    }
    Ok(
        json!({"capabilities":rows,"scope":if file.is_some(){"reviewed inventory"}else{"generated catalog"}}),
    )
}

fn matches_expected(value: &Value, expected: &Value) -> bool {
    if let Some(obj) = expected.as_object() {
        return value.is_object()
            && obj
                .iter()
                .all(|(k, v)| value.get(k).is_some_and(|got| matches_expected(got, v)));
    }
    value == expected
}

pub(super) fn verify(
    bin: &Path,
    output: &Path,
    inventory: &Path,
    mut report: Value,
    strict: bool,
) -> Result<usize> {
    let checks = document(inventory)?;
    let mut count = 0;
    let mut failed = false;
    let rows = report["capabilities"]
        .as_array_mut()
        .context("missing plan")?;
    for (row, entry) in rows
        .iter_mut()
        .zip(checks.as_array().context("expected inventory")?)
    {
        ensure!(
            entry["id"] == row["id"] && entry["command"] == row["command"],
            "inventory changed"
        );
        let Some(cmd) = row["command"].as_str() else {
            continue;
        };
        let Some(check) = entry.get("check") else {
            continue;
        };
        let expect = check.get("expect").context("missing check.expect")?;
        ensure!(
            !expect.is_null() && expect != &json!({}),
            "supply a concrete expected result"
        );
        let mut action = Command::new(bin);
        action
            .args(cmd.split(' '))
            .args([
                "--json",
                "--params",
                &check.get("params").unwrap_or(&json!({})).to_string(),
            ])
            .stdin(Stdio::null());
        if let Some(url) = check["base_url"].as_str() {
            action.arg("--base-url").arg(url).arg("--trust-base-url");
        }
        // Only a reviewed inventory entry may authorize a check that writes.
        if check["confirm"] == true {
            action.arg("--yes");
        }
        if let Some(key) = check["auth_env"].as_str() {
            action.arg("--auth-env").arg(key);
        }
        let result = run_with_timeout(
            &mut action,
            Duration::from_secs(3605),
            16 * 1024 * 1024,
            4096,
        )?;
        ensure!(
            !result.timed_out && result.stdout.len() <= 16 * 1024 * 1024,
            "incomplete verification output"
        );
        if result.status.success()
            && serde_json::from_slice::<Value>(&result.stdout)
                .is_ok_and(|v| matches_expected(&v, expect))
        {
            count += 1;
            row["status"] = json!("verified");
        } else {
            failed = true;
            row["status"] = json!("failed");
        }
    }
    let total = rows.len();
    report["verified"] = json!(count);
    crate::core::storage::atomic_write_bytes(
        &output.join("coverage.json"),
        &serde_json::to_vec_pretty(&report)?,
        false,
    )
    .map_err(|_| anyhow::anyhow!("cannot update coverage"))?;
    ensure!(
        !failed && (!strict || count == total),
        "verification incomplete ({count}/{total}). Review coverage.json. Installation skipped"
    );
    Ok(count)
}
