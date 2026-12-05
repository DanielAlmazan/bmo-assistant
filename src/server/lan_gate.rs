//! Password gate for the home network.
//!
//! Tailscale Serve reaches BMO on the main port and needs no login: the
//! tailnet already says who you are. The home network reaches it through a
//! TLS proxy (Caddy) on a second loopback port, `BMO_LAN_PORT`, and every
//! request there must carry a session cookie. The cookie comes from the
//! login page `/acceso` after the right `BMO_LAN_PASSWORD`, and lasts a year.
//!
//! Sessions are random tokens kept in `data/lan-sessions.json`, so a restart
//! keeps phones logged in; deleting that file logs every device out. Without
//! a password the second port refuses everything (fails closed).
//!
//! The password is read again from `.env` whenever that file changes, so a
//! new one applies without a restart (open sessions stay open).

use axum::{
    Form, Router,
    extract::{Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// Where sessions are kept.
const SESSIONS_PATH: &str = "data/lan-sessions.json";
/// Name of the session cookie.
const COOKIE: &str = "bmo_lan";
/// How long a device stays logged in.
const SESSION_DAYS: i64 = 365;
/// Most sessions kept; the oldest go first.
const MAX_SESSIONS: usize = 50;
/// Failed logins allowed within `FAILURE_WINDOW` before logins pause.
const MAX_FAILURES: usize = 10;
/// Window over which failed logins are counted.
const FAILURE_WINDOW: Duration = Duration::from_secs(15 * 60);
/// Delay after every wrong password.
const FAILURE_DELAY: Duration = Duration::from_secs(1);
/// File the password is re-read from when it changes.
const ENV_FILE: &str = ".env";
/// Variable holding the password.
const PASSWORD_VAR: &str = "BMO_LAN_PASSWORD";
/// Login page path (never gated).
const LOGIN_PATH: &str = "/acceso";

/// One logged-in device.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Session {
    token: String,
    created: chrono::DateTime<chrono::Utc>,
}

/// The current password: `BMO_LAN_PASSWORD` from `.env`, re-read when the
/// file's modification time changes, else the value BMO started with.
struct PasswordSource {
    startup: Option<String>,
    env_file: Option<PathBuf>,
    /// The file's modification time when last read, and what it said.
    cache: Mutex<Option<(SystemTime, Option<String>)>>,
}

impl std::fmt::Debug for PasswordSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PasswordSource").field("env_file", &self.env_file).finish_non_exhaustive()
    }
}

impl PasswordSource {
    fn current(&self) -> Option<String> {
        let from_file = self.env_file.as_deref().and_then(|path| {
            let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
            let mut cache = self.cache.lock().ok()?;
            match cache.as_ref() {
                Some((seen, value)) if *seen == modified => value.clone(),
                _ => {
                    let value = read_env_var(path, PASSWORD_VAR);
                    if cache.is_some() {
                        tracing::info!("LAN gate: .env changed, password reloaded");
                    }
                    *cache = Some((modified, value.clone()));
                    value
                }
            }
        });
        // A key missing from the file leaves the value BMO started with
        // (it may come from the unit's own Environment= lines).
        match from_file {
            Some(value) => Some(value),
            None => self.startup.clone(),
        }
        .filter(|password| !password.trim().is_empty())
    }
}

/// `name`'s value in a dotenv file, `None` when the file or the key is missing.
/// An empty value counts as present (it switches the gate off).
fn read_env_var(path: &std::path::Path, name: &str) -> Option<String> {
    let iter = match dotenvy::from_path_iter(path) {
        Ok(iter) => iter,
        Err(error) => {
            tracing::warn!(%error, "LAN gate: can't read {}", path.display());
            return None;
        }
    };
    let mut found = None;
    for item in iter {
        match item {
            Ok((key, value)) if key == name => found = Some(value),
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "LAN gate: bad line in {}", path.display()),
        }
    }
    found
}

/// The gate's state, shared by its middleware and login routes.
#[derive(Debug)]
pub struct LanGate {
    password: PasswordSource,
    path: PathBuf,
    sessions: Mutex<Vec<Session>>,
    failures: Mutex<VecDeque<Instant>>,
}

impl LanGate {
    /// Builds the gate from `BMO_LAN_PASSWORD` and the saved sessions.
    pub fn from_env() -> Arc<Self> {
        let password = PasswordSource {
            startup: std::env::var(PASSWORD_VAR).ok(),
            env_file: Some(PathBuf::from(ENV_FILE)),
            cache: Mutex::new(None),
        };
        if password.current().is_none() {
            tracing::warn!("LAN gate: BMO_LAN_PASSWORD is not set, the home-network port refuses everything");
        }
        Self::build(password, PathBuf::from(SESSIONS_PATH))
    }

