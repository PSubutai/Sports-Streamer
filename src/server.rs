//! A Stremio HTTP adapter that binds loopback unless told otherwise. The catalog
//! and media interfaces can be replaced independently, including by in-memory
//! sources in offline tests.

use crate::{
    buffer::{Http, Loader},
    catalog, diagnostics,
    engine::Engine,
    provider::{self, Broadcast},
    schedule::Event,
    upgrade::Playback,
};
use anyhow::{Context, Result, anyhow};
use bytes::Bytes;
use chrono::{DateTime, Local};
use html_escape::encode_text;
use regex::Regex;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io::Cursor,
    net::{IpAddr, Ipv4Addr},
    path::PathBuf,
    sync::{
        Arc, Condvar, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tiny_http::{Header, Method, Request, Response};
use url::form_urlencoded;

pub trait Source: Send + Sync {
    fn discover(&self) -> Result<(Vec<String>, Vec<Event>)>;
    fn broadcasts(&self, mirrors: &[String], game: &Event) -> Result<Vec<Broadcast>>;
    fn progressive(
        &self,
        mirrors: &[String],
        game: &Event,
        _ready: &(dyn Fn(Broadcast) + Sync),
    ) -> Result<Vec<Broadcast>> {
        self.broadcasts(mirrors, game)
    }
}

struct Directory(String);

impl Source for Directory {
    fn discover(&self) -> Result<(Vec<String>, Vec<Event>)> {
        catalog::discover(&self.0)
    }

    fn broadcasts(&self, mirrors: &[String], game: &Event) -> Result<Vec<Broadcast>> {
        provider::broadcasts(mirrors, game)
    }

    fn progressive(
        &self,
        mirrors: &[String],
        game: &Event,
        ready: &(dyn Fn(Broadcast) + Sync),
    ) -> Result<Vec<Broadcast>> {
        provider::broadcasts_progressive(mirrors, game, ready)
    }
}

fn manifest() -> Value {
    json!({
        "id": "local.streameast.sports",
        "name": "StreamEast",
        "description": "Live sports and upcoming events from StreamEast's public schedule.",
        "version": env!("CARGO_PKG_VERSION"),
        "types": ["tv"],
        "resources": ["catalog","meta","stream"],
        "idPrefixes": ["streameast:"],
        "catalogs": [{"type":"tv", "id":"sports", "name":"StreamEast", "extra":[{"name":"search"}]}],
    })
}

pub fn event_id(event: &Event) -> String {
    format!(
        "streameast:{}",
        event.path.trim_matches('/').replace('/', ":")
    )
}

fn status(event: &Event) -> String {
    if event.live {
        "LIVE".into()
    } else if let Some(stamp) = event.start.and_then(|t| DateTime::from_timestamp(t, 0)) {
        stamp
            .with_timezone(&Local)
            .format("%a %H:%M %Z")
            .to_string()
    } else {
        "Upcoming".into()
    }
}

fn meta(game: &Event, base: &str) -> Value {
    let id = event_id(game);
    let state = status(game);
    json!({
        "id": id, "type":"tv", "name":format!("{state} · {}",game.name),
        "genres":[game.sport], "posterShape":"landscape",
        "poster":format!("{base}/poster/{id}.svg"),
        "description":format!("{} · {state} · {}",game.sport,game.name),
        "behaviorHints":{"isLive":true},
    })
}

fn poster(event: &Event) -> String {
    static SEPARATOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i) - | vs\.? ").unwrap());
    let title: String = SEPARATOR
        .splitn(&event.name, 2)
        .enumerate()
        .filter(|(_, part)| !part.is_empty())
        .map(|(i, part)| {
            format!(
                r#"<text x="24" y="{}" font-size="{}">{}</text>"#,
                158 + i * 43,
                32.min(520 / part.chars().count()),
                encode_text(part)
            )
        })
        .collect();
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="480" height="270">
    <rect width="480" height="270" fill="#101b32"/>
    <circle cx="429" cy="221" r="131" fill="none" stroke="#1a2e4f" stroke-width="48"/>
    <g font-family="Arial,sans-serif" font-weight="bold" fill="#ffffff">
    <text x="24" y="51" font-size="25" fill="#61ebc5">{}</text>
    <text x="24" y="86" font-size="20">{}</text>{title}</g></svg>"##,
        encode_text(&event.sport),
        encode_text(&status(event))
    )
}

