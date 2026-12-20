# Research: existing YouTube downloaders (inspiration only)

Survey done on 2026-12-20 with the GitHub API (stars, last push, license) and
each project's README and issue tracker. **No code was copied into Nagare.**
These projects shaped the design; every line in this repository was written
for Nagare.

## Projects

| Project | Language | Stars | Last push | License | How it gets streams |
| --- | --- | ---: | --- | --- | --- |
| [yt-dlp/yt-dlp](https://github.com/yt-dlp/yt-dlp) | Python | ~217k | 2026-12-18 | Unlicense | Own extractors, player-JS solver (EJS) via an external JS runtime |
| [DzenanJupic/rustube](https://github.com/DzenanJupic/rustube) | Rust | 276 | 2024-07-05 | Apache-2.0 | Scrapes the watch page + deciphers signatures natively |
| [Mithronn/rusty_ytdl](https://github.com/Mithronn/rusty_ytdl) | Rust | 185 | 2026-01-18 | MIT / Apache-2.0 | InnerTube player API + embedded JS engine (`boa_engine`) for ciphers |
| [narrrl/ytd-rs](https://github.com/narrrl/ytd-rs) | Rust | 33 | 2026-03-22 | MIT | Async wrapper around the `yt-dlp` binary |
| [GyrosOfWar/youtube-dl-rs](https://github.com/GyrosOfWar/youtube-dl-rs) | Rust | 143 | 2025-06-09 | (none declared on GitHub) | Runs `yt-dlp`, parses its JSON; can download the binary |
| [boul2gom/yt-dlp](https://github.com/boul2gom/yt-dlp) | Rust | 192 | 2026-12-20 | GPL-3.0 | Library wrapping `yt-dlp`, auto-installs yt-dlp + ffmpeg |
| [Make-It-Goddamn-Work/ytgrab-rs](https://github.com/Make-It-Goddamn-Work/ytgrab-rs) | Rust | 17 | 2026-12-20 | MIT | InnerTube ANDROID client (unciphered URLs), no JS engine |
| [Siriusmart/youtube-tui](https://github.com/Siriusmart/youtube-tui) | Rust (TUI) | 1.2k | 2026-05-29 | GPL-3.0 | Browsing TUI; delegates downloads to `yt-dlp`, playback to mpv |
| [aandrew-me/ytDownloader_rs](https://github.com/aandrew-me/ytDownloader_rs) | Rust (GPUI) | 9 | 2026-12-18 | GPL-3.0 | Desktop GUI powered by `yt-dlp` + FFmpeg (+ Node/Deno) |

## What each does well

- **yt-dlp** is the reference. It supports thousands of sites, format
  selection (`-f`, `-S`), post-processing through ffmpeg (extract audio,
  merge, remux, embed metadata/thumbnails), a download archive, output
  templates and machine-readable output (`-J`, `--progress-template`,
  `--print`). It ships fixes within days of YouTube changes and can update
  itself (`yt-dlp -U`) when installed as a standalone binary.
- **rustube** showed that a pure-Rust downloader is possible and has a clean
  typed API (`Video`, `Stream`, `VideoFetcher`). Its issue tracker is the
  cautionary tale: issues #77–#84 (2025-02 → 2026-11) are all variations of
  "YouTube changed its API" / "Couldn't extract initial JavaScript function",
  and none are fixed; the last push was July 2024.
- **rusty_ytdl** is the most alive pure-Rust option: typed `VideoInfo` /
  `VideoFormat`, search, and a blocking API. Keeping it working requires
  constant client switching — PR history shows "use android_sdkless player
  by default" (2025-11), "403 error continuations due to new changes from
  YouTube" (2025-10) and "use android_vr player by default" (open, 2026-02).
  It embeds a full JS engine (`boa_engine`) to run YouTube's cipher code.
- **ytd-rs / youtube-dl-rs / boul2gom/yt-dlp** take the pragmatic road:
  run `yt-dlp`, parse its JSON. youtube-dl-rs and boul2gom/yt-dlp can even
  fetch the yt-dlp binary for you, which is the idea behind
  `nagare update-engine --install` (Nagare adds SHA-256 verification against
  yt-dlp's published `SHA2-256SUMS`).
- **ytgrab-rs** talks to InnerTube directly with the ANDROID client, which
  currently returns unciphered URLs — fast and dependency-free, but it only
  works while YouTube keeps that client open.
- **youtube-tui** and **ytDownloader_rs** prove the UX pattern Nagare
  follows: a Rust front-end (TUI/GUI) with yt-dlp doing extraction.
  ytDownloader_rs also documents that Node.js or Deno is now needed for
  yt-dlp's JavaScript challenges.

## Why native extraction keeps breaking

YouTube serves stream URLs that are deliberately hard to use outside its own
player, and every layer changes without notice:

1. **InnerTube clients.** Stream data comes from the private `/youtubei/v1/player`
   API. Each client (WEB, ANDROID, IOS, TV, ANDROID_VR...) gets different
   formats and protections, and YouTube regularly closes or restricts the
   "easy" ones (see rusty_ytdl's repeated default-client switches).
2. **Signature cipher.** Many formats ship a `signatureCipher` instead of a
   URL. The deciphering function lives in the obfuscated player JavaScript
   (`base.js`), whose name and shape change with every player release.
   Regex-based extraction ("Couldn't extract initial JavaScript function")
   is what fails in rustube.
3. **`n` parameter (throttling).** URLs carry an `n` value that must be
   transformed by another obfuscated player function; if not, downloads are
   throttled to a crawl or get HTTP 403.
4. **PO tokens / attestation.** YouTube increasingly requires a
   "proof of origin" token bound to the session or video, generated by
   BotGuard. Without it some clients get 403s or only low-quality formats.
5. **JavaScript challenges.** Since late 2025 yt-dlp solves YouTube's player
   challenges with an external JavaScript runtime (deno by default; node and
   bun via `--js-runtimes`). A pure-Rust tool must either embed a JS engine
   (rusty_ytdl) or reimplement each challenge — both break on the next player
   update.

The common thread: any downloader that hard-codes this logic is only as
current as its last release. yt-dlp is maintained by a large team that
reacts within days, and its standalone binary updates itself.

## Decision for Nagare

- **Extraction is pluggable** (`Extractor` trait in `src/extractor/mod.rs`).
- **Default backend drives the `yt-dlp` binary**: `-J` for metadata,
  `--load-info-json` to download without extracting twice, our own
  `--progress-template` lines for progress, `--print after_move:filepath`
  for the final path. Nagare picks a JavaScript runtime automatically
  (`js_runtime = "auto"`: deno, else node, else bun).
- **`nagare update-engine`** runs `yt-dlp -U`, or installs/updates
  Nagare's own verified copy with `--install`.
- **Optional `native` feature** uses rusty_ytdl for metadata and format
  listing only, clearly marked experimental (`nagare info --backend native`).
- **Everything else is Nagare's Rust**: URL classification, M3U/TXT import,
  output templates and safe file names, archive/skip logic, the concurrent
  queue with retries, CLI progress, the ratatui TUI, config and release.