    #[cfg(test)]
    fn new(password: Option<String>, path: PathBuf) -> Arc<Self> {
        let password = PasswordSource { startup: password, env_file: None, cache: Mutex::new(None) };
        Self::build(password, path)
    }

    fn build(password: PasswordSource, path: PathBuf) -> Arc<Self> {
        let sessions = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                tracing::warn!(%error, "LAN gate: unreadable sessions file, starting empty");
                Vec::new()
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                tracing::warn!(%error, "LAN gate: can't read sessions file, starting empty");
                Vec::new()
            }
        };
        Arc::new(Self {
            password,
            path,
            sessions: Mutex::new(sessions),
            failures: Mutex::new(VecDeque::new()),
        })
    }

    /// Wraps `router` so every request needs a session, except the login page.
    pub fn protect(self: &Arc<Self>, router: Router) -> Router {
        Router::new()
            .route(LOGIN_PATH, get(login_page).post(login))
            .with_state(self.clone())
            .merge(router.layer(middleware::from_fn_with_state(self.clone(), require_session)))
    }

    fn valid(&self, token: &str) -> bool {
        let oldest = chrono::Utc::now() - chrono::Duration::days(SESSION_DAYS);
        self.sessions
            .lock()
            .map(|sessions| sessions.iter().any(|s| s.created > oldest && constant_eq(&s.token, token)))
            .unwrap_or(false)
    }

    fn open_session(&self) -> anyhow::Result<String> {
        let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let now = chrono::Utc::now();
        let oldest = now - chrono::Duration::days(SESSION_DAYS);
        let snapshot = {
            let mut sessions = self
                .sessions
                .lock()
                .map_err(|_| anyhow::anyhow!("sessions lock poisoned"))?;
            sessions.retain(|s| s.created > oldest);
            sessions.push(Session { token: token.clone(), created: now });
            let excess = sessions.len().saturating_sub(MAX_SESSIONS);
            sessions.drain(..excess);
            sessions.clone()
        };
        save_sessions(&self.path, &snapshot)?;
        Ok(token)
    }

    /// Records a failed login.
    fn note_failure(&self) {
        if let Ok(mut failures) = self.failures.lock() {
            failures.push_back(Instant::now());
        }
    }

    /// Whether too many logins failed lately.
    fn locked_out(&self) -> bool {
        let Ok(mut failures) = self.failures.lock() else { return true };
        while failures.front().is_some_and(|at| at.elapsed() > FAILURE_WINDOW) {
            failures.pop_front();
        }
        failures.len() >= MAX_FAILURES
    }
}

fn save_sessions(path: &std::path::Path, sessions: &[Session]) -> anyhow::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(&serde_json::to_vec_pretty(sessions)?)?;
    file.sync_all()?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Compares secrets without stopping at the first difference.
fn constant_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The session token in the request's cookies.
fn session_cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE)
        .map(|(_, value)| value.trim())
}

/// A redirect target from the login form: a path on this site only.
fn safe_next(next: Option<&str>) -> &str {
    match next {
        Some(next) if next.starts_with('/') && !next.starts_with("//") && !next.contains('\\') => next,
        _ => "/",
    }
}

async fn require_session(State(gate): State<Arc<LanGate>>, request: Request, next: Next) -> Response {
    if gate.password.current().is_some() && session_cookie(request.headers()).is_some_and(|token| gate.valid(token)) {
        return next.run(request).await;
    }
    let wants_page = request.method() == Method::GET
        && request
            .headers()
            .get(header::ACCEPT)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|accept| accept.contains("text/html"));
    if wants_page {
        let target = request.uri().path_and_query().map_or("/", |pq| pq.as_str());
        let location = format!("{LOGIN_PATH}?next={}", encode(target));
        return Redirect::to(&location).into_response();
    }
    (StatusCode::UNAUTHORIZED, "Hace falta iniciar sesión").into_response()
}

