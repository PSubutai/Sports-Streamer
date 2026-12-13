# Unraid Container Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Run the StreamEast Stremio add-on in a Docker container on Unraid, installed from an Unraid template that pulls a GHCR image.

**Architecture:** Two small Rust changes make the server bind a configurable address and build playback URLs from each request's forwarded headers. A multi-stage Dockerfile packages the binary with Node.js 26 and FFmpeg. GitHub Actions tests, builds and pushes the image; an Unraid XML template points to it.

**Tech Stack:** Rust 2024 (`tiny_http`, `reqwest` for tests), Docker (Debian trixie), Node.js 26, GitHub Actions, Unraid dockerMan XML.

**Spec:** `docs/superpowers/specs/2026-12-13-unraid-container-design.md`

## Global Constraints

- Without the new options, behavior stays the same as upstream: bind `127.0.0.1`, URLs `http://127.0.0.1:{port}`.
- Keep `Server::bind(port, preferred)` and `Server::with_source(port, source, loader)` signatures. Callers in `src/android.rs`, `tests/*.rs` must compile unchanged.
- Variables: `STREAMEAST_BIND`, `STREAMEAST_PORT`, `STREAMEAST_PUBLIC_URL`, `STREAMEAST_MIRROR`. Flags win over variables. An empty variable counts as unset.
- Forwarded proto: only `http` or `https`, else `http`. Host must match `^[A-Za-z0-9.\-]+(:\d+)?$` or `^\[[0-9A-Fa-f:.]+\](:\d+)?$`, else fallback `http://127.0.0.1:{port}`.
- Image: `ghcr.io/psubutai/sports-streamer`, tags `latest`, short SHA, and `v*` tag. Container port 7000. Non-root user.
- Repository: `github.com/PSubutai/Sports-Streamer`, default branch `container`. Remote `upstream` stays.
- No commit message mentions Claude or Anthropic.

## Review Focus

1. Unraid passes empty strings for unset template variables. `STREAMEAST_PUBLIC_URL=""` must mean "derive from request", not an error. (Task 2 test `empty_variables_are_unset`.)
2. Pangolin/Traefik can send comma-separated `X-Forwarded-Host`/`X-Forwarded-Proto` lists. Use the first value, trimmed. (Task 1 test `forwarded_lists_use_first_value`.)
3. A public URL with a trailing slash (`https://x/`) must not produce `https://x//live/...`. (Task 1 test `public_url_wins_and_trailing_slash_is_trimmed`.)
4. `Host` with header injection characters (`evil.com/x`, spaces, `@`) must not reach a URL. (Task 1 test `invalid_host_falls_back_to_loopback`.)
5. The health check must follow `STREAMEAST_PORT` if the user changes it. (Task 3 verification step with `STREAMEAST_PORT=7100`.)

---

### Task 1: Configurable bind address and per-request base URL

**Files:**
- Modify: `src/server.rs` (`App`, `App::route`, `App::handle`, `Server::with_source`, new `Server::listen`, new `Server::with_public_url`, new `request_base`)
- Test: `src/server.rs` (`#[cfg(test)] mod tests`), `tests/server.rs`

**Interfaces:**
- Produces:
  - `pub fn listen(address: IpAddr, port: u16, preferred: String) -> Result<Self>`; `bind` calls it with `Ipv4Addr::LOCALHOST`.
  - `pub fn with_source_at(address: IpAddr, port: u16, source, loader) -> Result<Self>`; `with_source` calls it with loopback.
  - `pub fn with_public_url(self, url: &str) -> Result<Self>` — parses with `url::Url`, requires scheme `http`/`https` and a host, stores it without trailing `/`. Mirrors `with_updates` (uses `Arc::get_mut`).
  - `pub fn address(&self) -> IpAddr` (actual bound address).
  - `fn request_base(public: Option<&str>, forwarded_host: Option<&str>, host: Option<&str>, forwarded_proto: Option<&str>, port: u16) -> String` (private, pure).
- `App.base: String` becomes `App.public: Option<String>`; `route(&self, path: &str, base: &str)`.

- [ ] **Step 1: Write unit tests for `request_base` in `src/server.rs`**

