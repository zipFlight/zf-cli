// SPDX-License-Identifier: AGPL-3.0-or-later
//! ZipFlight's MCP server: the telemetry tools of `tools.rs` over the Model Context Protocol,
//! on standard input and output. `zf mcp-serve <library>` runs it.
//!
//! It is the protocol's small core written out by hand (JSON-RPC 2.0, one message a line:
//! `initialize`, `ping`, `tools/list`, `tools/call`), which is all a tool server needs and
//! keeps a protocol library out of the build. It opens no catalog, so it runs beside the
//! app and on a library mounted read-only.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::Path;

use serde_json::{Value, json};

use super::data::FlightData;
use super::tools;

const PROTOCOL: &str = "2025-06-18";

fn tool_list() -> Value {
    let tools: Vec<Value> = tools::catalog()
        .into_iter()
        .map(|(name, description, mut schema)| {
            schema["properties"]["flight_id"] = json!({"type": "string", "description": "The id of the flight, as given in the request."});
            let mut required = vec![json!("flight_id")];
            required.extend(schema["required"].as_array().cloned().unwrap_or_default());
            schema["required"] = json!(required);
            json!({"name": name, "description": description, "inputSchema": schema,
                "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}})
        })
        .collect();
    json!({"tools": tools})
}

/// Answers one request; `None` for a notification, which gets no answer.
fn answer(
    library: &Path,
    open: &mut HashMap<String, FlightData>,
    message: &Value,
) -> Option<Value> {
    let id = message.get("id").cloned()?;
    let method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL),
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": "zipflight", "title": "ZipFlight telemetry", "version": env!("CARGO_PKG_VERSION")},
            "instructions": "Read-only telemetry of the flights in a ZipFlight library. Every tool takes the flight's id. Answers are statistics, not raw logs: times are seconds since the log started.",
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(tool_list()),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let outcome = (|| {
                let flight_id = args
                    .get("flight_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| crate::StoreError::Invalid("`flight_id` is missing".into()))?
                    .to_string();
                if !open.contains_key(&flight_id) {
                    let flight = FlightData::find(library, &flight_id)?;
                    open.insert(flight_id.clone(), flight);
                }
                tools::call(&open[&flight_id], name, &args)
            })();
            // A tool that fails is still an answer: the model reads the reason and tries again.
            Ok(match outcome {
                Ok(value) => {
                    json!({"content": [{"type": "text", "text": value.to_string()}], "isError": false})
                }
                Err(err) => {
                    json!({"content": [{"type": "text", "text": err.to_string()}], "isError": true})
                }
            })
        }
        other => Err(json!({"code": -32601, "message": format!("method not found: {other}")})),
    };
    Some(match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
    })
}

/// Serves until the input ends.
pub fn serve(library: &Path, input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
    let mut open = HashMap::new();
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(message) => answer(library, &mut open, &message),
            Err(err) => Some(
                json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("parse error: {err}")}}),
            ),
        };
        if let Some(reply) = reply {
            writeln!(output, "{reply}")?;
            output.flush()?;
        }
    }
    Ok(())
}