struct Channel {
    key: String,
    generation: u64,
    state: Mutex<Discovery>,
    changed: Condvar,
}

#[derive(Default)]
struct Discovery {
    engine: Option<Arc<Playback>>,
    requested: bool,
    complete: bool,
    failed: bool,
    first: Option<f64>,
    total: Option<f64>,
}

impl Channel {
    fn stream(&self, base: &str, game: &Event) -> Result<Value> {
        // The local URL already exists. Only upcoming events need a confirmed
        // link before offering a selection.
        let mut state = self.state.lock().unwrap();
        if !game.live {
            state = self.changed.wait_while(state, |s| !s.complete).unwrap();
            anyhow::ensure!(!state.failed, "Source lookup failed");
        }
        if state.complete && state.engine.is_none() {
            return Ok(json!([]));
        }
        Ok(json!([{
            "name": if game.live { "Watch Live" } else { "StreamEast" },
            "description": game.name,
            "url": format!("{base}/live/{}/index.m3u8", self.key),
            "behaviorHints": {"notWebReady": true}
        }]))
    }

    fn in_use(self: &Arc<Self>) -> bool {
        Arc::strong_count(self) > 1 || self.engine().is_some_and(|e| e.active())
    }

    fn engine(&self) -> Option<Arc<Playback>> {
        self.state.lock().unwrap().engine.clone()
    }

    fn reusable(self: &Arc<Self>, generation: u64, retry_empty: bool) -> bool {
        let s = self.state.lock().unwrap();
        if !s.complete {
            return true;
        }
        let current = self.generation == generation;
        // Repeated stream requests must not re-advertise a known empty result.
        // Reopening the card or refreshing the schedule can try again.
        if s.engine.is_none() {
            return current && !retry_empty;
        }
        let prepared = current && !s.requested;
        drop(s);
        prepared || self.in_use()
    }

    fn playlist(&self) -> Result<String> {
        let (engine, early) = {
            let mut s = self.state.lock().unwrap();
            s.requested = true;
            // Only the player waits. The condition variable releases the lock
            // so discovery can publish its first result or signal failure.
            let s = self
                .changed
                .wait_while(s, |s| s.engine.is_none() && !s.complete)
                .unwrap();
            (
                s.engine.clone().context("No supported source")?,
                !s.complete,
            )
        };
        let result = engine.playlist();
        if early && result.is_err() {
            // Startup may have snapshotted only the first source. Retry with
            // the completed set if that source could not deliver video.
            let s = self
                .changed
                .wait_while(self.state.lock().unwrap(), |s| !s.complete)
                .unwrap();
            drop(s);
            return engine.playlist();
        }
        result
    }

    fn discover(&self, app: &App, mirrors: &[String], game: &Event) {
        let began = Instant::now();
        let first = |source: Broadcast| {
            let mut s = self.state.lock().unwrap();
            if s.engine.is_none() {
                s.engine = Some(Playback::preview(
                    Engine::new(vec![source], app.loader.clone()),
                    app.installed.clone(),
                ));
                s.first = Some(began.elapsed().as_secs_f64());
                self.changed.notify_all();
            }
        };
        let result = if game.live {
            app.source.progressive(mirrors, game, &first)
        } else {
            app.source.broadcasts(mirrors, game)
        };
        let mut s = self.state.lock().unwrap();
        s.failed = result.is_err();
        let choices = result.unwrap_or_default();
        if !choices.is_empty() && (s.engine.is_none() || !s.requested) {
            // A player waiting before the first callback still needs an
            // engine if the provider only returns a final list.
            s.engine = Some(Playback::new(
                Engine::new(choices, app.loader.clone()),
                app.installed.clone(),
            ));
            s.first.get_or_insert_with(|| began.elapsed().as_secs_f64());
        } else if let Some(engine) = &s.engine {
            engine.finish_discovery(choices);
        }
        s.complete = true;
        s.total = Some(began.elapsed().as_secs_f64());
        self.changed.notify_all();
    }
}