```rust
#[test] fn plain_host_gives_lan_url() {
    assert_eq!(request_base(None, None, Some("192.168.1.5:7000"), None, 7000), "http://192.168.1.5:7000");
}
#[test] fn forwarded_headers_give_https_domain() {
    assert_eq!(request_base(None, Some("se.example.com"), Some("10.0.0.2:7000"), Some("https"), 7000), "https://se.example.com");
}
#[test] fn forwarded_lists_use_first_value() {
    assert_eq!(request_base(None, Some(" a.example.com , b"), None, Some("https, http"), 7000), "https://a.example.com");
}
#[test] fn invalid_host_falls_back_to_loopback() {
    for bad in ["evil.com/x", "a b", "user@host", "", "host:port"] {
        assert_eq!(request_base(None, None, Some(bad), None, 7000), "http://127.0.0.1:7000");
    }
    assert_eq!(request_base(None, None, None, None, 7000), "http://127.0.0.1:7000");
}
#[test] fn unknown_proto_is_http() {
    assert_eq!(request_base(None, None, Some("h:1"), Some("javascript"), 7000), "http://h:1");
}
#[test] fn ipv6_host_is_accepted() {
    assert_eq!(request_base(None, None, Some("[fd00::5]:7000"), None, 7000), "http://[fd00::5]:7000");
}
```

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test --lib server::tests`
Expected: compile error, `request_base` not found.

- [ ] **Step 3: Implement `request_base`, `listen`, `with_source_at`, `with_public_url`, `address`; pass the base into `route` from `handle`**

`handle` reads headers with `request.headers().iter().find(|h| h.field.equiv("X-Forwarded-Host"))`. `public` wins over all headers. Replace both `&self.base` uses in `route` with the `base` argument. Error text in `listen`: `"Could not bind Stremio port {address}:{port}: {e}"`.

- [ ] **Step 4: Run the unit tests**

Run: `cargo test --lib server::tests`
Expected: 6 passed.

- [ ] **Step 5: Write integration tests in `tests/server.rs`**

Use the existing `Local::start()` and add `Local::get_with(&self, path, headers: &[(&str, &str)]) -> Value`.

```rust
#[test] fn forwarded_requests_get_public_stream_and_poster_urls() {
    // GET PATH with X-Forwarded-Host: se.example.com, X-Forwarded-Proto: https
    // assert streams[0]["url"] starts with "https://se.example.com/live/" and ends with "/index.m3u8"
    // GET /catalog/tv/sports.json with the same headers
    // assert every metas[i]["poster"] starts with "https://se.example.com/poster/"
}
#[test] fn public_url_wins_and_trailing_slash_is_trimmed() {
    // Server::with_source(0, ..)?.with_public_url("https://fixed.example.com/")?
    // request with X-Forwarded-Host: other.example.com
    // assert stream url starts with "https://fixed.example.com/live/" and has no "//live"
}
#[test] fn public_url_rejects_other_schemes() {
    // assert Server::with_source(0, ..)?.with_public_url("ftp://x").is_err()
    // assert ...with_public_url("not a url").is_err()
}
#[test] fn listen_on_all_interfaces_reports_address() {
    // Server::with_source_at("0.0.0.0".parse()?, 0, ..)?; assert address().is_unspecified()
    // GET http://127.0.0.1:{port}/manifest.json returns 200
}
```

The existing `selection()` helper keeps `strip_prefix(&self.base)`, so the current tests also prove that plain loopback requests still get `http://127.0.0.1:{port}`.

- [ ] **Step 6: Run the server tests**

Run: `cargo test --test server`
Expected: all upstream tests and the 4 new tests pass.

- [ ] **Step 7: Commit**

```bash
git add src/server.rs tests/server.rs
git commit -m "feat: configurable bind address and per-request public base URL"
```

### Task 2: Command-line flags and environment variables

**Files:**
- Modify: `src/main.rs`
- Test: `src/main.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: `Server::listen`, `Server::with_public_url`, `Server::address` from Task 1.
- Produces: `struct Options { bind: IpAddr, port: u16, mirror: String, public_url: Option<String>, parent_pipe: bool }` and `fn options(args: impl Iterator<Item = String>, var: impl Fn(&str) -> Option<String>) -> Result<Option<Options>>` (`None` when `--help`/`--version` printed). `main` calls it with `std::env::args().skip(1)` and `|k| std::env::var(k).ok()`.

- [ ] **Step 1: Write unit tests**

```rust
#[test] fn defaults_match_upstream()      // no args, no vars: bind 127.0.0.1, port 7000, mirror "", public None
#[test] fn variables_apply()              // STREAMEAST_BIND=0.0.0.0, STREAMEAST_PORT=7100, STREAMEAST_PUBLIC_URL=https://x, STREAMEAST_MIRROR=https://m/
                                          // -> 0.0.0.0, 7100, Some("https://x"), "https://m"
#[test] fn flags_win_over_variables()     // STREAMEAST_PORT=7100 + "--port 7200" -> 7200; "--bind=::" -> "::"
#[test] fn empty_variables_are_unset()    // every STREAMEAST_* = "" -> same as defaults_match_upstream
#[test] fn bad_values_are_errors()        // "--bind nope", STREAMEAST_PORT=x, "--public-url" with no value -> Err
```

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test --bin streameast`
Expected: compile error, `options` not found.

