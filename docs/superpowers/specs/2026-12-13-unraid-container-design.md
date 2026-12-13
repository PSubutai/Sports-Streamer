# StreamEast add-on in a container on Unraid

## Intent

Run the StreamEast Stremio add-on as one Docker container on an Unraid server. Every Stremio client on the LAN, and remote clients through the Pangolin reverse proxy, install the add-on from that container. No viewing device needs the Windows helper or the Android app.

## Goals

- The add-on runs on Linux in a container and serves catalog, meta, stream, poster and live playback routes.
- One container serves LAN clients (`http://<unraid-ip>:7000`) and Pangolin clients (`https://<domain>`) at the same time.
- Upstream releases stay easy to merge: changes are small, separate commits on the `container` branch.
- Default upstream behavior (loopback bind, `127.0.0.1` URLs) stays the same when the new options are not used.

- Install from the Unraid Docker page with a template that pulls a published image from GHCR.

## Non-goals

- No browser interface or in-browser video player.
- No Windows launcher, live worker updates or Android work in the container.
- No authentication. Stremio cannot send credentials. Access control belongs to Pangolin.

## Approaches

**Public address in playback URLs**

1. Per request, from `X-Forwarded-Host`/`Host` and `X-Forwarded-Proto` (chosen). One container serves LAN and proxy clients. A `--public-url` option overrides it.
2. A fixed `PUBLIC_URL` only. Simpler, but one container serves one address, so LAN clients go out through Pangolin.

**Code location**

1. Upstream clone in this folder, changes as commits on a `container` branch, rebased on new upstream releases (chosen).
2. A `Dockerfile` plus a patch file applied to a pinned upstream download. Smaller folder, but the patch can fail silently after upstream changes, and it is harder to test.

**Image delivery for the Unraid template**

1. GHCR, built by GitHub Actions in the user's `Sports-Streamer` repository (chosen). Unraid pulls by name and shows updates.
2. A local `docker build` on Unraid. No GitHub, but manual rebuilds, and Unraid can fail to pull a local-only tag.

## Design

### Rust changes

- `main.rs`: add `--bind ADDR` (default `127.0.0.1`) and `--public-url URL`. Also read `STREAMEAST_BIND`, `STREAMEAST_PORT`, `STREAMEAST_PUBLIC_URL`, `STREAMEAST_MIRROR` so the Unraid UI can set them as variables. Command-line flags win over variables.
- `server.rs`: `Server::bind` and `with_source` take the bind address. `App` keeps an optional fixed public URL. `route` receives the base URL for each request:
  - fixed public URL, if set;
  - else `{proto}://{host}`, where `proto` is the first `X-Forwarded-Proto` value (`http` or `https` only, else `http`) and `host` is the first `X-Forwarded-Host` value, else `Host`;
  - `host` must match `^[A-Za-z0-9.\-]+(:\d+)?$` or a bracketed IPv6 form; else the fallback `http://127.0.0.1:{port}`.
- The startup message prints the install URL for the real bind and public address.
- Tests in `tests/server.rs` cover: forwarded headers produce `https://domain` stream and poster URLs; the plain `Host` header produces a LAN URL; a bad `Host` value falls back; a fixed public URL wins over headers.

### Container

- Multi-stage `Dockerfile`:
  - build stage: official Rust image, `cargo build --release --bin streameast`, with a dependency cache layer;
  - runtime stage: Debian slim with Node.js 26 (the upstream pinned major version) and `ffmpeg` from apt;
  - runs as a non-root user, exposes port 7000, `HEALTHCHECK` on `/manifest.json`;
  - entry: `streameast --bind 0.0.0.0 --port 7000`.
- `docker-compose.yml` for the Unraid Compose Manager plugin: builds from this folder, maps port 7000, sets `restart: unless-stopped`, lists the optional variables.
- `.dockerignore` excludes `target/`, `android/`, `installer/` and `.git/`.

### Image publication

- Repository: `github.com/PSubutai/Sports-Streamer`. The `container` branch is pushed there as the default branch. The upstream remote stays named `upstream`.
- `.github/workflows/container.yml`: on a push to the default branch, on a `v*` tag and on manual dispatch, build the image and push it to `ghcr.io/psubutai/sports-streamer` with the tags `latest`, the short commit SHA and the version tag. It uses the built-in `GITHUB_TOKEN` with `packages: write`. The image carries the `org.opencontainers.image.source` label so the package links to the repository.
- The package must be public, or Unraid must log in to GHCR.

### Unraid template

- `unraid/sports-streamer.xml`, a Docker template for the Unraid Docker page:
  - `Repository`: `ghcr.io/psubutai/sports-streamer:latest`;
  - network `bridge`, port 7000 mapped to a configurable host port;
  - optional variables `STREAMEAST_PUBLIC_URL` and `STREAMEAST_MIRROR`;
  - `WebUI` points to `http://[IP]:[PORT:7000]/manifest.json`;
  - `Support`, `Project`, `Overview`, `Category` and an icon URL.
- `docs/unraid.md` explains how to install it: copy the XML to `/boot/config/plugins/dockerMan/templates-user/` on the flash drive, or add the repository as a template repository, then choose it in **Add Container**.

### Documentation

- `docs/unraid.md`: build and start on Unraid, LAN install URL, Pangolin setup (HTTPS resource to port 7000, keep the add-on routes reachable without a login page), the bandwidth warning for a public URL, and how to rebase onto a new upstream release.
- One link from `README.md` to `docs/unraid.md`.

## Left to the builder

- Exact base image tags (verify that they exist at build time).
- How `--bind` and the variables are parsed, if the behavior above holds.
- Whether the full upstream test suite runs on Linux. Run the server tests at a minimum. Windows-only tests (installer, launcher, mpv) can stay skipped.

## Open items

- The Stremio HTTPS requirement for remote add-ons is recalled, not verified. LAN `http://` install must be tested on a real client.
- Pangolin's per-resource rules for a login-free path are not verified. The user configures them.
