# Unraid and Docker

The container runs the StreamEast add-on on a server. Every Stremio app on your network can then install it, and no viewing device needs the Windows or Android helper.

The image is `ghcr.io/psubutai/sports-streamer:latest`. GitHub Actions builds a new image for each push to the `container` branch.

## Install on Unraid

1. On the Unraid console, download the template:

   ```sh
   wget -O /boot/config/plugins/dockerMan/templates-user/my-Sports-Streamer.xml \
     https://raw.githubusercontent.com/PSubutai/Sports-Streamer/container/unraid/sports-streamer.xml
   ```

2. Open **Docker → Add Container**.
3. In **Template**, select **Sports-Streamer**.
4. Keep **Add-on port** at `7000`, or set a different host port.
5. Leave **Public URL** empty. See [Addresses](#addresses).
6. Select **Apply**.

When a new image is available, the Docker page shows **update ready**.

## Install with Docker Compose

```sh
docker compose up -d
```

The compose file in this repository names the published image and also this folder as a build source. To build the image from this folder, run `docker compose up -d --build`.

## Add the add-on to Stremio

On your network, open **Add-ons** in Stremio and install this address:

```
http://<unraid-ip>:7000/manifest.json
```

Then open **Discover → TV → StreamEast**.

Some Stremio apps accept only HTTPS add-on addresses from other devices. This is not verified for each app. If an app refuses the `http://` address, use an HTTPS address through a reverse proxy.

## HTTPS with Pangolin

1. In Pangolin, add an HTTP resource for a domain, for example `streameast.example.com`.
2. Set the target to `http://<unraid-ip>:7000`.
3. Turn off authentication for this resource, or add a rule that lets all paths through without a login. Stremio cannot sign in, so a login page stops the add-on.
4. In Stremio, install `https://streameast.example.com/manifest.json`.

The Pangolin rule names above are not verified against your Pangolin version.

**Warning:** A public address with no login lets anyone with the URL use the add-on. This has these risks:

- All video goes through your server and uses your upload bandwidth.
- Each new game lookup makes your server send requests to the StreamEast site. Many lookups can get your home IP address blocked by the site.
- Many requests use CPU on your server.

Keep the URL private. Also limit access with Pangolin rules, for example an IP allowlist or a rate limit. The add-on reuses the schedule for 60 seconds (`STREAMEAST_CATALOG_REFRESH`), so repeated catalog requests do not reach the StreamEast site.

## Addresses

The add-on puts its own address into each catalog poster and each playback link. With **Public URL** empty, it uses the address of each request:

- A request on your network gets `http://<unraid-ip>:7000` links.
- A request through Pangolin gets `https://<domain>` links. The add-on reads the `X-Forwarded-Host` and `X-Forwarded-Proto` headers from the proxy.

One container thus serves both. Set **Public URL** only if your proxy does not send these headers. Then all links use that address.

## Settings

| Variable | Default | Use |
| --- | --- | --- |
| `STREAMEAST_PUBLIC_URL` | empty | A fixed address for all links. |
| `STREAMEAST_MIRROR` | empty | A listed mirror origin to try first. |
| `STREAMEAST_CATALOG_REFRESH` | `60` | Seconds to reuse the StreamEast schedule. `0` fetches it for each catalog request. |
| `STREAMEAST_PORT` | `7000` | The port inside the container. |
| `STREAMEAST_BIND` | `0.0.0.0` | The listen address inside the container. |

An empty variable counts as unset. For most variables, unset means the default in this table. `STREAMEAST_BIND` is different: the image sets `0.0.0.0`, but an empty value means `127.0.0.1`. Then other devices cannot reach the add-on, and the health check still shows **healthy**. Do not add `STREAMEAST_BIND` to the template unless you need a specific address.

To change the port inside the container, use `STREAMEAST_PORT`, not a `--port` flag in **Post Arguments**. The health check reads `STREAMEAST_PORT` only. To change only the port on the Unraid server, change **Add-on port** in the template.

## Diagnostics

Open `http://<unraid-ip>:7000/diagnostics.json`. [Playback](playback.md#diagnostics) explains the fields.

## Update from upstream

This repository is a copy of [streameast-on-stremio](https://github.com/OhOkThisIsFine/streameast-on-stremio). The container changes are separate commits on the `container` branch. To take a new upstream release:

```sh
git fetch upstream
git rebase upstream/main
cargo test --lib --bin streameast --test server
git push --force-with-lease origin container
```

The push starts a new image build.

`README.md` is specific to this project. If the rebase stops on a `README.md` conflict, keep this project's version: `git checkout --theirs README.md`, then `git add README.md` and `git rebase --continue`. During a rebase, `--theirs` is the commit that is being replayed, so it is this project's README.