- [ ] **Step 3: Implement `options` and update `main`**

Variables set the starting values, then the existing flag loop overrides them. Add `--bind` and `--public-url` to the loop and to `--help`. Startup message: `Install in Stremio at {url}/manifest.json`, where `url` is the public URL, else `http://127.0.0.1:{port}` for a loopback bind, else `http://<server-address>:{port}`. Keep the `--parent-pipe` and `--playback-worker` paths unchanged.

- [ ] **Step 4: Run the tests**

Run: `cargo test --bin streameast; cargo test --test server; cargo test --lib`
Expected: all pass.

- [ ] **Step 5: Manual check**

Run: `STREAMEAST_BIND=0.0.0.0 STREAMEAST_PORT=7100 cargo run --bin streameast`, then `curl -H "X-Forwarded-Host: a.b" -H "X-Forwarded-Proto: https" http://127.0.0.1:7100/manifest.json`.
Expected: banner `Install in Stremio at http://<server-address>:7100/manifest.json`; manifest JSON returned.

- [ ] **Step 6: Commit**

```bash
git add src/main.rs
git commit -m "feat: bind, public URL and environment variable options"
```

### Task 3: Container image

**Files:**
- Create: `Dockerfile`, `.dockerignore`, `docker-compose.yml`

**Interfaces:**
- Consumes: `streameast --bind 0.0.0.0` and the `STREAMEAST_*` variables from Task 2.
- Produces: an image that later tasks build and push; listens on `${STREAMEAST_PORT:-7000}`.

- [ ] **Step 1: Verify base image tags exist**

Run: `wsl docker manifest inspect rust:1-trixie` and `wsl docker manifest inspect node:26-trixie-slim`.
Expected: both return a manifest. If one is missing, use the nearest existing Debian tag pair (same Debian release in both stages) and note it.

- [ ] **Step 2: Write `Dockerfile`**

- Stage `build` (`rust:1-trixie`): copy `Cargo.toml`, `Cargo.lock`; build a stub `src/main.rs` + `src/lib.rs` to cache dependencies; copy `src/`; `cargo build --release --locked --bin streameast`.
- Stage runtime (`node:26-trixie-slim`): `apt-get install --no-install-recommends ffmpeg ca-certificates`, clean apt lists; copy the binary to `/usr/local/bin/streameast`; `ENV STREAMEAST_BIND=0.0.0.0 STREAMEAST_PORT=7000`; `USER node`; `WORKDIR /home/node`; `EXPOSE 7000`; `LABEL org.opencontainers.image.source=https://github.com/PSubutai/Sports-Streamer`.
- `HEALTHCHECK --interval=30s --timeout=5s CMD node -e "fetch('http://127.0.0.1:'+(process.env.STREAMEAST_PORT||7000)+'/manifest.json').then(r=>process.exit(r.ok?0:1),()=>process.exit(1))"`.
- `ENTRYPOINT ["streameast"]`.

- [ ] **Step 3: Write `.dockerignore`** (`target/`, `android/`, `installer/`, `.git/`, `docs/`, `scripts/`; keep `tests/` because `Cargo.toml` names `tests/upgrade.rs` as an explicit target, and the dependency-cache stub must also create `src/bin/streameast-launcher.rs`) and **`docker-compose.yml`** (`build: .`, `image: ghcr.io/psubutai/sports-streamer:latest`, `ports: ["7000:7000"]`, `restart: unless-stopped`, commented `STREAMEAST_PUBLIC_URL` and `STREAMEAST_MIRROR`).

- [ ] **Step 4: Build and run**

Run: `wsl docker build -t sports-streamer:test .` then `wsl docker run -d --name sst -p 7000:7000 sports-streamer:test`.
Expected: build succeeds; after 40 s `docker inspect -f '{{.State.Health.Status}}' sst` prints `healthy`.

- [ ] **Step 5: Check the routes and Node from the container**

Run: `curl http://127.0.0.1:7000/manifest.json`, `curl -H "X-Forwarded-Host: se.example.com" -H "X-Forwarded-Proto: https" http://127.0.0.1:7000/catalog/tv/sports.json`, `docker exec sst node --version`, `docker exec sst id -u`.
Expected: manifest JSON; catalog posters start with `https://se.example.com/` (or a 502 if the upstream site is down, which is not a container fault); Node `v26.*`; uid not `0`.

- [ ] **Step 6: Check a changed port**

