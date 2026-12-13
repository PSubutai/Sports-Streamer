# StreamEast for Stremio

Watch StreamEast in Stremio. The local helper finds streams and switches servers automatically. I am COMPLETELY unaffiliated with StreamEast.

**[Windows x64 installer](https://github.com/OhOkThisIsFine/streameast-on-stremio/releases/latest/download/StreamEast-Setup.exe)** · **[Android phone and Android TV installer (APK)](https://github.com/OhOkThisIsFine/streameast-on-stremio/releases/latest/download/StreamEast-Android.apk)**

## Windows Setup

1. Install [Stremio Desktop](https://www.stremio.com/downloads) if you don’t have it.
2. Run `StreamEast-Setup.exe`. Setup opens Stremio on install.
3. Select **Install** in Stremio.
4. Open **Discover → TV → StreamEast**, choose a game and select **Watch Live**.

If the prompt doesn’t appear, open **StreamEast for Stremio** from the Start menu. 
In **Add-ons → Add add-on**, paste `http://127.0.0.1:7000/manifest.json` and choose **Install**.

## Unraid and Docker

Run the add-on on a server for all devices on your network. See [Unraid and Docker](docs/unraid.md).

## Android phones and Android TV

1. Install Stremio and the APK above on the same device (Android 8 or newer). If you previously installed a debug APK, uninstall that helper once because the release uses a different signing key.
2. Open **StreamEast** and wait for **Ready on this device**. The helper runs locally, so your PC can stay off.
3. Select **Open in Stremio**. If prompted, install the add-on. If the link doesn't open, add `http://127.0.0.1:7000/manifest.json` manually. On TV you can use a Stremio account that already has the add-on.
4. Open **Discover → TV → StreamEast**, choose a game and select **Watch Live**.

Open StreamEast again after restarting the device. To update, install the latest APK between games. To stop the helper, open StreamEast and select **Stop helper**.

## Windows updates and removal

Run the latest installer to update. To remove it: uninstall the add-on in Stremio, quit Stremio from the tray, then uninstall **StreamEast for Stremio** from Windows via normal Windows uninstall.

[Build from source](docs/development.md) · [Playback and diagnostics](docs/playback.md) · [Design goals](docs/project-philosophy.md)
