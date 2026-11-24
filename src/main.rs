#[cfg(target_os = "macos")]
mod app;
mod config;
mod ipc;
mod layout;
mod mcp;
mod model;

use serde_json::{Value, json};

fn help() {
    println!(
        "Murmur {} — macOS expanding-grid window manager\n\n  open -a Murmur                 Start the menu-bar app\n  murmur status [--titles]       Inspect managed windows\n  murmur command '<json>'       Run a window command\n  murmur retile                  Reapply the layout\n  murmur config path             Locate config.toml\n  murmur config defaults         Print default TOML\n  murmur config validate FILE    Validate a TOML file without saving\n  murmur mcp                     Run a local MCP server over stdio",
        env!("CARGO_PKG_VERSION")
    );
}
fn print_value(v: Value) -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?
    );
    Ok(())
}
fn run() -> Result<(), String> {
    let args = std::env::args()
        .skip(1)
        .filter(|s| !s.starts_with("-psn_"))
        .collect::<Vec<_>>();
    let parts = args.iter().map(String::as_str).collect::<Vec<_>>();
    match parts.as_slice() {
        #[cfg(target_os = "macos")]
        [] | ["run"] => app::run(),
        ["mcp"] => mcp::run().map_err(|e| e.to_string()),
        ["status"] | ["status", "--titles"] => print_value(ipc::call(
            "status",
            json!({"include_titles":parts.len()==2}),
        )?),
        ["retile"] => print_value(ipc::call("command", json!({"action":"retile"}))?),
        ["command", data] => print_value(ipc::call(
            "command",
            serde_json::from_str(data).map_err(|e| e.to_string())?,
        )?),
        ["config", "path"] => {
            println!("{}", config::config_path().display());
            Ok(())
        }
        ["config", "defaults"] => {
            print!(
                "{}",
                toml::to_string_pretty(&config::Config::default()).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        ["config", "validate", path] => {
            config::parse(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)?;
            println!("Config is valid");
            Ok(())
        }
        ["-V"] | ["--version"] => {
            println!("murmur {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        ["-h"] | ["--help"] => {
            help();
            Ok(())
        }
        _ => Err("unknown command (try --help)".into()),
    }
}
fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("murmur: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