#[derive(Default)]
struct Catalog {
    generation: u64,
    mirrors: Vec<String>,
    games: Vec<Event>,
    channels: HashMap<String, Arc<Channel>>,
    refreshed: Option<Instant>,
}

struct App {
    installed: Option<(PathBuf, String)>,
    source: Arc<dyn Source>,
    loader: Arc<dyn Loader>,
    catalog: Mutex<Catalog>,
    refresh_gate: Mutex<()>,
    public: Option<String>,
    refresh_interval: Duration,
    address: IpAddr,
    port: u16,
}

type Reply = Response<Cursor<Bytes>>;

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name, value).expect("static HTTP header")
}

fn body(mime: &str, data: impl Into<Bytes>) -> Reply {
    let data = data.into();
    let length = data.len();
    Response::empty(200)
        .with_data(Cursor::new(data), Some(length))
        // Every body has a known size, including media larger than tiny_http's chunking threshold.
        .with_chunked_threshold(usize::MAX)
        .with_header(header("Content-Type", mime))
}

fn json(data: Value) -> Reply {
    body("application/json", data.to_string())
}

fn request_base(
    public: Option<&str>,
    forwarded_host: Option<&str>,
    host: Option<&str>,
    forwarded_proto: Option<&str>,
    port: u16,
) -> String {
    static HOST: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:[A-Za-z0-9.\-]+|\[[0-9A-Fa-f:.]+\])(?::\d+)?$").unwrap());
    if let Some(public) = public {
        return public.to_owned();
    }
    // Proxies can append their own values, so only the first entry names the client's view.
    fn first(value: Option<&str>) -> Option<&str> {
        value
            .and_then(|v| v.split(',').next())
            .map(str::trim)
            .filter(|v| !v.is_empty())
    }
    let proto = match first(forwarded_proto) {
        Some(p) if p.eq_ignore_ascii_case("https") => "https",
        _ => "http",
    };
    let valid = first(forwarded_host)
        .filter(|h| HOST.is_match(h))
        .or_else(|| first(host).filter(|h| HOST.is_match(h)));
    match valid {
        Some(host) => format!("{proto}://{host}"),
        None => format!("http://127.0.0.1:{port}"),
    }
}

fn header_value<'a>(request: &'a Request, name: &'static str) -> Option<&'a str> {
    request
        .headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str())
}

fn event_key(raw: &str) -> Option<String> {
    static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^streameast:[\w:-]+$").unwrap());
    if raw.contains(['=', '&']) {
        return None;
    }
    let (id, _) = form_urlencoded::parse(raw.as_bytes()).next()?;
    KEY.is_match(&id).then(|| id.into_owned())
}

impl App {
    fn refresh(&self, force: bool) -> Result<()> {
        let generation = self.catalog.lock().unwrap().generation;
        if !force && generation != 0 {
            return Ok(());
        }
        let _leader = self.refresh_gate.lock().unwrap();
        {
            // A recent schedule answers forced refreshes too, so repeated catalog
            // requests from a shared server cannot scrape upstream on every call.
            let catalog = self.catalog.lock().unwrap();
            if catalog.generation != generation
                || catalog
                    .refreshed
                    .is_some_and(|at| at.elapsed() < self.refresh_interval)
            {
                return Ok(());
            }
        }
        let (mirrors, games) = self.source.discover()?;
        let ids: HashSet<_> = games.iter().map(event_id).collect();
        let mut catalog = self.catalog.lock().unwrap();
        catalog.generation += 1;
        catalog
            .channels
            .retain(|id, ch| ids.contains(id) || ch.in_use());
        catalog.mirrors = mirrors;
        catalog.games = games;
        catalog.refreshed = Some(Instant::now());
        Ok(())
    }

    fn engines(&self) -> Vec<Arc<Playback>> {
        self.catalog
            .lock()
            .unwrap()
            .channels
            .values()
            .filter_map(|c| c.engine())
            .collect()
    }

