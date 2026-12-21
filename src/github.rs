//! Cliente mínimo de la API REST de GitHub: usuario, repos con permiso de escritura y tráfico.

use futures::stream::{self, StreamExt};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const API: &str = "https://api.github.com";
/// Límite de repos que se consultan por usuario (cada repo cuesta 2 peticiones).
pub const MAX_REPOS: usize = 300;
const CONCURRENCY: usize = 8;
const LIMIT_MSG: &str = "límite de peticiones de GitHub agotado; espera un rato";

#[derive(Debug)]
pub enum GhError {
    /// Token ausente o caducado.
    Unauthorized(String),
    /// El token vale, pero no tiene permiso para este recurso.
    Forbidden(String),
    /// Límite de peticiones de GitHub agotado.
    RateLimited(String),
    Other(String),
}

impl std::fmt::Display for GhError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GhError::Unauthorized(m)
            | GhError::Forbidden(m)
            | GhError::RateLimited(m)
            | GhError::Other(m) => f.write_str(m),
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Day {
    pub timestamp: String,
    pub count: u64,
    pub uniques: u64,
}

#[derive(Clone, Serialize, Default)]
pub struct Repo {
    /// Id de GitHub: no cambia aunque el repo cambie de nombre. Es interno y no sale en la API.
    #[serde(skip)]
    pub id: u64,
    pub name: String,
    pub private: bool,
    pub fork: bool,
    pub owned: bool,
    /// `None` = no se sabe (sin acceso o lectura fallida). Nunca se sustituye por 0.
    pub clones: Option<u64>,
    pub clone_uniques: Option<u64>,
    pub views: Option<u64>,
    pub view_uniques: Option<u64>,
    pub clone_days: Vec<Day>,
    pub view_days: Vec<Day>,
    /// GitHub negó el acceso al tráfico (p. ej. token fine-grained sin "Administration: read").
    pub no_access: bool,
    /// La última lectura falló, entera o en parte (tiempo agotado, límite, error de GitHub).
    pub failed: bool,
    /// Si hay números de una lectura anterior, cuándo se hizo (segundos Unix).
    pub stale_since: Option<u64>,
}

impl Repo {
    /// GitHub ha dejado leer su tráfico con este token.
    pub fn readable(&self) -> bool {
        !self.no_access && (self.clones.is_some() || self.views.is_some())
    }
}

#[derive(Clone, Serialize, Default)]
pub struct User {
    pub login: String,
    pub name: Option<String>,
    pub avatar_url: String,
}

#[derive(Clone, Serialize, Default)]
pub struct Report {
    pub user: User,
    pub repos: Vec<Repo>,
    pub truncated: bool,
    pub rate_remaining: Option<u64>,
    pub demo: bool,
}

#[derive(Deserialize)]
struct RepoItem {
    id: u64,
    full_name: String,
    private: bool,
    fork: bool,
    owner: Owner,
    #[serde(default)]
    permissions: Option<Perms>,
}
#[derive(Deserialize)]
struct Owner {
    login: String,
}
#[derive(Deserialize, Default)]
struct Perms {
    #[serde(default)]
    admin: bool,
    #[serde(default)]
    push: bool,
}

pub struct Gh {
    http: Client,
    token: String,
}

impl Gh {
    pub fn new(http: Client, token: String) -> Self {
        Self { http, token }
    }

