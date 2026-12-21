//! RepoRadar 95 — servidor HTTP.
//!
//! Cada visitante se identifica con su propio token de GitHub (cabecera `Authorization`).
//! El servidor no guarda tokens: solo un hash SHA-256 como clave de una caché en memoria.
//! Con `REPORADAR_DB` guarda además los números diarios de cada repo (ver `history`).

mod demo;
mod github;
mod history;

use axum::{
    extract::{ConnectInfo, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use github::{Gh, GhError, Report};
use history::History;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::Path,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::Mutex;

const INDEX: &str = include_str!("../static/index.html");
/// Segundos entre dos lecturas automáticas para el historial. GitHub guarda 14 días, así que sobra.
const HISTORY_EVERY: u64 = 12 * 3600;

#[derive(Clone)]
struct Config {
    /// Segundos que se reutiliza un informe antes de volver a pedirlo a GitHub.
    ttl: Duration,
    /// Mínimo entre dos actualizaciones forzadas del mismo usuario.
    min_force: Duration,
    /// Hash de la clave que permite usar la sesión del `gh` CLI del servidor. `None` = modo apagado.
    local_key: Option<String>,
}

struct Entry {
    fetched: Instant,
    updated_at: u64,
    report: Arc<Report>,
    history: &'static str,
}

#[derive(Clone)]
struct AppState {
    cfg: Config,
    http: reqwest::Client,
    cache: Arc<Mutex<HashMap<String, Entry>>>,
    locks: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    /// `None` = este servidor no guarda historial.
    history: Option<History>,
}

#[derive(Serialize)]
struct StatsResponse {
    #[serde(flatten)]
    report: Arc<Report>,
    updated_at: u64,
    next_refresh_secs: u64,
    cached: bool,
    /// `off` = apagado, `ok` = esta lectura está guardada, `error` = no se pudo guardar.
    history: &'static str,
}

#[derive(Deserialize)]
struct StatsQuery {
    /// Texto y no `bool`: serde solo entiende `true`/`false` en la URL y rechazaría `?force=1`.
    force: Option<String>,
}

#[derive(Deserialize)]
struct HistoryQuery {
    /// Un solo repo, como `usuario/nombre`. Tiene prioridad sobre `filter`.
    repo: Option<String>,
    /// `all` (por defecto), `pub` o `priv`.
    filter: Option<String>,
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

fn gh_error(e: GhError) -> Response {
    let status = match e {
        GhError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
        GhError::RateLimited(_) => StatusCode::TOO_MANY_REQUESTS,
        GhError::Forbidden(_) | GhError::Other(_) => StatusCode::BAD_GATEWAY,
    };
    error(status, e.to_string())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

/// Clave aleatoria para el modo local. Se crea una nueva en cada arranque.
fn new_local_key() -> String {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).expect("el sistema no da números aleatorios");
    hex(&bytes)
}

/// El modo local abre los repos del dueño del servidor, así que exige venir de este equipo **y** traer
/// la clave impresa al arrancar. La IP sola no basta: un proxy en la misma máquina, que atiende a gente
/// de fuera, también se conecta desde 127.0.0.1.
fn check_local(cfg: &Config, headers: &HeaderMap, peer: SocketAddr) -> Result<(), &'static str> {
    let Some(expected) = &cfg.local_key else {
        return Err("el modo local está desactivado en este servidor");
    };
    if !peer.ip().is_loopback() {
        return Err("el modo local solo funciona desde este mismo equipo");
    }
    match headers.get("x-reporadar-key").and_then(|v| v.to_str().ok()) {
        Some(key) if hash(key) == *expected => Ok(()),
        _ => Err("para usar la sesión de gh, abre el enlace con clave que el servidor muestra al arrancar"),
    }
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
        check_local(&st.cfg, headers, peer).map_err(|m| error(StatusCode::FORBIDDEN, m))?;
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

/// Informe del dueño del token: el de la caché si aún vale o uno nuevo de GitHub, que pasa también al historial.
async fn read_report(st: &AppState, token: String, force: bool) -> Result<StatsResponse, GhError> {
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
        let keep = if force {
            age < st.cfg.min_force
        } else {
            age < st.cfg.ttl
        };
        if keep {
            return Ok(StatsResponse {
                report: e.report.clone(),
                updated_at: e.updated_at,
                next_refresh_secs: st.cfg.ttl.saturating_sub(age).as_secs(),
                cached: true,
                history: e.history,
            });
        }
    }

    let mut report = Gh::new(st.http.clone(), token).report().await?;
    let updated_at = now();
    if let Some(last) = st.cache.lock().await.get(&key) {
        keep_last_good(&mut report, last);
    }
    let report = Arc::new(report);
    let history = match &st.history {
        None => "off",
        Some(db) => match db.save(report.clone()).await {
            Ok(()) => "ok",
            Err(e) => {
                eprintln!("[reporadar95] no se pudo guardar el historial: {e}");
                "error"
            }
        },
    };
    let mut cache = st.cache.lock().await;
    cache.retain(|_, e| e.fetched.elapsed() < Duration::from_secs(3600));
    cache.insert(
        key,
        Entry {
            fetched: Instant::now(),
            updated_at,
            report: report.clone(),
            history,
        },
    );
    println!(
        "[reporadar95] informe actualizado: @{} ({} repos)",
        report.user.login,
        report.repos.len()
    );
    Ok(StatsResponse {
        report,
        updated_at,
        next_refresh_secs: st.cfg.ttl.as_secs(),
        cached: false,
        history,
    })
}

async fn stats(
    State(st): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(q): Query<StatsQuery>,
    headers: HeaderMap,
) -> Response {
    let force = matches!(q.force.as_deref(), Some("1" | "true"));
    match resolve_auth(&st, &headers, peer).await {
        Ok(Auth::Demo) => Json(StatsResponse {
            report: Arc::new(demo::report()),
            updated_at: now(),
            next_refresh_secs: st.cfg.ttl.as_secs(),
            cached: false,
            history: "ok",
        })
        .into_response(),
        Ok(Auth::Token(t)) => match read_report(&st, t, force).await {
            Ok(stats) => Json(stats).into_response(),
            Err(e) => gh_error(e),
        },
        Err(r) => r,
    }
}

/// Repos pedidos, y solo entre los que GitHub deja leer al dueño del informe: el historial de un repo
/// lo ve quien hoy puede ver su tráfico, y nadie más.
fn pick(report: &Report, q: &HistoryQuery) -> Vec<u64> {
    report
        .repos
        .iter()
        .filter(|r| r.readable())
        .filter(|r| match (&q.repo, q.filter.as_deref()) {
            (Some(name), _) => r.name == *name,
            (None, Some("pub")) => !r.private,
            (None, Some("priv")) => r.private,
            (None, _) => true,
        })
        .map(|r| r.id)
        .collect()
}

async fn history(
    State(st): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(q): Query<HistoryQuery>,
    headers: HeaderMap,
) -> Response {
    if !matches!(q.filter.as_deref(), None | Some("all" | "pub" | "priv")) {
        return error(
            StatusCode::BAD_REQUEST,
            "filter solo admite all, pub o priv",
        );
    }
    let (report, db) = match resolve_auth(&st, &headers, peer).await {
        Ok(Auth::Demo) => (Arc::new(demo::report()), None),
        Ok(Auth::Token(t)) => {
            let Some(db) = &st.history else {
                return error(StatusCode::NOT_FOUND, "este servidor no guarda historial");
            };
            match read_report(&st, t, false).await {
                Ok(stats) => (stats.report, Some(db)),
                Err(e) => return gh_error(e),
            }
        }
        Err(r) => return r,
    };
    let ids = pick(&report, &q);
    if q.repo.is_some() && ids.is_empty() {
        return error(
            StatusCode::NOT_FOUND,
            "no puedes ver el tráfico de ese repo",
        );
    }
    let days = match db {
        Some(db) => db.days(ids).await,
        None => Ok(demo::history(&ids)),
    };
    match days {
        Ok(days) => Json(json!({ "days": days })).into_response(),
        Err(e) => {
            eprintln!("[reporadar95] no se pudo leer el historial: {e}");
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "no se pudo leer el historial",
            )
        }
    }
}

/// Con la sesión de `gh` del dueño, el historial crece aunque nadie abra la página. Se mira la hora cada poco,
/// en vez de esperar 12 horas seguidas, porque un portátil suspendido no cuenta ese tiempo.
async fn keep_history(st: AppState) {
    let mut last = 0;
    loop {
        if now().saturating_sub(last) >= HISTORY_EVERY {
            let read = match gh_cli_token().await {
                Ok(t) => read_report(&st, t, false).await.map_err(|e| e.to_string()),
                Err(e) => Err(e),
            };
            match read {
                Ok(stats) if stats.history == "ok" => last = now(),
                Ok(_) => {}
                Err(e) => eprintln!("[reporadar95] falló la lectura automática: {e}"),
            }
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

/// Completa los repos que no se pudieron leer con los números de la última lectura buena.
fn keep_last_good(report: &mut Report, last: &Entry) {
    for repo in report.repos.iter_mut().filter(|r| r.failed) {
        let Some(old) = last.report.repos.iter().find(|r| r.id == repo.id) else {
            continue;
        };
        let mut filled = false;
        if repo.clones.is_none() && old.clones.is_some() {
            repo.clones = old.clones;
            repo.clone_uniques = old.clone_uniques;
            repo.clone_days = old.clone_days.clone();
            filled = true;
        }
        if repo.views.is_none() && old.views.is_some() {
            repo.views = old.views;
            repo.view_uniques = old.view_uniques;
            repo.view_days = old.view_days.clone();
            filled = true;
        }
        if filled {
            // Si aquellos números ya venían de antes, se conserva su fecha original.
            repo.stale_since = old.stale_since.or(Some(last.updated_at));
        }
    }
}

async fn config(
    State(st): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> impl IntoResponse {
    Json(json!({
        "local_gh": check_local(&st.cfg, &headers, peer).is_ok(),
        "ttl_secs": st.cfg.ttl.as_secs(),
        "max_repos": github::MAX_REPOS,
        "history": st.history.is_some(),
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

/// Abre el historial o termina: arrancar sin él cuando se ha pedido sería perder días sin avisar.
fn open_history(path: &Path) -> History {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.into());
    let db = History::open(&path).unwrap_or_else(|e| {
        eprintln!(
            "[reporadar95] no se pudo abrir el historial en {}: {e}",
            path.display()
        );
        std::process::exit(1);
    });
    println!("[reporadar95] historial activado: {}", path.display());
    db
}

#[tokio::main]
async fn main() {
    let addr: SocketAddr = std::env::var("REPORADAR_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:7095".into())
        .parse()
        .expect("REPORADAR_ADDR no es una dirección válida (ej. 0.0.0.0:7095)");

    let local_key = env_flag("REPORADAR_LOCAL_GH").then(new_local_key);
    let state = AppState {
        cfg: Config {
            // GitHub solo renueva el tráfico cada hora: leer más a menudo gasta límite sin dar datos nuevos.
            ttl: env_secs("REPORADAR_TTL_SECS", 900),
            min_force: env_secs("REPORADAR_MIN_FORCE_SECS", 20),
            local_key: local_key.as_deref().map(hash),
        },
        http: reqwest::Client::builder()
            .user_agent(concat!("reporadar95/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(20))
            .build()
            .expect("cliente HTTP"),
        cache: Default::default(),
        locks: Default::default(),
        history: std::env::var_os("REPORADAR_DB")
            .filter(|path| !path.is_empty())
            .map(|path| open_history(Path::new(&path))),
    };

    let app = Router::new()
        .route("/", get(index))
        .route("/healthz", get(health))
        .route("/api/config", get(config))
        .route("/api/stats", get(stats))
        .route("/api/history", get(history))
        .with_state(state.clone());

    println!("[reporadar95] escuchando en http://{addr}");
    if let Some(key) = local_key {
        let mut link = addr;
        if addr.ip().is_unspecified() {
            link.set_ip(match addr.ip() {
                IpAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
                IpAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
            });
        }
        println!(
            "[reporadar95] modo local con gh activado; ábrelo en este equipo con este enlace:"
        );
        println!("[reporadar95]   http://{link}/?key={key}");
    }
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("no se pudo abrir el puerto");
    if state.cfg.local_key.is_some() && state.history.is_some() {
        tokio::spawn(keep_history(state));
    }
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use github::Repo;

    #[test]
    fn history_is_only_for_repos_you_can_read() {
        let repo = |id, name: &str, private, clones, no_access| Repo {
            id,
            name: name.into(),
            private,
            clones,
            no_access,
            ..Default::default()
        };
        let report = Report {
            repos: vec![
                repo(1, "yo/publico", false, Some(5), false),
                repo(2, "yo/privado", true, Some(0), false),
                repo(3, "yo/sin-permiso", false, None, true),
                repo(4, "yo/sin-leer", false, None, false),
            ],
            ..Default::default()
        };
        let ask = |repo: Option<&str>, filter: Option<&str>| {
            let q = HistoryQuery {
                repo: repo.map(Into::into),
                filter: filter.map(Into::into),
            };
            pick(&report, &q)
        };
        assert_eq!(ask(None, None), [1, 2]);
        assert_eq!(ask(None, Some("pub")), [1]);
        assert_eq!(ask(None, Some("priv")), [2]);
        assert_eq!(ask(Some("yo/privado"), Some("pub")), [2]);
        for hidden in ["yo/sin-permiso", "yo/sin-leer", "otra/persona", ""] {
            assert!(ask(Some(hidden), None).is_empty(), "{hidden}");
        }
    }
}