    fn prepare(self: &Arc<Self>, game: &Event, retry_empty: bool) -> Result<Arc<Channel>> {
        let id = event_id(game);
        let mut catalog = self.catalog.lock().unwrap();
        let previous = catalog.channels.get(&id);
        if let Some(channel) = previous
            && channel.reusable(catalog.generation, retry_empty)
        {
            return Ok(channel.clone());
        }
        // Preserve a cached local URL when upstream URLs need to be rediscovered.
        let key = previous
            .map(|c| c.key.clone())
            .unwrap_or_else(|| format!("{:032x}", rand::random::<u128>()));
        let channel = Arc::new(Channel {
            key,
            generation: catalog.generation,
            state: Mutex::default(),
            changed: Condvar::new(),
        });
        let app = self.clone();
        let work = channel.clone();
        let game = game.clone();
        let mirrors = catalog.mirrors.clone();
        thread::Builder::new()
            .name("game-discovery".into())
            .spawn(move || {
                work.discover(&app, &mirrors, &game);
            })?;
        catalog.channels.insert(id, channel.clone());
        Ok(channel)
    }

    fn route(self: &Arc<Self>, path: &str, base: &str) -> Result<Option<Reply>> {
        static SPORTS: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"^/catalog/tv/sports(?:/([^/]+))?\.json$").unwrap());
        static LIVE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^/live/([a-f0-9]+)/([a-f0-9]{64}\.ts|index\.m3u8)$").unwrap()
        });
        if path == "/manifest.json" {
            return Ok(Some(json(manifest())));
        }
        if path == "/diagnostics.json" {
            let sessions: Vec<_> = self
                .engines()
                .iter()
                .map(|e| e.status())
                .filter(|s| !s["activeSource"].is_null())
                .collect();
            let lookups: Vec<_> = self.catalog.lock().unwrap().channels.values().map(|c| {
                let s = c.state.lock().unwrap();
                json!({"firstSourceSeconds":s.first,"allSourcesSeconds":s.total,"complete":s.complete,
                    "waitingForSource":s.requested && s.engine.is_none() && !s.complete})
            }).collect();
            return Ok(Some(json(
                json!({"version":env!("CARGO_PKG_VERSION"),"workerPort":self.port,
                "issues":diagnostics::snapshot(),"playback":sessions,"lookups":lookups}),
            )));
        }
        if let Some(m) = LIVE.captures(path) {
            let current = self
                .catalog
                .lock()
                .unwrap()
                .channels
                .values()
                .find(|c| c.key == m[1])
                .cloned();
            let Some(channel) = current else {
                return Ok(None);
            };
            let reply = match &m[2] {
                "index.m3u8" => body("application/vnd.apple.mpegurl", channel.playlist()?),
                name => body(
                    "video/mp2t",
                    channel.engine().context("Missing source")?.segment(name)?,
                ),
            };
            return Ok(Some(reply));
        }
        if let Some(m) = SPORTS.captures(path) {
            self.refresh(true)?;
            let extra = m.get(1).map_or("", |value| value.as_str());
            let query = form_urlencoded::parse(extra.as_bytes())
                .find_map(|(key, value)| (key == "search").then(|| value.to_lowercase()))
                .unwrap_or_default();
            let games = self.catalog.lock().unwrap().games.clone();
            let metas: Vec<_> = games
                .iter()
                .filter(|g| {
                    format!("{} {}", g.sport, g.name)
                        .to_lowercase()
                        .contains(&query)
                })
                .map(|game| meta(game, base))
                .collect();
            return Ok(Some(json(json!({"metas":metas}))));
        }
        let (kind, raw) = if let Some(id) = path
            .strip_prefix("/poster/")
            .and_then(|p| p.strip_suffix(".svg"))
        {
            ("poster", id)
        } else if let Some((prefix, id)) =
            path.strip_suffix(".json").and_then(|p| p.rsplit_once('/'))
            && matches!(prefix, "/meta/tv" | "/stream/tv")
        {
            (prefix, id)
        } else {
            return Ok(None);
        };
        let Some(id) = event_key(raw) else {
            return Ok(None);
        };
        self.refresh(false)?;
        let event = self
            .catalog
            .lock()
            .unwrap()
            .games
            .iter()
            .find(|g| event_id(g) == id)
            .cloned();
        match kind {
            "poster" => Ok(event.map(|game| body("image/svg+xml", poster(&game)))),
            "/meta/tv" => {
                if let Some(game) = &event
                    && game.live
                    && !game.premium
                {
                    let _ = self.prepare(game, true);
                }
                Ok(Some(json(json!({"meta":event.map(|g|meta(&g,base))}))))
            }
            _ => {
                let streams = match event {
                    Some(game) if !game.premium => {
                        self.prepare(&game, !game.live)?.stream(base, &game)?
                    }
                    _ => json!([]),
                };
                Ok(Some(json(json!({"streams":streams}))))
            }
        }
    }

    fn handle(self: &Arc<Self>, request: Request, wake: &mpsc::SyncSender<()>) {
        let path = request.url().split('?').next().unwrap_or_default();
        let field = |name| header_value(&request, name);
        let base = request_base(
            self.public.as_deref(),
            field("X-Forwarded-Host"),
            field("Host"),
            field("X-Forwarded-Proto"),
            self.port,
        );
        let mut response = match request.method() {
            Method::Get | Method::Head => match self.route(path, &base) {
                Ok(Some(response)) => response,
                Ok(None) => json(json!({"error":"Not found"})).with_status_code(404),
                Err(_) => json(json!({"error":"Source unavailable"})).with_status_code(502),
            },
            Method::Options => Response::empty(204)
                .with_data(Cursor::new(Bytes::new()), Some(0))
                .with_header(header("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS"))
                .with_header(header("Access-Control-Allow-Headers", "*")),
            _ => json(json!({"error":"Method not allowed"})).with_status_code(405),
        };
        if path.starts_with("/live/") {
            let _ = wake.try_send(());
        }
        response.add_header(header("Cache-Control", "no-store"));
        if path != "/diagnostics.json" {
            response.add_header(header("Access-Control-Allow-Origin", "*"));
        }
        // A dropped player connection is expected during seeks and shutdown.
        let _ = request.respond(response);
    }
}

