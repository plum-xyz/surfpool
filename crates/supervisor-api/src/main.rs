use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use actix_web::{
    App, HttpResponse, HttpServer, Responder,
    middleware::Logger,
    web::{self, Data},
};
use reqwest::Client;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

mod state;
mod surfnet;

use state::{SurfnetEntry, default_registry_path, load_registry, map_to_registry, save_registry};
use surfnet::{CreateSurfnetRequest, RpcProxyRequest};

#[derive(Clone)]
struct AppState {
    client: Client,
    surfpool_bin: String,
    registry_path: PathBuf,
    surfnets: Arc<RwLock<HashMap<u16, SurfnetEntry>>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerConfig {
    bind: String,
    tls_cert_pem: String,
    tls_key_pem: String,
    /// If true, allow starting without TLS (HTTP). Default false.
    #[serde(default)]
    allow_http: bool,
    /// Path to `surfpool` binary. Default "surfpool".
    #[serde(default = "default_surfpool_bin")]
    surfpool_bin: String,
}

fn default_surfpool_bin() -> String {
    "surfpool".to_string()
}

fn load_config() -> Result<ServerConfig, String> {
    let bind = std::env::var("SURFPOOL_SUPERVISOR_BIND").unwrap_or_else(|_| "127.0.0.1:3443".to_string());
    let tls_cert_pem = std::env::var("SURFPOOL_SUPERVISOR_TLS_CERT_PEM").unwrap_or_default();
    let tls_key_pem = std::env::var("SURFPOOL_SUPERVISOR_TLS_KEY_PEM").unwrap_or_default();
    let allow_http = std::env::var("SURFPOOL_SUPERVISOR_ALLOW_HTTP")
        .ok()
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let surfpool_bin = std::env::var("SURFPOOL_BIN").unwrap_or_else(|_| default_surfpool_bin());
    Ok(ServerConfig {
        bind,
        tls_cert_pem,
        tls_key_pem,
        allow_http,
        surfpool_bin,
    })
}

fn load_rustls_config(cert_pem_path: &str, key_pem_path: &str) -> Result<rustls::ServerConfig, String> {
    let cert_pem = fs::read(cert_pem_path).map_err(|e| format!("Failed to read cert PEM: {e}"))?;
    let key_pem = fs::read(key_pem_path).map_err(|e| format!("Failed to read key PEM: {e}"))?;

    let mut cert_reader = std::io::BufReader::new(cert_pem.as_slice());
    let mut key_reader = std::io::BufReader::new(key_pem.as_slice());

    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("Failed to parse cert PEM: {e}"))?;

    let key = rustls_pemfile::private_key(&mut key_reader)
        .map_err(|e| format!("Failed to parse key PEM: {e}"))?
        .ok_or_else(|| "No private key found in key PEM".to_string())?;

    let key: PrivateKeyDer<'static> = key.into();

    rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("Failed to build rustls config: {e}"))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HealthResponse {
    ok: bool,
}

async fn health() -> impl Responder {
    HttpResponse::Ok().json(HealthResponse { ok: true })
}

async fn list_surfnets(state: Data<AppState>) -> impl Responder {
    let surfnets = state.surfnets.read().await;
    let mut list: Vec<_> = surfnets.values().cloned().collect();
    list.sort_by_key(|e| e.surfnet_id);
    HttpResponse::Ok().json(serde_json::json!({ "surfnets": list }))
}

async fn get_surfnet(state: Data<AppState>, path: web::Path<u16>) -> impl Responder {
    let surfnet_id = path.into_inner();
    let surfnets = state.surfnets.read().await;
    let Some(entry) = surfnets.get(&surfnet_id) else {
        return HttpResponse::NotFound().json(serde_json::json!({ "error": "unknown surfnet_id" }));
    };
    HttpResponse::Ok().json(entry)
}

async fn create_surfnet(state: Data<AppState>, body: web::Json<CreateSurfnetRequest>) -> impl Responder {
    let mut map = state.surfnets.write().await;

    let (surfnet_id, rpc_port, ws_port) = if let Some(id) = body.surfnet_id {
        if map.contains_key(&id) {
            return HttpResponse::BadRequest().json(serde_json::json!({
                "error": format!("surfnet_id {} already exists in registry", id)
            }));
        }
        match surfnet::compute_ports(id) {
            Ok((rpc, ws)) => (id, rpc, ws),
            Err(e) => return HttpResponse::BadRequest().json(serde_json::json!({ "error": e })),
        }
    } else {
        match surfnet::allocate_surfnet_id(&map) {
            Ok(v) => v,
            Err(e) => return HttpResponse::InternalServerError().json(serde_json::json!({ "error": e })),
        }
    };

    let res = match surfnet::spawn_persistent_surfnet(
        &state.client,
        &state.surfpool_bin,
        surfnet_id,
        rpc_port,
        ws_port,
    )
    .await
    {
        Ok(r) => r,
        Err(e) => return HttpResponse::InternalServerError().json(serde_json::json!({ "error": e })),
    };

    map.insert(surfnet_id, surfnet::make_entry(surfnet_id, rpc_port, ws_port));

    // Persist best-effort
    let _ = save_registry(&state.registry_path, &map_to_registry(&map));

    HttpResponse::Ok().json(res)
}

