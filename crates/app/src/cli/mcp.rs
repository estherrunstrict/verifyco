//! Local stdio Model Context Protocol (MCP) bridge (`verify mcp`) forwarding newline-delimited
//! JSON-RPC 2.0 messages between stdin/stdout and a remote FairProve Streamable HTTP MCP server.

use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use std::time::Duration;

use clap::Args;
use reqwest::Client;

pub const DEFAULT_REMOTE_MCP_URL: &str = "https://app.fairprove.com/mcp";

#[derive(Debug, Args)]
pub struct McpArgs {
    /// Remote Streamable HTTP MCP endpoint URL.
    #[arg(long, env = "FAIRPROVE_MCP_URL", default_value = DEFAULT_REMOTE_MCP_URL)]
    pub remote: String,

    /// Optional X-Agent-Id header attached to forwarded MCP calls.
    #[arg(long, env = "FAIRPROVE_AGENT_ID", default_value = "verify-cli-stdio")]
    pub agent_id: String,
}

pub async fn run(args: McpArgs) -> ExitCode {
    let client = match Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            let _ = writeln!(
                io::stderr(),
                "verify mcp: failed to init HTTP client: {err}"
            );
            return ExitCode::FAILURE;
        }
    };

    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(err) => {
                let _ = writeln!(io::stderr(), "verify mcp: stdin read error: {err}");
                return ExitCode::FAILURE;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let resp = match client
            .post(&args.remote)
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .header("x-agent-id", &args.agent_id)
            .body(trimmed.to_owned())
            .send()
            .await
        {
            Ok(r) => r,
            Err(err) => {
                let fallback = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": {
                        "code": -32603,
                        "message": format!("remote MCP transport error: {}", err.without_url())
                    }
                });
                let _ = writeln!(stdout, "{fallback}");
                let _ = stdout.flush();
                continue;
            }
        };

        if resp.status().as_u16() == 202 {
            // Notification acknowledged; stdio MCP writes no reply frame for notifications.
            continue;
        }

        if let Ok(text) = resp.text().await {
            let one_line = text.trim();
            if !one_line.is_empty() {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(one_line)
                    && let Ok(compact) = serde_json::to_string(&val)
                {
                    let _ = writeln!(stdout, "{compact}");
                } else {
                    let _ = writeln!(stdout, "{one_line}");
                }
                let _ = stdout.flush();
            }
        }
    }

    ExitCode::SUCCESS
}