#[derive(Clone)]
pub struct Server {
    listener: Arc<tiny_http::Server>,
    closed: Arc<AtomicBool>,
    app: Arc<App>,
}

impl Server {
    pub fn bind(port: u16, preferred: String) -> Result<Self> {
        Self::listen(Ipv4Addr::LOCALHOST.into(), port, preferred)
    }

    pub fn listen(address: IpAddr, port: u16, preferred: String) -> Result<Self> {
        Self::with_source_at(
            address,
            port,
            Arc::new(Directory(preferred)),
            Arc::new(Http::new()?),
        )
    }

    pub fn with_source(
        port: u16,
        source: Arc<dyn Source>,
        loader: Arc<dyn Loader>,
    ) -> Result<Self> {
        Self::with_source_at(Ipv4Addr::LOCALHOST.into(), port, source, loader)
    }

    pub fn with_source_at(
        address: IpAddr,
        port: u16,
        source: Arc<dyn Source>,
        loader: Arc<dyn Loader>,
    ) -> Result<Self> {
        let listener = tiny_http::Server::http((address, port))
            .map_err(|e| anyhow!("Could not bind Stremio port {address}:{port}: {e}"))?;
        let bound = listener
            .server_addr()
            .to_ip()
            .context("Expected TCP listener")?;
        let app = App {
            installed: None,
            source,
            loader,
            port: bound.port(),
            address: bound.ip(),
            public: None,
            refresh_interval: Duration::ZERO,
            catalog: Mutex::default(),
            refresh_gate: Mutex::default(),
        };
        Ok(Self {
            listener: Arc::new(listener),
            closed: Arc::new(AtomicBool::new(false)),
            app: Arc::new(app),
        })
    }

    pub fn with_updates(mut self, root: PathBuf, release: String) -> Self {
        Arc::get_mut(&mut self.app)
            .expect("configure before sharing")
            .installed = Some((root, release));
        self
    }

    pub fn with_public_url(mut self, raw: &str) -> Result<Self> {
        let url = url::Url::parse(raw).with_context(|| format!("Invalid public URL {raw}"))?;
        anyhow::ensure!(
            matches!(url.scheme(), "http" | "https") && url.host().is_some(),
            "Public URL must be an http or https address: {raw}"
        );
        // Every link appends a path, so a query, fragment or credentials would corrupt or leak.
        anyhow::ensure!(
            url.query().is_none()
                && url.fragment().is_none()
                && url.username().is_empty()
                && url.password().is_none(),
            "Public URL must not contain a query, fragment or user name: {raw}"
        );
        Arc::get_mut(&mut self.app)
            .expect("configure before sharing")
            .public = Some(url.as_str().trim_end_matches('/').to_owned());
        Ok(self)
    }