/// Percent-encodes a value for a query string.
fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[derive(Debug, Deserialize)]
struct NextQuery {
    next: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LoginForm {
    password: String,
    next: Option<String>,
}

async fn login_page(State(gate): State<Arc<LanGate>>, Query(query): Query<NextQuery>) -> Response {
    let message = gate.password.current().is_none().then_some("El acceso desde la red de casa está desactivado.");
    page(StatusCode::OK, safe_next(query.next.as_deref()), message)
}

async fn login(State(gate): State<Arc<LanGate>>, Form(form): Form<LoginForm>) -> Response {
    let next = safe_next(form.next.as_deref()).to_owned();
    let Some(password) = gate.password.current() else {
        return page(StatusCode::FORBIDDEN, &next, Some("El acceso desde la red de casa está desactivado."));
    };
    if gate.locked_out() {
        return page(StatusCode::TOO_MANY_REQUESTS, &next, Some("Demasiados intentos. Espera unos minutos."));
    }
    if !constant_eq(form.password.trim(), password.trim()) {
        gate.note_failure();
        tracing::warn!("LAN gate: wrong password");
        tokio::time::sleep(FAILURE_DELAY).await;
        return page(StatusCode::UNAUTHORIZED, &next, Some("Contraseña incorrecta."));
    }
    let token = match gate.open_session() {
        Ok(token) => token,
        Err(error) => {
            tracing::warn!(%error, "LAN gate: can't save the session");
            return page(StatusCode::INTERNAL_SERVER_ERROR, &next, Some("No he podido guardar la sesión."));
        }
    };
    tracing::info!("LAN gate: new device logged in");
    let cookie = format!(
        "{COOKIE}={token}; Path=/; Max-Age={}; HttpOnly; Secure; SameSite=Lax",
        SESSION_DAYS * 24 * 3600
    );
    let mut response = Redirect::to(&next).into_response();
    match HeaderValue::from_str(&cookie) {
        Ok(value) => {
            response.headers_mut().insert(header::SET_COOKIE, value);
        }
        Err(error) => tracing::warn!(%error, "LAN gate: bad cookie header"),
    }
    response
}

/// Escapes text for HTML.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The login page: self-contained, so nothing else needs to be public.
fn page(status: StatusCode, next: &str, message: Option<&str>) -> Response {
    let message = message.map_or(String::new(), |m| format!(r#"<p class="msg">{}</p>"#, escape(m)));
    let body = format!(
        r##"<!doctype html><html lang="es"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="theme-color" content="#5FC4AE"><title>BMO · Acceso</title>
<style>
:root{{color-scheme:light dark;--bg:#eef7f4;--card:#fff;--ink:#16302b;--muted:#5b716c;--accent:#5FC4AE;--accent-ink:#0d2b25;--err:#c0392b}}
@media (prefers-color-scheme:dark){{:root{{--bg:#0f1a18;--card:#182623;--ink:#e3f1ed;--muted:#9bb3ad;--err:#ff8a7a}}}}
*{{box-sizing:border-box}}body{{margin:0;min-height:100dvh;display:grid;place-items:center;background:var(--bg);color:var(--ink);font:16px/1.4 system-ui,sans-serif;padding:24px}}
form{{width:100%;max-width:340px;background:var(--card);border-radius:24px;padding:28px 24px;display:grid;gap:16px;box-shadow:0 8px 30px #0001}}
h1{{margin:0;font-size:24px}}p{{margin:0;color:var(--muted)}}.msg{{color:var(--err);font-weight:600}}
input{{font:inherit;padding:14px 16px;border-radius:14px;border:1.5px solid var(--muted);background:transparent;color:inherit}}
input:focus{{outline:2px solid var(--accent);border-color:transparent}}
button{{font:inherit;font-weight:700;padding:14px;border:0;border-radius:14px;background:var(--accent);color:var(--accent-ink)}}
</style></head><body><form method="post" action="{LOGIN_PATH}">
<h1>Hola, soy BMO</h1><p>Escribe la contraseña de casa para entrar desde este dispositivo.</p>{message}
<input type="password" name="password" autocomplete="current-password" placeholder="Contraseña" required autofocus>
<input type="hidden" name="next" value="{next}"><button>Entrar</button></form></body></html>"##,
        next = escape(next),
    );
    let mut response = (status, Html(body)).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use tower::ServiceExt;

    fn app(password: Option<&str>, dir: &std::path::Path) -> (Arc<LanGate>, Router) {
        let gate = LanGate::new(password.map(str::to_owned), dir.join("sessions.json"));
        let inner = Router::new().route("/api/x", get(|| async { "ok" })).route("/", get(|| async { "home" }));
        let router = gate.protect(inner);
        (gate, router)
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bmo-lan-gate-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn req(method: &str, uri: &str, headers: &[(&str, &str)], body: &str) -> axum::http::Request<Body> {
        let mut builder = axum::http::Request::builder().method(method).uri(uri);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        builder.body(Body::from(body.to_owned())).expect("request")
    }

    #[tokio::test]
    async fn pages_redirect_and_api_refuses_without_a_session() {
        let dir = temp_dir("refuse");
        let (_, router) = app(Some("clave"), &dir);
        let page = router
            .clone()
            .oneshot(req("GET", "/mando?a=barra", &[("accept", "text/html")], ""))
            .await
            .expect("response");
        assert_eq!(page.status(), StatusCode::SEE_OTHER);
        assert_eq!(page.headers()[header::LOCATION], "/acceso?next=/mando%3Fa%3Dbarra");
        let api = router.oneshot(req("GET", "/api/x", &[], "")).await.expect("response");
        assert_eq!(api.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn the_right_password_opens_a_session_that_persists() {
        let dir = temp_dir("login");
        let (_, router) = app(Some("clave de casa"), &dir);
        let form = [("content-type", "application/x-www-form-urlencoded")];
        let wrong = router
            .clone()
            .oneshot(req("POST", "/acceso", &form, "password=otra&next=%2Fmando"))
            .await
            .expect("response");
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
        let ok = router
            .clone()
            .oneshot(req("POST", "/acceso", &form, "password=clave+de+casa&next=%2Fmando"))
            .await
            .expect("response");
        assert_eq!(ok.status(), StatusCode::SEE_OTHER);
        assert_eq!(ok.headers()[header::LOCATION], "/mando");
        let cookie = ok.headers()[header::SET_COOKIE].to_str().expect("cookie").to_owned();
        assert!(cookie.contains("HttpOnly") && cookie.contains("Secure"));
        let pair = cookie.split(';').next().expect("pair").to_owned();
        let api = router
            .oneshot(req("GET", "/api/x", &[("cookie", &format!("theme=dark; {pair}"))], ""))
            .await
            .expect("response");
        assert_eq!(api.status(), StatusCode::OK);
        // A restart reads the saved session back.
        let (_, again) = app(Some("clave de casa"), &dir);
        let api = again.oneshot(req("GET", "/api/x", &[("cookie", &pair)], "")).await.expect("response");
        assert_eq!(api.status(), StatusCode::OK);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn without_a_password_everything_is_refused() {
        let dir = temp_dir("closed");
        let (_, router) = app(None, &dir);
        let form = [("content-type", "application/x-www-form-urlencoded")];
        let login = router
            .clone()
            .oneshot(req("POST", "/acceso", &form, "password=&next=%2F"))
            .await
            .expect("response");
        assert_ne!(login.status(), StatusCode::SEE_OTHER);
        let api = router.oneshot(req("GET", "/api/x", &[("cookie", "bmo_lan=x")], "")).await.expect("response");
        assert_eq!(api.status(), StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn the_password_follows_the_env_file() {
        let dir = temp_dir("reload");
        std::fs::create_dir_all(&dir).expect("dir");
        let env = dir.join(".env");
        std::fs::write(&env, "OTHER=1\nBMO_LAN_PASSWORD='primera clave'\n").expect("write");
        let source = PasswordSource {
            startup: Some("arranque".into()),
            env_file: Some(env.clone()),
            cache: Mutex::new(None),
        };
        assert_eq!(source.current().as_deref(), Some("primera clave"));
        std::fs::write(&env, "BMO_LAN_PASSWORD=\"segunda clave\"\n").expect("write");
        let later = SystemTime::now() + Duration::from_secs(5);
        std::fs::File::options().write(true).open(&env).and_then(|f| f.set_modified(later)).expect("mtime");
        assert_eq!(source.current().as_deref(), Some("segunda clave"));
        std::fs::write(&env, "OTHER=1\n").expect("write");
        std::fs::File::options()
            .write(true)
            .open(&env)
            .and_then(|f| f.set_modified(later + Duration::from_secs(5)))
            .expect("mtime");
        assert_eq!(source.current().as_deref(), Some("arranque"), "a missing key falls back to the start-up value");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn next_stays_on_this_site() {
        assert_eq!(safe_next(Some("/mando?a=1")), "/mando?a=1");
        assert_eq!(safe_next(Some("//evil.example")), "/");
        assert_eq!(safe_next(Some("https://evil.example")), "/");
        assert_eq!(safe_next(Some("/\\evil.example")), "/");
        assert_eq!(safe_next(None), "/");
    }

    #[test]
    fn helpers() {
        assert!(constant_eq("abc", "abc") && !constant_eq("abc", "abd") && !constant_eq("ab", "abc"));
        let headers = {
            let mut h = HeaderMap::new();
            h.insert(header::COOKIE, HeaderValue::from_static("a=1; bmo_lan=tok"));
            h
        };
        assert_eq!(session_cookie(&headers), Some("tok"));
        assert_eq!(escape("<\"&>"), "&lt;&quot;&amp;&gt;");
    }
}