Run: `docker run -d --name sst2 -e STREAMEAST_PORT=7100 -p 7100:7100 sports-streamer:test`; wait 40 s; check health.
Expected: `healthy`. Remove both containers.

- [ ] **Step 7: Commit**

```bash
git add Dockerfile .dockerignore docker-compose.yml
git commit -m "build: container image with Node.js 26 and FFmpeg"
```

### Task 4: Image workflow, Unraid template and documentation

**Files:**
- Create: `.github/workflows/container.yml`, `unraid/sports-streamer.xml`, `docs/unraid.md`
- Modify: `README.md` (one link line)

**Interfaces:**
- Consumes: `Dockerfile` from Task 3.

- [ ] **Step 1: Write `.github/workflows/container.yml`**

Triggers: `push` to `container`, tags `v*`, `workflow_dispatch`. Job `test` (`ubuntu-latest`): `cargo test --lib --bin streameast --test server`. Job `image` (`needs: test`, `permissions: packages: write, contents: read`): `docker/setup-buildx-action`, `docker/login-action` (ghcr.io, `github.actor`, `secrets.GITHUB_TOKEN`), `docker/metadata-action` (image `ghcr.io/psubutai/sports-streamer`; tags `type=raw,value=latest,enable={{is_default_branch}}`, `type=sha`, `type=ref,event=tag`), `docker/build-push-action` with `cache-from/to: type=gha`. Use the current major version of each action (check each action's README for its current major).

- [ ] **Step 2: Write `unraid/sports-streamer.xml`**

`<Container version="2">` with `Name` `Sports-Streamer`, `Repository` `ghcr.io/psubutai/sports-streamer:latest`, `Registry` `https://github.com/PSubutai/Sports-Streamer/pkgs/container/sports-streamer`, `Network` `bridge`, `Support`/`Project` `https://github.com/PSubutai/Sports-Streamer`, `Overview` (one paragraph, says it is a Stremio add-on), `Category` `MediaServer:Video`, `WebUI` `http://[IP]:[PORT:7000]/manifest.json`, `Icon` (raw GitHub URL to `unraid/icon.png`, created from upstream `android/res/drawable` art only if an icon file exists; otherwise omit `Icon`). `Config` entries:
- `Port` 7000 → 7000, TCP, `Display="always"`, `Required="true"`;
- `Variable` `STREAMEAST_PUBLIC_URL`, empty default, `Required="false"`, description: leave empty to detect from each request;
- `Variable` `STREAMEAST_MIRROR`, empty default, `Display="advanced"`, `Required="false"`.

- [ ] **Step 3: Validate the template XML**

Run: `python -c "import xml.etree.ElementTree as E; r=E.parse('unraid/sports-streamer.xml').getroot(); print(r.find('Repository').text)"`
Expected: `ghcr.io/psubutai/sports-streamer:latest`.

- [ ] **Step 4: Write `docs/unraid.md` and the README link**

Sections: Install the template (copy XML to `/boot/config/plugins/dockerMan/templates-user/my-sports-streamer.xml`, then Docker → Add Container → select it); Add to Stremio on the LAN (`http://<unraid-ip>:7000/manifest.json`); HTTPS with Pangolin (resource to `<unraid-ip>:7000`, the add-on cannot pass a login page, so allow the add-on paths without login; anyone with the URL can use your bandwidth); Diagnostics (`/diagnostics.json`); Updating from upstream (`git fetch upstream`, `git rebase upstream/main`, push, workflow republishes; Unraid shows an update). README gets one line under the Windows section: `Unraid / Docker: see [docs/unraid.md](docs/unraid.md).`

- [ ] **Step 5: Commit**

```bash
git add .github/workflows/container.yml unraid/ docs/unraid.md README.md docs/superpowers/
git commit -m "ci: publish image to GHCR; add Unraid template and setup guide"
```

### Task 5: Publish

- [ ] **Step 1: Create the repository and push**

Run: `gh repo create PSubutai/Sports-Streamer --<visibility> --source . --remote origin --push` (visibility as the user chose), then `gh repo edit PSubutai/Sports-Streamer --default-branch container`.
Expected: repository exists; `git remote -v` shows `origin` and `upstream`.

- [ ] **Step 2: Watch the workflow**

Run: `gh run watch --repo PSubutai/Sports-Streamer --exit-status`.
Expected: `test` and `image` jobs succeed.

- [ ] **Step 3: Check the package**

Run: `gh api /user/packages/container/sports-streamer --jq .visibility` and `wsl docker pull ghcr.io/psubutai/sports-streamer:latest` (logged out).
Expected: the pull succeeds when the package is public. If it is private, tell the user how to make it public in the package settings.
