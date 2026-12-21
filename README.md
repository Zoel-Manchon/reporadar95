<div align="center">

# 📡 RepoRadar 95

**¿Quién clona tus repos de GitHub?** Un panel de tráfico en tiempo real, escrito en Rust y vestido de Windows 95.

[![CI](https://github.com/Zoel-Manchon/reporadar95/actions/workflows/ci.yml/badge.svg)](https://github.com/Zoel-Manchon/reporadar95/actions/workflows/ci.yml)
![Rust](https://img.shields.io/badge/Rust-2021-000000?logo=rust)
![Axum](https://img.shields.io/badge/Axum-0.8-6e4a7e)
![Tokio](https://img.shields.io/badge/Tokio-async-232323)
![Docker](https://img.shields.io/badge/Docker-distroless-2496ED?logo=docker&logoColor=white)
![License](https://img.shields.io/badge/licencia-MIT-008080)
![Win95](https://img.shields.io/badge/estilo-Windows%2095-c0c0c0)

<img src="docs/screenshots/03-publicos-grafico.png" alt="RepoRadar 95: panel principal con la ventana del gráfico" width="900">

</div>

---

## Índice

- [Qué es](#qué-es)
- [Características](#características)
- [Capturas](#capturas)
- [Inicio rápido](#inicio-rápido)
- [Configuración](#configuración)
- [Arquitectura](#arquitectura)
- [Topología de despliegue](#topología-de-despliegue)
- [Flujo de una petición](#flujo-de-una-petición)
- [Caché y presupuesto de la API](#caché-y-presupuesto-de-la-api)
- [Cómo se interpretan los números](#cómo-se-interpretan-los-números)
- [Seguridad](#seguridad)
- [API HTTP](#api-http)
- [Estructura del proyecto](#estructura-del-proyecto)
- [Limitaciones](#limitaciones)

## Qué es

GitHub guarda cuántas veces se clona y se visita cada repositorio durante **14 días**, pero solo lo enseña repo por repo, en *Insights → Traffic*. **RepoRadar 95** junta todos tus repos en una sola pantalla. Cualquier persona puede usarlo con **su propio token**: cada visitante ve únicamente sus repos.

## Características

| | |
|---|---|
| 👥 **Multiusuario** | Cada visitante se conecta con su token. El servidor no guarda ningún token, solo su hash como clave de caché. |
| ⚡ **Siempre al día** | Se actualiza solo cada 15 minutos (GitHub renueva los datos cada hora) y hay un botón para forzar la lectura. Si dos peticiones llegan a la vez, solo una va a GitHub. |
| 🤖 **Detector de bots** | Marca los repos con muchos clonadores únicos y casi ninguna visita web. |
| 📊 **Gráfico de 14 días** | Clones y únicos por día, de todos los repos o del repo que selecciones. |
| 🔢 **Rango honesto** | Los únicos entre repos no se pueden sumar, así que se muestra el rango *mín–máx*. |
| 🧪 **Modo demo** | Datos inventados, sin token. Ideal para probarlo. |
| 💻 **Modo local con `gh`** | Si lo ejecutas en tu equipo, puede usar tu sesión de GitHub CLI (solo desde `127.0.0.1` y con la clave que imprime al arrancar). |
| 🪟 **Windows 95 de verdad** | Ventanas que se mueven, maximizan y minimizan, barra de tareas, menú Inicio y relieves biselados. |
| 📦 **Un solo binario** | El HTML va dentro del ejecutable. Imagen Docker *distroless* sin root. |

## Capturas

| Conectar con GitHub | Panel principal (demo) |
|---|---|
| ![Ventana de conexión](docs/screenshots/01-login.png) | ![Panel principal](docs/screenshots/02-dashboard.png) |
| **Filtro "Públicos" + gráfico** | **Un repo seleccionado** |
| ![Públicos con gráfico](docs/screenshots/03-publicos-grafico.png) | ![Repo seleccionado](docs/screenshots/04-repo-seleccionado.png) |

> Las capturas usan el **modo demo** (`?demo=1`): los repos y números son inventados.

## Inicio rápido

### 1. Crea un token de GitHub

Elige una de estas opciones:

- **Token clásico**: [créalo aquí](https://github.com/settings/tokens/new?scopes=repo&description=RepoRadar%2095) con el permiso `repo`, o `public_repo` si solo te interesan los repos públicos.
- **Token fine-grained**: permiso de repositorio *Administration → Read-only* sobre los repos que quieras ver.

### 2. Arranca el servidor

```bash
git clone https://github.com/Zoel-Manchon/reporadar95.git
cd reporadar95
cargo run --release
# abre http://127.0.0.1:7095
```

Si quieres que use tu sesión de GitHub CLI y no tener que pegar el token:

```bash
REPORADAR_LOCAL_GH=1 cargo run --release          # Linux / macOS
$env:REPORADAR_LOCAL_GH=1; cargo run --release    # PowerShell
```

Al arrancar, la consola muestra un enlace con una clave (`http://127.0.0.1:7095/?key=…`). Ábrelo y pulsa *Usar sesión de gh*. La clave cambia en cada arranque, así que la próxima vez tendrás que abrir el enlace nuevo.

### 3. Con Docker

```bash
docker build -t reporadar95 .
docker run --rm -p 7095:7095 reporadar95
```

> **¿Lo vas a publicar en Internet?** Ponlo detrás de un proxy con **HTTPS** (Caddy, Traefik, nginx). El token viaja en cada petición y no puede ir en texto plano.

## Configuración

Todo se configura con variables de entorno:

| Variable | Por defecto | Qué hace |
|---|---|---|
| `REPORADAR_ADDR` | `127.0.0.1:7095` (`0.0.0.0:7095` en Docker) | Dirección y puerto donde escucha el servidor. |
| `REPORADAR_TTL_SECS` | `900` | Segundos que se reutiliza el informe de un usuario. Bajarlo gasta más peticiones sin dar datos nuevos: GitHub los renueva cada hora. |
| `REPORADAR_MIN_FORCE_SECS` | `20` | Tiempo mínimo entre dos actualizaciones forzadas del mismo usuario. |
| `REPORADAR_LOCAL_GH` | *(apagado)* | `1` activa el botón *Usar sesión de gh*, que solo funciona desde loopback y con el enlace con clave que se imprime al arrancar. |

Parámetros de URL, útiles para demos y capturas: `?demo=1`, `&filter=pub|priv`, `&chart=1`, `&select=<repo>`.

## Arquitectura

```mermaid
flowchart TB
    subgraph Cliente["🖥️ Navegador"]
        UI["UI Windows 95<br/>HTML + CSS + JS sin dependencias"]
        ST[("sessionStorage /<br/>localStorage<br/>token del usuario")]
        UI <--> ST
    end

    subgraph Server["🦀 reporadar95 (un solo binario)"]
        direction TB
        R["Router Axum<br/>/ · /api/config · /api/stats · /healthz"]
        A{"resolve_auth()"}
        D["demo.rs<br/>datos inventados"]
        L["gh auth token<br/>(solo loopback + clave)"]
        LK["Candado por usuario<br/>tokio::Mutex"]
        C[("Caché en memoria<br/>clave = SHA-256(token)<br/>TTL 15 min")]
        G["github.rs<br/>cliente reqwest + rustls<br/>8 peticiones en paralelo"]
        R --> A
        A -- "X-RepoRadar-Mode: demo" --> D
        A -- "X-RepoRadar-Mode: local" --> L --> LK
        A -- "Authorization: Bearer" --> LK
        LK --> C
        C -- "caducado / force" --> G
    end

    subgraph GitHub["☁️ api.github.com"]
        U["GET /user"]
        RP["GET /user/repos<br/>(paginado, push/admin)"]
        TC["GET /repos/:r/traffic/clones"]
        TV["GET /repos/:r/traffic/views"]
    end

    UI -- "fetch cada 15 min<br/>+ botón Actualizar" --> R
    G --> U & RP
    G -- "2 por repo" --> TC & TV
```

### Mapa de componentes

```mermaid
mindmap
  root((RepoRadar 95))
    Frontend
      Gestor de ventanas
      Tabla ordenable
      Minigráficos de 14 días
      Gráfico de barras
      Login y diálogos de error
    Servidor Rust
      Axum y Tokio
      Caché por usuario
      Candado por usuario
      Cabeceras de seguridad
    Fuentes de datos
      API REST de GitHub
      gh CLI en modo local
      Generador de demo
    Despliegue
      Binario único
      Docker distroless
      CI en GitHub Actions
```

### Modelo de datos

```mermaid
classDiagram
    class Report {
        +User user
        +Vec~Repo~ repos
        +bool truncated
        +Option~u64~ rate_remaining
        +bool demo
    }
    class User {
        +String login
        +Option~String~ name
        +String avatar_url
    }
    class Repo {
        +String name
        +bool private
        +bool fork
        +bool owned
        +Option~u64~ clones
        +Option~u64~ clone_uniques
        +Option~u64~ views
        +Option~u64~ view_uniques
        +Vec~Day~ clone_days
        +bool no_access
        +bool failed
        +Option~u64~ stale_since
    }
    class Day {
        +String timestamp
        +u64 count
        +u64 uniques
    }
    class StatsResponse {
        +Report report
        +u64 updated_at
        +u64 next_refresh_secs
        +bool cached
    }
    StatsResponse *-- Report
    Report *-- User
    Report *-- "0..300" Repo
    Repo *-- "0..14" Day
```

## Topología de despliegue

```mermaid
flowchart TB
    subgraph Internet
        U1["👤 Usuaria A<br/>token A"]
        U2["👤 Usuario B<br/>token B"]
    end

    subgraph Host["🖧 Tu servidor / VPS"]
        P["Proxy inverso<br/>Caddy · Traefik · nginx<br/>TLS :443"]
        subgraph Docker["🐳 Contenedor distroless · nonroot"]
            S["reporadar95<br/>0.0.0.0:7095"]
        end
        P -- "HTTP interno" --> S
    end

    subgraph Local["💻 Uso local"]
        B["Navegador"] -- "127.0.0.1:7095<br/>+ clave" --> SL["reporadar95<br/>REPORADAR_LOCAL_GH=1"]
        SL -. "gh auth token" .-> GHCLI["gh CLI"]
    end

    GH[("api.github.com")]

    U1 & U2 -- "HTTPS" --> P
    S -- "HTTPS · token de cada usuario" --> GH
    SL -- "HTTPS" --> GH
```

Un proxy instalado en la misma máquina también se conecta desde `127.0.0.1`, así que la IP no basta para distinguirte de un visitante de Internet. Por eso el **modo local exige además una clave** que solo aparece en la consola del servidor. Aun así, no hace falta activar `REPORADAR_LOCAL_GH` en un servidor público.

## Flujo de una petición

```mermaid
sequenceDiagram
    autonumber
    actor U as Usuario
    participant UI as UI Win95
    participant S as reporadar95
    participant C as Caché
    participant G as API de GitHub

    U->>UI: Pega su token → «Conectar»
    UI->>S: GET /api/stats<br/>Authorization: Bearer ghp_…
    S->>S: clave = SHA-256(token)
    S->>S: espera el candado de esa clave
    S->>C: ¿informe con menos de 15 min?
    alt en caché
        C-->>S: Report
        S-->>UI: 200 {cached: true, next_refresh_secs}
    else caducado o ?force=1 (más de 20 s)
        S->>G: GET /user
        G-->>S: login, avatar
        loop cada página de 100
            S->>G: GET /user/repos?page=n
        end
        par 8 repos a la vez
            S->>G: GET /repos/:r/traffic/clones
            S->>G: GET /repos/:r/traffic/views
        end
        G-->>S: count, uniques, días
        S->>S: completa lo que falló con la lectura anterior
        S->>C: guarda Report (y borra entradas de más de 1 h)
        S-->>UI: 200 {cached: false, …}
    end
    UI->>UI: render() → marcadores, tabla, gráfico
    Note over UI: Programa la siguiente lectura<br/>a los next_refresh_secs
```

### Estados de la interfaz

```mermaid
stateDiagram-v2
    [*] --> Arranque
    Arranque --> Conectando: hay sesión guardada o ?demo=1
    Arranque --> Login: no hay sesión
    Login --> Conectando: Conectar / Usar gh / Ver demo
    Conectando --> Panel: 200 OK
    Conectando --> Error: 401 · 429 · 502
    Error --> Login: Aceptar
    Panel --> Actualizando: temporizador / botón 🔄
    Actualizando --> Panel: datos nuevos (filas parpadean)
    Actualizando --> Login: 401 (token caducado)
    Panel --> Login: Cerrar sesión
```

## Caché y presupuesto de la API

GitHub permite **5.000 peticiones por hora** por token. Una lectura completa cuesta:

```
1 (/user) + ⌈repos / 100⌉ (listado) + 2 × repos (clones + vistas)
```

Con 38 repos son **78 peticiones** y con el máximo de 300 son **604**. Con el TTL de 15 minutos salen como mucho 4 lecturas automáticas por hora, es decir, **312** y **2.416 peticiones/h**: menos de la mitad del límite en los dos casos. Leer más a menudo no serviría de nada, porque GitHub renueva los datos cada hora. La barra de estado muestra cuántas te quedan (`API: 4923`).

Si una lectura falla, la interfaz espera 1 minuto antes de reintentar, o 15 minutos si GitHub avisa de que se agotó el límite.

```mermaid
pie showData title Peticiones por lectura (38 repos)
    "traffic/clones" : 38
    "traffic/views" : 38
    "/user/repos" : 1
    "/user" : 1
```

```mermaid
stateDiagram-v2
    direction LR
    [*] --> Vacía
    Vacía --> Fresca: lectura de GitHub
    Fresca --> Fresca: GET sin force (menos de 15 min)
    Fresca --> Fresca: force antes de 20 s
    Fresca --> Caducada: pasan 15 min
    Fresca --> Leyendo: force después de 20 s
    Caducada --> Leyendo: siguiente GET
    Leyendo --> Fresca: OK
    Leyendo --> Caducada: error (no se guarda)
    Caducada --> [*]: más de 1 h sin uso (purga)
```

## Cómo se interpretan los números

- **Clones**: total de clones completos en 14 días; los `git fetch` no cuentan. Incluye los tuyos, los de GitHub Actions y los de cualquier bot.
- **Clonadores únicos**: GitHub los cuenta **por repo**. Si un mismo bot clona 10 repos, cuenta como único en los 10, así que el total real está entre:
  - **mínimo** = el mayor número de únicos de un solo repo;
  - **máximo** = la suma de los únicos de todos los repos.
- **Bot?**: un repo público se marca cuando tiene `únicos ≥ 5` y `visitantes web ≤ max(1, únicos / 8)`. Mucha gente clonando sin que nadie mire la página suele indicar crawlers, archivadores o escáneres.
- **Sin leer**: GitHub no respondió al pedir ese repo. Se mantienen los números de la última lectura buena y, si no hay ninguna, aparece `--`. Un `0` siempre es un cero de verdad.

```mermaid
quadrantChart
    title Clonadores vs visitantes (repos públicos)
    x-axis Pocos clonadores únicos --> Muchos clonadores únicos
    y-axis Pocas visitas web --> Muchas visitas web
    quadrant-1 Interés real y popular
    quadrant-2 Lo miran pero no lo clonan
    quadrant-3 Tranquilo
    quadrant-4 Probables bots
    pixel forge: [0.80, 0.08]
    rusty router: [0.65, 0.06]
    dotfiles: [0.90, 0.75]
    lofi synth: [0.55, 0.55]
    blog: [0.25, 0.50]
    vim config: [0.10, 0.20]
    tiny kv: [0.45, 0.03]
```

## Seguridad

| Medida | Detalle |
|---|---|
| Sin tokens guardados | El servidor solo guarda `SHA-256(token)` como clave de caché en memoria. No escribe nada en disco ni en los logs. |
| Token en el navegador | Va en `sessionStorage`, o en `localStorage` si marcas *Recordar*. Viaja en la cabecera `Authorization` y nunca en la URL. |
| Modo local protegido | `X-RepoRadar-Mode: local` solo se acepta si está activado `REPORADAR_LOCAL_GH`, la conexión llega desde loopback **y** trae en `X-RepoRadar-Key` la clave aleatoria que se imprime en cada arranque. La página la quita de la barra de direcciones y la guarda en `localStorage`; deja de valer cuando el servidor se reinicia. |
| Cabeceras HTTP | `Content-Security-Policy` (solo `self` y los avatares de GitHub), `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`, `nosniff`. |
| Salida escapada | Los nombres de repo se escapan antes de insertarlos en el HTML. |
| Imagen mínima | Docker *distroless* con usuario `nonroot` y TLS con rustls (sin OpenSSL). |
| Solo lectura | La app solo hace peticiones `GET` a GitHub. |

## API HTTP

| Método | Ruta | Autenticación | Respuesta |
|---|---|---|---|
| `GET` | `/` | — | La interfaz (HTML embebido en el binario) |
| `GET` | `/healthz` | — | `ok` |
| `GET` | `/api/config` | `X-RepoRadar-Key: <clave>` (opcional) | `{ local_gh, ttl_secs, max_repos }`; `local_gh` solo es `true` con la clave correcta |
| `GET` | `/api/stats[?force=1]` | `Authorization: Bearer <token>` · `X-RepoRadar-Mode: demo` · `X-RepoRadar-Mode: local` con `X-RepoRadar-Key: <clave>` | `StatsResponse` (ver modelo de datos) |

Errores: `401` si el token no es válido, `403` si el modo local no está permitido o falta la clave, `429` si se agotó el límite de GitHub y `502` para otros fallos de GitHub. El cuerpo siempre es `{ "error": "…" }`.

```bash
curl -s -H "X-RepoRadar-Mode: demo" http://127.0.0.1:7095/api/stats | jq '.repos[0]'
```

## Estructura del proyecto

```
reporadar95/
├── src/
│   ├── main.rs        # Servidor Axum: rutas, autenticación, caché y candados
│   ├── github.rs      # Cliente de la API de GitHub (reqwest + rustls)
│   └── demo.rs        # Datos inventados para el modo demo
├── static/
│   └── index.html     # Interfaz Windows 95 (se embebe con include_str!)
├── docs/screenshots/  # Capturas del README (modo demo)
├── .github/workflows/ci.yml   # fmt + clippy + build + docker build
├── Dockerfile         # Multi-stage → distroless nonroot
└── Cargo.toml
```

## Limitaciones

- GitHub solo guarda **14 días** de tráfico y los datos llegan con unas horas de retraso.
- Solo hay datos de repos donde tienes **permiso de escritura**. El tráfico de los repos de otras personas no se puede consultar.
- GitHub **no dice quién** clona: solo da totales y únicos.
- Se consultan como mucho **300 repos** por usuario, para proteger el límite de la API.
- La caché vive en memoria: si reinicias el servidor, se vacía.

## Licencia

[MIT](LICENSE) © 2026 Zoel Arias Manchón