async fn stop_surfnet_handler(state: Data<AppState>, path: web::Path<u16>) -> impl Responder {
    let surfnet_id = path.into_inner();
    let mut map = state.surfnets.write().await;
    let Some(entry) = map.get(&surfnet_id).cloned() else {
        return HttpResponse::NotFound().json(serde_json::json!({ "error": "unknown surfnet_id" }));
    };

    let _ = surfnet::stop_surfnet(&state.client, entry.rpc_port).await;
    map.remove(&surfnet_id);
    let _ = save_registry(&state.registry_path, &map_to_registry(&map));
    HttpResponse::Ok().json(serde_json::json!({ "success": true, "surfnet_id": surfnet_id }))
}

async fn rpc_proxy(state: Data<AppState>, path: web::Path<u16>, body: web::Json<RpcProxyRequest>) -> impl Responder {
    let surfnet_id = path.into_inner();
    let map = state.surfnets.read().await;
    let Some(entry) = map.get(&surfnet_id) else {
        return HttpResponse::NotFound().json(serde_json::json!({ "error": "unknown surfnet_id" }));
    };
    let endpoint = format!("http://127.0.0.1:{}", entry.rpc_port);
    let params = surfnet::normalize_jsonrpc_params(body.params.clone());
    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": body.method,
        "params": params
    });
    match state.client.post(endpoint).json(&req).send().await {
        Ok(resp) => match resp.json::<serde_json::Value>().await {
            Ok(v) => HttpResponse::Ok().json(v),
            Err(e) => HttpResponse::BadGateway().json(serde_json::json!({ "error": format!("bad JSON response: {e}") })),
        },
        Err(e) => HttpResponse::BadGateway().json(serde_json::json!({ "error": format!("rpc request failed: {e}") })),
    }
}

async fn async_main() -> std::io::Result<()> {
    // In Rust 2024, mutating process-wide environment is `unsafe` because it can race with other threads.
    // We only set a default if it's missing.
    if std::env::var("RUST_LOG").is_err() {
        unsafe {
            std::env::set_var("RUST_LOG", "info");
        }
    }
    env_logger::init();

    let cfg = load_config().map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;

    let registry_path = default_registry_path();
    let registry_file = load_registry(&registry_path);
    let mut map: HashMap<u16, SurfnetEntry> = registry_file
        .surfnets
        .into_iter()
        .map(|e| (e.surfnet_id, e))
        .collect();

    let client = Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;

    // prune dead surfnets on startup (best-effort)
    {
        let mut keep: HashMap<u16, SurfnetEntry> = HashMap::new();
        for (id, entry) in map.into_iter() {
            if surfnet::is_surfnet_healthy(&client, entry.rpc_port).await {
                keep.insert(id, entry);
            }
        }
        map = keep;
        let _ = save_registry(&registry_path, &map_to_registry(&map));
    }

    let state = AppState {
        client,
        surfpool_bin: cfg.surfpool_bin.clone(),
        registry_path: registry_path.clone(),
        surfnets: Arc::new(RwLock::new(map)),
    };

    let server = HttpServer::new(move || {
        App::new()
            .wrap(Logger::default())
            .app_data(Data::new(state.clone()))
            .route("/health", web::get().to(health))
            .service(
                web::scope("/v1")
                    .route("/surfnets", web::get().to(list_surfnets))
                    .route("/surfnets", web::post().to(create_surfnet))
                    .route("/surfnets/{id}", web::get().to(get_surfnet))
                    .route("/surfnets/{id}/stop", web::post().to(stop_surfnet_handler))
                    .route("/surfnets/{id}/rpc", web::post().to(rpc_proxy)),
            )
    });

    if !cfg.tls_cert_pem.is_empty() && !cfg.tls_key_pem.is_empty() {
        let rustls_cfg = load_rustls_config(&cfg.tls_cert_pem, &cfg.tls_key_pem)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        server.bind_rustls_0_23(cfg.bind, rustls_cfg)?.run().await
    } else if cfg.allow_http {
        server.bind(cfg.bind)?.run().await
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::Other,
            "TLS is required. Set SURFPOOL_SUPERVISOR_TLS_CERT_PEM and SURFPOOL_SUPERVISOR_TLS_KEY_PEM (or set SURFPOOL_SUPERVISOR_ALLOW_HTTP=true).",
        ))
    }
}

fn main() -> std::io::Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
    rt.block_on(async_main())
}


