//! RepoRadar 95 — servidor HTTP.
//!
//! Cada visitante se identifica con su propio token de GitHub (cabecera `Authorization`).
//! El servidor no guarda tokens: solo un hash SHA-256 como clave de una caché en memoria.

mod demo;
mod github;

use axum::{
    extract::{ConnectInfo, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use github::{Gh, GhError, Report};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Mutex;

const INDEX: &str = include_str!("../static/index.html");

#[derive(Clone)]
struct Config {
    /// Segundos que se reutiliza un informe antes de volver a pedirlo a GitHub.
    ttl: Duration,
    /// Mínimo entre dos actualizaciones forzadas del mismo usuario.
    min_force: Duration,
    /// Permite usar la sesión del `gh` CLI del servidor, solo desde 127.0.0.1.
    local_gh: bool,
}

struct Entry {
    fetched: Instant,
    updated_at: u64,
    report: Arc<Report>,
}

#[derive(Clone)]
struct AppState {
    cfg: Config,
    http: reqwest::Client,
    cache: Arc<Mutex<HashMap<String, Entry>>>,
    locks: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
}

#[derive(Serialize)]
struct StatsResponse {
    #[serde(flatten)]
    report: Report,
    updated_at: u64,
    next_refresh_secs: u64,
    cached: bool,
}

#[derive(Deserialize)]
struct StatsQuery {
    #[serde(default)]
    force: bool,
}

fn env_flag(name: &str) -> bool {
    matches!(std::env::var(name).as_deref(), Ok("1" | "true" | "yes"))
}

fn env_secs(name: &str, default: u64) -> Duration {
    Duration::from_secs(
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default),
    )
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn error(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

fn hash(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

async fn gh_cli_token() -> Result<String, String> {
    let out = tokio::process::Command::new("gh")
        .args(["auth", "token"])
        .output()
        .await
        .map_err(|e| format!("no se pudo ejecutar gh: {e}"))?;
    if !out.status.success() {
        return Err("gh no tiene ninguna sesión iniciada".into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

enum Auth {
    Demo,
    Token(String),
}

async fn resolve_auth(
    st: &AppState,
    headers: &HeaderMap,
    peer: SocketAddr,
) -> Result<Auth, Response> {
    let mode = headers
        .get("x-reporadar-mode")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if mode == "demo" {
        return Ok(Auth::Demo);
    }
    if mode == "local" {
        if !st.cfg.local_gh {
            return Err(error(
                StatusCode::FORBIDDEN,
                "el modo local está desactivado en este servidor",
            ));
        }
        if !peer.ip().is_loopback() {
            return Err(error(
                StatusCode::FORBIDDEN,
                "el modo local solo funciona desde este mismo equipo",
            ));
        }
        return gh_cli_token()
            .await
            .map(Auth::Token)
            .map_err(|e| error(StatusCode::UNAUTHORIZED, e));
    }
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty() && t.len() < 512);
    match token {
        Some(t) => Ok(Auth::Token(t.to_string())),
        None => Err(error(StatusCode::UNAUTHORIZED, "falta el token de GitHub")),
    }
}

async fn stats(
    State(st): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(q): Query<StatsQuery>,
    headers: HeaderMap,
) -> Response {
    let token = match resolve_auth(&st, &headers, peer).await {
        Ok(Auth::Demo) => {
            return Json(StatsResponse {
                report: demo::report(),
                updated_at: now(),
                next_refresh_secs: st.cfg.ttl.as_secs(),
                cached: false,
            })
            .into_response()
        }
        Ok(Auth::Token(t)) => t,
        Err(r) => return r,
    };
    let key = hash(&token);

    // Un candado por usuario: si llegan dos peticiones a la vez, solo una va a GitHub.
    let lock = st
        .locks
        .lock()
        .await
        .entry(key.clone())
        .or_default()
        .clone();
    let _guard = lock.lock().await;

    if let Some(e) = st.cache.lock().await.get(&key) {
        let age = e.fetched.elapsed();
        let keep = if q.force {
            age < st.cfg.min_force
        } else {
            age < st.cfg.ttl
        };
        if keep {
            return Json(StatsResponse {
                report: (*e.report).clone(),
                updated_at: e.updated_at,
                next_refresh_secs: st.cfg.ttl.saturating_sub(age).as_secs(),
                cached: true,
            })
            .into_response();
        }
    }

    match Gh::new(st.http.clone(), token).report().await {
        Ok(report) => {
            let report = Arc::new(report);
            let updated_at = now();
            let mut cache = st.cache.lock().await;
            cache.retain(|_, e| e.fetched.elapsed() < Duration::from_secs(3600));
            cache.insert(
                key,
                Entry {
                    fetched: Instant::now(),
                    updated_at,
                    report: report.clone(),
                },
            );
            println!(
                "[reporadar95] informe actualizado: @{} ({} repos)",
                report.user.login,
                report.repos.len()
            );
            Json(StatsResponse {
                report: (*report).clone(),
                updated_at,
                next_refresh_secs: st.cfg.ttl.as_secs(),
                cached: false,
            })
            .into_response()
        }
        Err(GhError::Unauthorized(m)) => error(StatusCode::UNAUTHORIZED, m),
        Err(GhError::RateLimited(m)) => error(StatusCode::TOO_MANY_REQUESTS, m),
        Err(GhError::Other(m)) => error(StatusCode::BAD_GATEWAY, m),
    }
}

async fn config(
    State(st): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
) -> impl IntoResponse {
    Json(json!({
        "local_gh": st.cfg.local_gh && peer.ip().is_loopback(),
        "ttl_secs": st.cfg.ttl.as_secs(),
        "max_repos": github::MAX_REPOS,
    }))
}

async fn index() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::X_FRAME_OPTIONS, "DENY"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'self'; img-src 'self' https://avatars.githubusercontent.com data:; \
                 style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; connect-src 'self'",
            ),
        ],
        INDEX,
    )
}

async fn health() -> &'static str {
    "ok"
}

#[tokio::main]
async fn main() {
    let addr: SocketAddr = std::env::var("REPORADAR_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:7095".into())
        .parse()
        .expect("REPORADAR_ADDR no es una dirección válida (ej. 0.0.0.0:7095)");

    let state = AppState {
        cfg: Config {
            ttl: env_secs("REPORADAR_TTL_SECS", 120),
            min_force: env_secs("REPORADAR_MIN_FORCE_SECS", 20),
            local_gh: env_flag("REPORADAR_LOCAL_GH"),
        },
        http: reqwest::Client::builder()
            .user_agent(concat!("reporadar95/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(20))
            .build()
            .expect("cliente HTTP"),
        cache: Default::default(),
        locks: Default::default(),
    };

    let app = Router::new()
        .route("/", get(index))
        .route("/healthz", get(health))
        .route("/api/config", get(config))
        .route("/api/stats", get(stats))
        .with_state(state.clone());

    println!("[reporadar95] escuchando en http://{addr}");
    if state.cfg.local_gh {
        println!("[reporadar95] modo local con gh activado (solo desde 127.0.0.1)");
    }
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("no se pudo abrir el puerto");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .unwrap();
}
