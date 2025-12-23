use std::{
    collections::HashMap,
    net::TcpListener,
    process::Command,
    time::{Duration, Instant},
};

use reqwest::Client;
use serde::{Deserialize, Serialize};
use surfpool_types::DEFAULT_RPC_PORT;

use crate::state::{SurfnetEntry, now_ms};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSurfnetRequest {
    /// If set, try to allocate this surfnet_id (must match the port scheme).
    pub surfnet_id: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSurfnetResponse {
    pub surfnet_id: u16,
    pub rpc_port: u16,
    pub ws_port: u16,
    pub surfnet_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcProxyRequest {
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

fn is_port_available(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

pub fn compute_ports(surfnet_id: u16) -> Result<(u16, u16), String> {
    let rpc_port = DEFAULT_RPC_PORT + (surfnet_id * 10_000);
    let ws_port = rpc_port
        .checked_sub(9)
        .ok_or_else(|| "Invalid ws port computed".to_string())?;
    Ok((rpc_port, ws_port))
}

pub fn allocate_surfnet_id(existing: &HashMap<u16, SurfnetEntry>) -> Result<(u16, u16, u16), String> {
    let mut surfnet_id: u16 = 0;
    while surfnet_id.checked_add(1).is_some() {
        if existing.contains_key(&surfnet_id) {
            surfnet_id += 1;
            continue;
        }
        let (rpc_port, ws_port) = compute_ports(surfnet_id)?;
        if is_port_available(rpc_port) && is_port_available(ws_port) {
            return Ok((surfnet_id, rpc_port, ws_port));
        }
        surfnet_id += 1;
    }
    Err("No available surfnet ports found.".to_string())
}

pub async fn wait_for_rpc_ready(client: &Client, rpc_port: u16, timeout: Duration) -> Result<(), String> {
    let endpoint = format!("http://127.0.0.1:{rpc_port}");
    let start = Instant::now();
    while start.elapsed() < timeout {
        let payload = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "getHealth",
            "params": []
        });
        match client.post(&endpoint).json(&payload).send().await {
            Ok(resp) if resp.status().is_success() => return Ok(()),
            _ => {}
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    Err(format!("Timed out waiting for surfnet RPC at {endpoint}"))
}

pub async fn is_surfnet_healthy(client: &Client, rpc_port: u16) -> bool {
    let endpoint = format!("http://127.0.0.1:{rpc_port}");
    let payload = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "getHealth",
        "params": []
    });
    client
        .post(&endpoint)
        .json(&payload)
        .send()
        .await
        .map(|resp| resp.status().is_success())
        .unwrap_or(false)
}

/// Spawn a persistent surfnet as an OS process.
///
/// This uses `surfpool start --daemon` so the child will detach from this supervisor.
pub async fn spawn_persistent_surfnet(
    client: &Client,
    surfpool_bin: &str,
    surfnet_id: u16,
    rpc_port: u16,
    ws_port: u16,
) -> Result<CreateSurfnetResponse, String> {
    let mut cmd = Command::new(surfpool_bin);
    cmd.arg("start")
        .arg("--port")
        .arg(rpc_port.to_string())
        .arg("--ws-port")
        .arg(ws_port.to_string())
        .arg("--no-deploy")
        .arg("--no-tui")
        .arg("--no-studio")
        .arg("--daemon");

    cmd.spawn()
        .map_err(|e| format!("Failed to spawn `{surfpool_bin}`: {e}"))?;

    wait_for_rpc_ready(client, rpc_port, Duration::from_secs(25)).await?;

    Ok(CreateSurfnetResponse {
        surfnet_id,
        rpc_port,
        ws_port,
        surfnet_url: format!("http://127.0.0.1:{rpc_port}"),
    })
}

pub fn make_entry(surfnet_id: u16, rpc_port: u16, ws_port: u16) -> SurfnetEntry {
    SurfnetEntry {
        surfnet_id,
        rpc_port,
        ws_port,
        created_at_ms: now_ms(),
    }
}

pub async fn stop_surfnet(client: &Client, rpc_port: u16) -> Result<(), String> {
    let endpoint = format!("http://127.0.0.1:{rpc_port}");
    let payload = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "exit",
        "params": []
    });
    let _ = client.post(&endpoint).json(&payload).send().await;

    // Wait until it stops responding (best-effort).
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        if !is_surfnet_healthy(client, rpc_port).await {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Ok(())
}

pub fn normalize_jsonrpc_params(params: serde_json::Value) -> serde_json::Value {
    // JSON-RPC `params` should be an array or object; null trips up some servers.
    if params.is_null() {
        serde_json::json!([])
    } else {
        params
    }
}


