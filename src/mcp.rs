use crate::ipc;
use serde_json::{Value, json};
use std::io::{self, Write};

fn schema(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}
fn tools() -> Value {
    let win = json!({"type":"integer","minimum":1,"description":"Session window ID; omit to use the focused window."});
    let dir = json!({"type":"string","enum":["left","right","up","down"]});
    let tool = |name: &str, description: &str, input_schema: Value| json!({"name":name,"description":description,"inputSchema":input_schema});
    json!([
        tool(
            "status",
            "List connected display IDs and names, visible managed windows and groups. Window titles are off unless requested.",
            schema(json!({"include_titles":{"type":"boolean"}}), &[])
        ),
        tool(
            "focus_direction",
            "Focus the nearest managed window in a direction.",
            schema(json!({"direction":dir,"window":win}), &["direction"])
        ),
        tool(
            "focus_window",
            "Focus a visible managed window by ID.",
            schema(json!({"window":win}), &["window"])
        ),
        tool(
            "move_window",
            "Swap with the neighboring tile in the same group.",
            schema(json!({"direction":dir,"window":win}), &["direction"])
        ),
        tool(
            "toggle_float",
            "Detach a window from tiling or return it to its group.",
            schema(json!({"window":win}), &[])
        ),
        tool(
            "send_to_group",
            "Tile a window in the neighboring group on the same desktop and display.",
            schema(json!({"direction":dir,"window":win}), &["direction"])
        ),
        tool(
            "send_to_group_id",
            "Tile a window in a visible group by the group object from status.",
            schema(
                json!({"group":{"type":"object","properties":{"display":{"type":"integer","minimum":1},"id":{"type":"integer","minimum":0}},"required":["display","id"],"additionalProperties":false},"window":win}),
                &["group"]
            )
        ),
        tool(
            "send_to_display",
            "Move to the desktop currently visible on another display. Pass a display ID or a target name/alias, or omit both for the configured target or next display.",
            schema(
                json!({"window":win,"display":{"type":"integer","minimum":1},"target":{"type":"string","minLength":1}}),
                &[]
            )
        ),
        tool(
            "new_group",
            "Move a window into a new group on the same display.",
            schema(json!({"window":win}), &[])
        ),
        tool(
            "set_layout",
            "Change a group to grid, horizontal, vertical, mixed, or stacked, and retile.",
            schema(
                json!({"window":win,"layout":{"type":"string","enum":["grid","horizontal","vertical","mixed","stacked"]}}),
                &["layout"]
            )
        ),
        tool(
            "cycle_layout",
            "Cycle a group's split layouts, or leave its stack and restore the previous layout.",
            schema(json!({"window":win}), &[])
        ),
        tool(
            "toggle_stack",
            "Stack a group's windows, or restore its previous split layout.",
            schema(json!({"window":win}), &[])
        ),
        tool(
            "retile",
            "Reapply the current layout to visible groups.",
            schema(json!({}), &[])
        ),
        tool(
            "set_paused",
            "Pause or resume Murmur window actions and tiling.",
            schema(json!({"paused":{"type":"boolean"}}), &["paused"])
        ),
        tool(
            "config_read",
            "Read the current config file as TOML.",
            schema(json!({}), &[])
        ),
        tool(
            "set_gaps",
            "Persist one or both gaps in points without replacing the rest of the config. Set retile to true to apply to open windows immediately.",
            schema(
                json!({"gap":{"type":"number","minimum":0,"maximum":100},"outer_gap":{"type":"number","minimum":0,"maximum":100},"retile":{"type":"boolean"}}),
                &[]
            )
        ),
        tool(
            "config_write",
            "Validate and atomically replace the TOML config. Use expected_toml from config_read to avoid overwriting intervening changes. Call retile to reflow open windows immediately.",
            schema(
                json!({"toml":{"type":"string"},"expected_toml":{"type":"string"}}),
                &["toml"]
            )
        )
    ])
}

fn invoke(name: &str, mut args: Value) -> Result<Value, String> {
    if args.is_null() {
        args = json!({});
    }
    let obj = args.as_object_mut().ok_or("arguments must be an object")?;
    match name {
        "status" | "config_read" | "config_write" | "set_gaps" => ipc::call(name, args),
        "focus_direction" | "focus_window" | "move_window" | "toggle_float" | "send_to_group"
        | "send_to_group_id" | "send_to_display" | "new_group" | "set_layout" | "cycle_layout"
        | "toggle_stack" | "retile" | "set_paused" => {
            if obj.contains_key("action") {
                return Err("unexpected action argument".into());
            }
            obj.insert("action".into(), json!(name));
            ipc::call("command", args)
        }
        _ => Err(format!("unknown tool {name}")),
    }
}

fn handle(req: Value, invoke: impl FnOnce(&str, Value) -> Result<Value, String>) -> Option<Value> {
    fn error(id: Value, code: i64, message: &str) -> Value {
        json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
    }
    let method = req["method"].as_str();
    if req["jsonrpc"] != "2.0"
        || method.is_none()
        || req
            .get("id")
            .is_some_and(|id| !(id.is_string() || id.is_number() || id.is_null()))
    {
        return Some(error(Value::Null, -32600, "Invalid request"));
    }
    let id = req.get("id")?.clone();
    let result = match method? {
        "initialize" => {
            let version = req["params"]["protocolVersion"]
                .as_str()
                .unwrap_or_default();
            let version = match version {
                "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25" => version,
                _ => "2025-11-25",
            };
            json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"murmur","version":env!("CARGO_PKG_VERSION")},"instructions":"Control the local Murmur menu-bar app. Run status to get live display, window, and group IDs. Sending to a display moves to its currently visible Space; sending to an inactive Space is not supported."})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":tools()}),
        "tools/call" => {
            let Some(name) = req["params"]["name"].as_str() else {
                return Some(error(id, -32602, "missing tool name"));
            };
            let (is_error, text) = match invoke(name, req["params"]["arguments"].clone()) {
                Ok(v) => (false, v.to_string()),
                Err(e) => (true, e),
            };
            json!({"isError":is_error,"content":[{"type":"text","text":text}]})
        }
        _ => return Some(error(id, -32601, "Method not found")),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}

pub fn run() -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut line = String::new();
    while ipc::line(&mut input, &mut line)? > 0 {
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str(&line) {
            Ok(req) => handle(req, invoke),
            Err(_) => Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            ),
        };
        if let Some(reply) = reply {
            serde_json::to_writer(&mut output, &reply)?;
            output.write_all(b"\n")?;
            output.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stdio_protocol_and_call() {
        let unused = |_: &str, _: Value| panic!("tool unexpectedly invoked");
        let hello = handle(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}),unused).unwrap();
        assert_eq!(hello["result"]["protocolVersion"], "2025-03-26");
        assert!(
            handle(
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                unused
            )
            .is_none()
        );
        let result = handle(json!({"jsonrpc":"2.0","id":"f","method":"tools/call","params":{"name":"toggle_float","arguments":{"window":123}}}), |name,args| {
            assert_eq!(name,"toggle_float"); assert_eq!(args["window"],123); Ok(json!({"ok":true}))
        }).unwrap();
        assert_eq!(result["result"]["isError"], false);
    }
}
