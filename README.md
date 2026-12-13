# Sports Streamer

Sports Streamer runs a StreamEast add-on for Stremio on your own server. You install it once, as a Docker container on Unraid or any Docker host. Then every Stremio app on your network, or through your reverse proxy, can watch live games from it.

The add-on finds the free streams for each game and switches to a backup server when a stream stalls. No viewing device needs a helper app.

This project is not affiliated with StreamEast or Stremio.

## How it works

1. Stremio asks the add-on for the game schedule. The add-on reads it from the StreamEast mirrors.
2. When you open a game, the add-on looks up the available stream servers.
3. Stremio plays the stream through the add-on. The add-on monitors backup servers and changes to one when the active stream fails.

All video goes through the container. Put it on a server with enough upload bandwidth for the devices that watch.

## Install on Unraid

1. On the Unraid console, download the template:

   ```sh
   wget -O /boot/config/plugins/dockerMan/templates-user/my-Sports-Streamer.xml \
     https://raw.githubusercontent.com/PSubutai/Sports-Streamer/container/unraid/sports-streamer.xml
   ```

2. Open **Docker → Add Container** and select **Sports-Streamer** in **Template**.
3. Select **Apply**.

[Unraid and Docker](docs/unraid.md) has the full setup, the settings and the HTTPS steps.

## Install with Docker

```sh
docker run -d --name sports-streamer -p 7000:7000 --restart unless-stopped \
  ghcr.io/psubutai/sports-streamer:latest
```

Or use the [`docker-compose.yml`](docker-compose.yml) in this repository.

## Add it to Stremio

1. In Stremio, open **Add-ons**.
2. Install `http://<server-ip>:7000/manifest.json`.
3. Open **Discover → TV → StreamEast**, choose a game and select **Watch Live**.

Some Stremio apps can refuse an `http://` add-on from another device. In that case, use an HTTPS address through a reverse proxy, for example Pangolin, Nginx Proxy Manager or SWAG. The add-on reads the proxy headers, so one container serves your LAN and your HTTPS address at the same time.

**Warning:** Do not publish the address without access limits. Anyone with the URL can use your bandwidth and make your server send requests to StreamEast. [Unraid and Docker](docs/unraid.md#https-with-pangolin) explains the risks.

## Settings

| Variable | Default | Use |
| --- | --- | --- |
| `STREAMEAST_PUBLIC_URL` | empty | A fixed address for all links. Leave empty to use the address of each request. |
| `STREAMEAST_CATALOG_REFRESH` | `60` | Seconds to reuse the StreamEast schedule. |
| `STREAMEAST_MIRROR` | empty | A listed mirror origin to try first. |
| `STREAMEAST_PORT` | `7000` | The port inside the container. |

## Diagnostics

Open `http://<server-ip>:7000/diagnostics.json`. [Playback and diagnostics](docs/playback.md) explains the fields.

## Image and updates

GitHub Actions tests each push to the `container` branch and publishes the image to `ghcr.io/psubutai/sports-streamer`. Unraid shows **update ready** when a new image is available.

## Credits

Sports Streamer is based on [streameast-on-stremio](https://github.com/OhOkThisIsFine/streameast-on-stremio) by OhOkThisIsFine. That project also supplies a Windows installer and an Android app that run the add-on on the viewing device. This repository adds the server mode, the container image and the Unraid template. It takes new upstream releases with `git rebase`. [Unraid and Docker](docs/unraid.md#update-from-upstream) has the steps.

[Build from source](docs/development.md) · [Design goals](docs/project-philosophy.md)
