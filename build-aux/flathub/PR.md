# Flathub submission — CapivaRDP

Title for the pull request: **Add io.github.mateusseiboth.CapivaRDP**

## Steps

1. Log in at https://flathub.org with the GitHub account `mateusseiboth`
   (proves ownership of the `io.github.mateusseiboth.*` app ID).
2. Fork https://github.com/flathub/flathub **with all branches**, then:
   ```sh
   git clone --branch=new-pr git@github.com:mateusseiboth/flathub.git
   cd flathub
   git checkout -b capivardp
   cp ~/Dev/gnome/capivardp/build-aux/flathub/io.github.mateusseiboth.CapivaRDP.yml .
   cp ~/Dev/gnome/capivardp/build-aux/flathub/cargo-sources.json .
   git add . && git commit -m "Add io.github.mateusseiboth.CapivaRDP"
   git push -u origin capivardp
   ```
3. Open the pull request against the **`new-pr`** branch of `flathub/flathub`
   and paste the description below.
4. Answer review comments; comment `bot, build` on the PR to trigger a test build.

## Pull request description

CapivaRDP is a GNOME remote desktop (RDP) client written in Rust with
GTK 4 / libadwaita, built on FreeRDP 3. Sessions render inside the app window
(libfreerdp through a small C bridge); multi-monitor and RemoteApp sessions
use FreeRDP's own clients (`xfreerdp`, `sdl-freerdp`) bundled in the app.

- Upstream: https://github.com/mateusseiboth/capivardp
- License: GPL-3.0-or-later (FreeRDP: Apache-2.0)
- H.264 decoding comes from FFmpeg in `org.freedesktop.Platform.codecs-extra`;
  OpenH264 is **not** bundled.
- The Rust build is offline (`cargo-sources.json`).

### Permissions

| Permission | Why |
|---|---|
| `--share=network` | Connecting to RDP servers and gateways. |
| `--socket=wayland` + `--socket=x11` + `--share=ipc` | The UI is native Wayland. The bundled `xfreerdp` client (used for multi-monitor sessions spanning several outputs, and RemoteApp windows) is an X11 program that runs on XWayland, so X11 is needed **in addition** to Wayland, not as a fallback. |
| `--device=all` | GPU for VA-API H.264 decoding, webcam redirection (V4L2, MS-RDPECAM), USB device redirection (libusb) and smartcard readers. |
| `--socket=pulseaudio` | Remote audio playback and microphone redirection. |
| `--socket=pcsc` | Smartcard redirection. |
| `--socket=cups` | Printer redirection. |
| `--filesystem=home` | Drive redirection: users share arbitrary local folders with the remote machine (they show up as `\\tsclient\<name>`), plus a transfer folder for drag-and-drop file transfer. FreeRDP's drive channel needs direct POSIX access to the shared paths for the whole session, which document-portal paths do not cover reliably for whole directory trees. |
| `--filesystem=/run/media` | Sharing removable drives with the remote machine. |

Passwords are stored with the Secret portal (oo7); the accent color follows
the system (XDG portal).