    async fn get(&self, path: &str) -> Result<(Value, Option<u64>), GhError> {
        let res = self
            .http
            .get(format!("{API}{path}"))
            .bearer_auth(&self.token)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .send()
            .await
            .map_err(|e| GhError::Other(format!("sin conexión con GitHub: {e}")))?;
        let remaining = res
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse().ok());
        let retry_after = res.headers().contains_key("retry-after");
        let status = res.status();
        let body = res.json::<Value>().await;
        if status.is_success() {
            // Una respuesta cortada a medias es un fallo, no un informe a cero.
            return body
                .map(|b| (b, remaining))
                .map_err(|e| GhError::Other(format!("respuesta incompleta de GitHub: {e}")));
        }
        let body = body.unwrap_or(Value::Null);
        let msg = body["message"].as_str().unwrap_or("");
        // GitHub usa 403 para "sin permiso" y también para sus límites (el horario y el secundario).
        let limited =
            remaining == Some(0) || retry_after || msg.to_ascii_lowercase().contains("rate limit");
        Err(match status {
            StatusCode::UNAUTHORIZED => GhError::Unauthorized("token inválido o caducado".into()),
            StatusCode::TOO_MANY_REQUESTS => GhError::RateLimited(LIMIT_MSG.into()),
            StatusCode::FORBIDDEN if limited => GhError::RateLimited(LIMIT_MSG.into()),
            StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => {
                GhError::Forbidden(format!("GitHub respondió {status}: {msg}"))
            }
            s => GhError::Other(format!("GitHub respondió {s}: {msg}")),
        })
    }

    pub async fn user(&self) -> Result<User, GhError> {
        let (u, _) = self.get("/user").await?;
        Ok(User {
            login: u["login"].as_str().unwrap_or("").into(),
            name: u["name"].as_str().map(String::from),
            avatar_url: u["avatar_url"].as_str().unwrap_or("").into(),
        })
    }

    /// Repos en los que el usuario puede escribir: son los únicos con estadísticas de tráfico.
    async fn writable_repos(&self) -> Result<(Vec<RepoItem>, bool), GhError> {
        let mut out = Vec::new();
        for page in 1.. {
            let path = format!(
                "/user/repos?per_page=100&page={page}&sort=pushed&affiliation=owner,collaborator,organization_member"
            );
            let (v, _) = self.get(&path).await?;
            let items: Vec<RepoItem> = serde_json::from_value(v).map_err(|e| {
                GhError::Other(format!(
                    "GitHub devolvió una lista de repos inesperada: {e}"
                ))
            })?;
            let n = items.len();
            out.extend(items.into_iter().filter(|r| {
                r.permissions
                    .as_ref()
                    .map(|p| p.push || p.admin)
                    .unwrap_or(false)
            }));
            if n < 100 {
                break;
            }
            if out.len() >= MAX_REPOS {
                out.truncate(MAX_REPOS);
                return Ok((out, true));
            }
        }
        Ok((out, false))
    }

    pub async fn report(&self) -> Result<Report, GhError> {
        let user = self.user().await?;
        let (items, truncated) = self.writable_repos().await?;
        let login = user.login.clone();

        let results: Vec<(Repo, Option<u64>)> = stream::iter(items)
            .map(|it| {
                let login = login.clone();
                async move {
                    let (cpath, vpath) = (
                        format!("/repos/{}/traffic/clones", it.full_name),
                        format!("/repos/{}/traffic/views", it.full_name),
                    );
                    let (c, v) = tokio::join!(self.get(&cpath), self.get(&vpath));
                    let rate = c.as_ref().ok().and_then(|x| x.1);
                    let denied = |r: &Result<_, GhError>| matches!(r, Err(GhError::Forbidden(_)));
                    let no_access = denied(&c) || denied(&v);
                    let failed = !no_access && (c.is_err() || v.is_err());
                    let c = c.map(|x| x.0).unwrap_or(Value::Null);
                    let v = v.map(|x| x.0).unwrap_or(Value::Null);
                    let repo = Repo {
                        id: it.id,
                        owned: it.owner.login.eq_ignore_ascii_case(&login),
                        name: it.full_name,
                        private: it.private,
                        fork: it.fork,
                        clones: c["count"].as_u64(),
                        clone_uniques: c["uniques"].as_u64(),
                        views: v["count"].as_u64(),
                        view_uniques: v["uniques"].as_u64(),
                        clone_days: serde_json::from_value(c["clones"].clone()).unwrap_or_default(),
                        view_days: serde_json::from_value(v["views"].clone()).unwrap_or_default(),
                        no_access,
                        failed,
                        stale_since: None,
                    };
                    (repo, rate)
                }
            })
            .buffer_unordered(CONCURRENCY)
            .collect()
            .await;

        let rate_remaining = results.iter().filter_map(|r| r.1).min();
        let mut repos: Vec<Repo> = results.into_iter().map(|r| r.0).collect();
        repos.sort_by(|a, b| b.clones.cmp(&a.clones).then(a.name.cmp(&b.name)));
        Ok(Report {
            user,
            repos,
            truncated,
            rate_remaining,
            demo: false,
        })
    }
}