    pub fn with_refresh_interval(mut self, interval: Duration) -> Self {
        Arc::get_mut(&mut self.app)
            .expect("configure before sharing")
            .refresh_interval = interval;
        self
    }

    pub fn port(&self) -> u16 {
        self.app.port
    }

    pub fn public_url(&self) -> Option<&str> {
        self.app.public.as_deref()
    }

    pub fn address(&self) -> IpAddr {
        self.app.address
    }

    pub fn shutdown(&self) {
        self.closed.store(true, Ordering::Release);
        self.listener.unblock();
    }

    pub fn serve(&self) -> Result<()> {
        // Coalesce wakeups. Expiry follows media deadlines and does not poll while idle.
        let (wake, activity) = mpsc::sync_channel(1);
        let app = self.app.clone();
        thread::Builder::new()
            .name("media-expiry".into())
            .spawn(move || {
                loop {
                    let next = app
                        .engines()
                        .iter()
                        .filter_map(|engine| engine.expire())
                        .min();
                    match next {
                        Some(delay) => {
                            if let Err(mpsc::RecvTimeoutError::Disconnected) =
                                activity.recv_timeout(delay)
                            {
                                break;
                            }
                        }
                        None => {
                            if activity.recv().is_err() {
                                break;
                            }
                        }
                    }
                }
            })?;
        while !self.closed.load(Ordering::Acquire) {
            let request = match self.listener.recv() {
                Ok(request) => request,
                Err(_) if self.closed.load(Ordering::Acquire) => break,
                Err(e) => return Err(e.into()),
            };
            let app = self.app.clone();
            let notify = wake.clone();
            thread::Builder::new()
                .name("addon-http".into())
                .spawn(move || app.handle(request, &notify))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::request_base;

    #[test]
    fn plain_host_gives_lan_url() {
        assert_eq!(
            request_base(None, None, Some("192.168.1.5:7000"), None, 7000),
            "http://192.168.1.5:7000"
        );
    }

    #[test]
    fn forwarded_headers_give_https_domain() {
        assert_eq!(
            request_base(
                None,
                Some("se.example.com"),
                Some("10.0.0.2:7000"),
                Some("https"),
                7000
            ),
            "https://se.example.com"
        );
    }

    #[test]
    fn forwarded_lists_use_first_value() {
        assert_eq!(
            request_base(
                None,
                Some(" a.example.com , b"),
                None,
                Some("https, http"),
                7000
            ),
            "https://a.example.com"
        );
    }

    #[test]
    fn invalid_host_falls_back_to_loopback() {
        for bad in ["evil.com/x", "a b", "user@host", "", "host:port"] {
            assert_eq!(
                request_base(None, None, Some(bad), None, 7000),
                "http://127.0.0.1:7000",
                "{bad}"
            );
        }
        assert_eq!(
            request_base(None, None, None, None, 7000),
            "http://127.0.0.1:7000"
        );
    }

    #[test]
    fn invalid_forwarded_host_uses_valid_host() {
        assert_eq!(
            request_base(
                None,
                Some("evil.com/x"),
                Some("192.168.1.5:7000"),
                None,
                7000
            ),
            "http://192.168.1.5:7000"
        );
    }

    #[test]
    fn unknown_proto_is_http() {
        assert_eq!(
            request_base(None, None, Some("h:1"), Some("javascript"), 7000),
            "http://h:1"
        );
    }

    #[test]
    fn ipv6_host_is_accepted() {
        assert_eq!(
            request_base(None, None, Some("[fd00::5]:7000"), None, 7000),
            "http://[fd00::5]:7000"
        );
    }

    #[test]
    fn public_url_wins_over_headers() {
        assert_eq!(
            request_base(
                Some("https://fixed.example.com"),
                Some("a.b"),
                Some("c.d"),
                Some("http"),
                7000
            ),
            "https://fixed.example.com"
        );
    }
}
