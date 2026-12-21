<div align="center">

<img src="assets/logo.svg" alt="Nagare logo" width="128" height="128">

# Nagare 流れ

**Let it flow.** A fast YouTube video and audio downloader written in Rust — one command for a song, a playlist, a whole channel or an M3U list, with a live terminal UI.

[![Latest release](https://img.shields.io/github/v/release/DanielPuertaBernal/nagare?style=flat-square&color=7aa2f7)](https://github.com/DanielPuertaBernal/nagare/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/DanielPuertaBernal/nagare/ci.yml?branch=main&style=flat-square&label=CI)](https://github.com/DanielPuertaBernal/nagare/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-bb9af7?style=flat-square)](LICENSE)
![Platforms](https://img.shields.io/badge/platforms-Linux%20%7C%20Windows-c0caf5?style=flat-square)
![Rust](https://img.shields.io/badge/rust-stable-9ece6a?style=flat-square)

[**Download for Linux**](https://github.com/DanielPuertaBernal/nagare/releases/latest/download/nagare) · [**Download for Windows**](https://github.com/DanielPuertaBernal/nagare/releases/latest/download/nagare.exe) · [Usage](#-usage) · [How it works](#-how-it-works) · [FAQ](#-faq)

</div>

---

> **Legal note:** Only download content you own or have permission to download; respect YouTube's Terms of Service and copyright.

## ✨ Why Nagare

| | |
|---|---|
| 🎵 **Video or audio** | `best`, `1080p`, `720p`… or audio only as **mp3**, **m4a** or **opus** (converted with ffmpeg), with title, artist, album and cover art embedded. |
| 📚 **Playlists, channels, M3U** | Paste a playlist or channel URL, or `nagare import` an `.m3u`/`.txt` list: `#EXTINF` titles name the files and each list gets its own folder. |
| ⚡ **Concurrent queue** | 3 parallel downloads by default, automatic retries with backoff, resumable partial files. |
| ⏭️ **Never twice** | A download archive (compatible with yt-dlp's) and existing-file checks skip what you already have. |
| 🏷️ **Clean file names** | Templates like `{artist} - {title}.{ext}`, "Official Video" noise removed, names safe on Linux and Windows. |
| 🖥️ **Terminal UI** | `nagare tui`: queue, per-item progress, speed and ETA in Tokyo Night colors. |
| 🔄 **Keeps working** | Extraction is delegated to [yt-dlp](https://github.com/yt-dlp/yt-dlp), which follows YouTube's changes within days. `nagare update-engine` keeps it current. |
| 🦀 **One small binary** | Written in Rust, no runtime to install besides yt-dlp and ffmpeg. |

## 📦 Install

1. Download the binary for your system from the [latest release](https://github.com/DanielPuertaBernal/nagare/releases/latest) (`nagare` for Linux x86_64, `nagare.exe` for Windows) and check it against `SHA256SUMS`:

   ```bash
   sha256sum -c SHA256SUMS --ignore-missing
   chmod +x nagare && mv nagare ~/.local/bin/
   ```

2. Get the engine and ffmpeg:

   | | Linux (Arch / Omarchy) | Windows |
   |---|---|---|
   | yt-dlp | `sudo pacman -S yt-dlp` or `nagare update-engine --install` | `nagare update-engine --install` |
   | ffmpeg | `sudo pacman -S ffmpeg` | `winget install Gyan.FFmpeg` |
   | JS runtime (recommended) | `sudo pacman -S deno` | `winget install DenoLand.Deno` |

   Recent yt-dlp versions need a JavaScript runtime for YouTube. Nagare uses deno if present, otherwise node or bun.

3. Check everything:

   ```bash
   nagare doctor
   ```

**From source:** `cargo install --git https://github.com/DanielPuertaBernal/nagare`

Prefer a window over a terminal? See [Desktop GUI](#️-desktop-gui).

## 🚀 Usage

```bash
# One video, best quality (mp4)
nagare get https://youtu.be/aqz-KE-bpKQ

# Cap the resolution, or take audio only
nagare get -q 720p https://www.youtube.com/watch?v=aqz-KE-bpKQ
nagare get --audio mp3 https://youtu.be/aqz-KE-bpKQ

# No URL? The first search result is used
nagare get --audio m4a "Big Buck Bunny Blender"

# Whole playlists and channels (each goes into its own folder)
nagare get --audio opus "https://www.youtube.com/playlist?list=PL..."
nagare get -q 1080p --limit 10 https://www.youtube.com/@BlenderOfficial

# Import M3U or text lists
nagare import --audio mp3 ~/Música/Parranda-Diciembre-2026/*.m3u

# File names with spaces: quote the name, keep ~/ outside the quotes
nagare import --audio mp3 -j 4 ~/Música/Parranda-Diciembre-2026/"00 Todo mezclado.m3u"

# See what would happen, without downloading (only names are looked up)
nagare import --dry-run --audio mp3 list.m3u

# Interactive queue
nagare tui --audio mp3 --import list.m3u
```

### Options for `get`, `import` and `tui`

| Option | Meaning |
|---|---|
| `-q, --quality` | `best`, `2160p`, `1440p`, `1080p`, `720p`, `480p`, `360p` or `audio` |
| `-a, --audio` | `mp3`, `m4a` or `opus` — audio only |
| `--container` | `mp4` (default), `mkv` or `webm` for video |
| `-o, --output` | Output folder |
| `-t, --template` | File name template, `/` creates sub-folders |
| `-j, --jobs` | Entries looked up and downloaded at once (default 3) |
| `--retries` | Retries per item (default 3) |
| `--limit` | Only the first N items of each playlist/channel |
| `--folder` | Put everything in this folder |
| `--no-organize` | No per-playlist/category folders |
| `--no-archive` | Ignore the download archive |
| `--dry-run` | Resolve and print destinations only |

### Other commands

| Command | What it does |
|---|---|
| `nagare info <url>` | Title, uploader, duration, the file name Nagare would use and every available format |
| `nagare update-engine` | Runs `yt-dlp -U`; with `--install` downloads the official yt-dlp release into Nagare's data folder and verifies its SHA-256 |
| `nagare doctor` | Checks yt-dlp, ffmpeg, the JS runtime, config and archive |
| `nagare config path\|show\|init` | Where the config lives, the effective values, or write the defaults |

### Import files

`nagare import` accepts extended M3U, plain M3U and text lists. Every non-comment line is a YouTube URL, a video id, a local media path (searched by its title) or search text.

```m3u
#EXTM3U
#PLAYLIST:El núcleo de fin de año
#EXTINF:187,Tony Camargo - El año viejo
https://www.youtube.com/watch?v=l2_uuh5u_68
#EXTINF:-1 group-title="Cumbia",Pastor López - Traicionera
ytsearch1:Pastor López Traicionera
Rodolfo Aicardi Adonde vas
```

- `#EXTINF` titles in `Artist - Title` form name the file and fill the tags.
- The folder is `group-title`, `#EXTGRP`, `#PLAYLIST`, or the file name.

### Output templates

Fields: `{title}` `{artist}` `{uploader}` `{channel}` `{id}` `{ext}` `{playlist}` `{playlist_index}` `{category}` `{upload_date}` `{year}` `{quality}`.

```bash
nagare get -t "{uploader}/{year} - {title}.{ext}" URL
nagare get -t "{playlist_index}. {title}" PLAYLIST_URL
```

`{artist}` and `{title}` come from (in order) import hints, YouTube Music metadata, an `Artist - Title` video title, then the uploader.

## 🖥️ Terminal UI

```
╭ 流れ Nagare ─────────────────────────────────────────────────────────────────╮
│2 active  5 queued  12 done  1 skipped  0 failed  → /home/me/Downloads/Nagare │
╰──────────────────────────────────────────────────────────────────────────────╯
╭ Queue (20) ──────────────────────────────────────────────────────────────────╮
│ status          title                       progress              speed  eta │
│▌↓ downloading   Tony Camargo - El año viejo ━━━━━━━━━╸──────── 48% 3.1 MiB/s │
│ ⚙ converting    Guillermo Buitrago - Grito… ━━━━━━━━━━━━━━━━━━━━ 100%       │
│ ✓ done          Billo's Caracas Boys - Año… ━━━━━━━━━━━━━━━━━━━━ 100%       │
╰──────────────────────────────────────────────────────────────────────────────╯
 a add   j/k move   r retry failed   c clear finished   q quit
```

Keys: **a** add a URL, playlist, channel or search · **j/k** or arrows move · **r** retry the selected failed item · **c** clear finished rows · **q** quit (asks again while downloads run).

## 🖼️ Desktop GUI

`nagare-gui` is a desktop window on top of the same engine: paste links, pick video or audio, choose a folder, and watch the queue. It uses the same config file, download archive and yt-dlp/ffmpeg setup as the command line.

| | Download |
|---|---|
| Linux x86_64 | [`nagare-gui`](https://github.com/DanielPuertaBernal/nagare/releases/latest/download/nagare-gui) |
| Windows x86_64 | [`nagare-gui.exe`](https://github.com/DanielPuertaBernal/nagare/releases/latest/download/nagare-gui.exe) |

Both files are listed in `SHA256SUMS` on the [release page](https://github.com/DanielPuertaBernal/nagare/releases/latest).

**Launch:** on Windows double-click `nagare-gui.exe` (no console window opens). On Linux:

```bash
chmod +x nagare-gui && ./nagare-gui
```

**In the window:**

- paste one or more links (video, playlist or channel), one per line; text that is not a link is searched on YouTube;
- choose **Video** (quality) or **Audio** (mp3, m4a, opus), and the output folder with **Browse...** (the default comes from your config);
- **Import list...** adds every entry of an `.m3u` or `.txt` file;
- the queue shows status, progress, speed and ETA per item; **Cancel all** stops everything, **Clear finished** tidies the list (failures stay), **Open folder** opens the output folder;
- if yt-dlp or ffmpeg is missing, a banner explains what to do; **Install yt-dlp** downloads Nagare's own copy.

**Linux runtime requirements:** a desktop session (Wayland or X11) with working OpenGL (Mesa or your GPU driver), `libxkbcommon`, and `xdg-desktop-portal` with a backend for your desktop (`xdg-desktop-portal-gtk`, `-gnome`, `-kde` or `-hyprland` plus `-gtk`) for the folder and file pickers. If the pickers do nothing, install a portal backend; typing the folder path in the text box always works. GTK is not required. Install ffmpeg as described above.

**From source:** the GUI is behind a cargo feature so the CLI build stays small:

```bash
cargo install --git https://github.com/DanielPuertaBernal/nagare --features gui --bin nagare-gui
```

## ⚙️ Configuration

`~/.config/nagare/config.toml` on Linux, `%APPDATA%\nagare\config.toml` on Windows. Create it with `nagare config init`; every key is optional.

```toml
output_dir = "~/Música/Nagare"
template = "{artist} - {title}.{ext}"
organize = true            # folder per playlist / import category
concurrency = 3
retries = 3
quality = "best"           # or 1080p, 720p, audio...
audio_format = "mp3"       # mp3 | m4a | opus
container = "mp4"          # mp4 | mkv | webm
embed_metadata = true
embed_thumbnail = true
archive = true             # archive_file defaults to ~/.local/share/nagare/archive.txt
backend = "yt-dlp"         # or "native" (experimental, metadata only)
# ytdlp_path = "/usr/bin/yt-dlp"
# ffmpeg_path = "C:\\ffmpeg\\bin"
js_runtime = "auto"        # auto | deno | node | bun | none
extra_args = []            # e.g. ["--cookies-from-browser", "firefox"]
```

## 🔧 How it works

```
 nagare get / import / tui
            │
   ┌────────▼────────┐   URL classes, M3U/TXT import, templates, archive
   │   Nagare core   │   concurrent queue, retries, progress events
   └────────┬────────┘
            │ Extractor trait
   ┌────────▼────────┐        ┌─────────────────────────────┐
   │ yt-dlp backend  │  -J →  │ metadata (title, formats…)   │
   │  (default)      │  ──→   │ --load-info-json → download  │
   └─────────────────┘        │ ffmpeg: merge / mp3 / tags   │
   ┌─────────────────┐        └─────────────────────────────┘
   │ native backend  │  rusty_ytdl, metadata only (feature `native`, experimental)
   └─────────────────┘
```

YouTube changes its player code, signature cipher, `n` throttling parameter and anti-bot tokens all the time; libraries that reimplement that logic break with every change. Nagare keeps that fragile part behind an `Extractor` trait and drives the actively maintained yt-dlp binary by default, while the queue, naming, archive, UI and configuration are Nagare's own Rust. The survey behind this decision is in [docs/RESEARCH.md](docs/RESEARCH.md).

Build the experimental pure-Rust backend with:

```bash
cargo build --release --features native
nagare info --backend native https://youtu.be/aqz-KE-bpKQ
```

## ❓ FAQ

**Downloads fail with HTTP 403 or "Sign in to confirm you're not a bot".** Update the engine (`nagare update-engine`), install deno, and if it persists pass your browser cookies: `extra_args = ["--cookies-from-browser", "firefox"]`.

**A playlist URL downloaded only one video.** `watch?v=…&list=…` links download the video; use the `playlist?list=…` link for the whole list.

**Where is the archive?** `nagare doctor` prints it. Delete a line (`youtube <id>`) to download that video again, or use `--no-archive`.

**Does it work with other sites?** Non-YouTube URLs are passed to yt-dlp unchanged, so most sites it supports work too.

## 🛠️ Development

```bash
cargo test                       # unit tests use fixtures, never the network
cargo clippy --all-targets -- -D warnings
cargo fmt --all -- --check
cargo test --features gui        # also builds the desktop GUI (nagare-gui)
```

Tests never download media: yt-dlp output is covered with JSON fixtures (metadata of the Creative Commons film *Big Buck Bunny* by the Blender Foundation) and an in-memory fake extractor. Pushing a `v*` tag builds `nagare` and `nagare-gui` (Linux x86_64) and `nagare.exe` and `nagare-gui.exe` (Windows) and publishes them with `SHA256SUMS`.

## 📄 License

[MIT](LICENSE) © 2026 Daniel Puerta.

Only download content you own or have permission to download; respect YouTube's Terms of Service and copyright.
