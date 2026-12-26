# Sonic Ripper

**Sonic Ripper** is a desktop application and CLI for extracting audio and video from Spotify and YouTube links. Built with Tauri + React on a shared Rust engine (`sonic-core`), it lets you discover tracks from playlists or individual URLs, browse artist catalogs, repair tags, configure output settings, and download them as high-quality audio files or ZIP archives.

## Table of Contents

- [Key Features](#key-features)
- [Installation](#installation)
- [Usage](#usage)
- [CLI Usage](#cli-usage)
- [Configuration](#configuration)
- [Development](#development)
- [Build](#build)
- [License](#license)

## Key Features

| Feature                    | Description                                                                                                                                      |
| -------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------ |
| **Source Analysis**        | Paste Spotify or YouTube URLs to parse tracks/playlists. Detects playlist vs. single tracks automatically.                                       |
| **Format & Quality**       | Choose from FLAC, MP3, M4A, WAV, OPUS, MP4, WEBM, or MKV. Select bitrate (128k–320k or lossless). For video, choose resolution up to 2160p/best. |
| **ID3 Tagging**            | Embed metadata (title, artist, album, year, track number) and high-res album artwork directly into audio files.                                  |
| **Naming Patterns**        | Five patterns: `number_artist_title`, `number_title`, `artist_title`, `title_artist`, or `title`.                                                |
| **Download Folder**        | Save tracks directly to a chosen directory instead of ZIP. Supports batch downloading with concurrency.                                          |
| **Bot Detection Bypass**   | Extract cookies from your browser profile (Chrome, Firefox, Safari, Edge, Brave, Opera, Vivaldi) or manually paste Netscape-format cookies.      |
| **Virtualized Track List** | Smooth scrolling with per-row height measurement for thousands of tracks.                                                                        |
| **Built-in Media Player**  | Inline YouTube preview within the app.                                                                                                           |
| **Artist Catalog**         | Discover an artist's albums, EPs, and singles via Wikipedia + YouTube Music index and batch-download them from the app or `sonic-cli catalog`.   |
| **Tag Fixer**              | Clean up and normalize `artist` metadata tags across existing artist library folders using local caches, YTM credits, and performer rules.       |
| **Network Speed Limit**    | Throttle download bandwidth globally in KB/s from the titlebar control or via `--bandwidth` / `--limit-rate` in `sonic-cli`.                     |
| **System Tray**            | Optional close-to-tray and minimize-to-tray behavior so background downloads can keep running quietly.                                           |
| **Cross-Platform**         | Packaged as AppImage (Linux), with Windows and macOS builds supported.                                                                           |

## Installation

### Prerequisites

- [Node.js](https://nodejs.org/) (current LTS or newer, `v*`)
- [pnpm](https://pnpm.io/) (package manager)
- [Rust](https://rust-lang.org/) (for Tauri backend, via `rustup`)
- Tauri CLI: `pnpm tauri`

### Clone & Setup

```bash
git clone https://github.com/TheeHk-blip/sonic-ripper.git
cd sonic-ripper
pnpm install
```

The project embeds `yt-dlp` and `ffmpeg` binaries for the target platform (see `src-tauri/binaries/`).

### Development Mode

```bash
pnpm dev
```

Runs Vite in development mode with Tauri. App runs at `http://localhost:1420` by default.

## Usage

### 1. Add a Source

- Paste a Spotify track/playlist URL or YouTube URL into the input field.
- Click **Search** or press Enter.
- If a playlist is detected, you'll see the track count and can configure settings.
- If a single track, you'll go straight to the configure step.

### 2. Configure

- **Output Format** – Select FLAC (lossless) or a compressed format (MP3, M4A, OPUS, WAV, MP4).
- **Bitrate/Quality** – For lossy formats: 128k–320k. For lossless: no bitrate setting.
- **Sample Rate** – 44.1 kHz (CD Quality) or 48 kHz (Studio Quality), only for lossless formats.
- **Video Quality** – If selecting MP4: choose from 360p to Max Resolution (best).
- **Naming Pattern** – How filenames are structured.
- **ID3 Tags** – Toggle embedding metadata and artwork.
- **Download Folder** – Choose a directory for direct folder saves (required for folder mode).
- **Bot Bypass** – Select your browser profile or manually paste cookies.

### 3. Download

- **Save as ZIP** – Downloads all tracks as a single `.zip` archive with proper folder structure and metadata.
- **Save to Folder** – Downloads tracks directly to your chosen download folder, one file per track.

### 4. Media Player

- Click the play icon on any track row to open the inline YouTube preview player at the bottom of the window.
- Expand/collapse the video component using the TV icon (YouTube tracks only).

### 5. Artist Catalog & Tag Fixer

- Switch between **Single / Playlist**, **Artist Catalog**, and **Tag Fixer** modes from the header navigation.
- **Artist Catalog** discovers an artist's discography (albums, EPs, singles) and lets you select and batch-download releases into your library folder.
- **Tag Fixer** scans an existing artist folder and rewrites noisy `artist` tags to primary + featured performers only.
- Use the **Network Speed** control to cap aggregate download bandwidth (`KB/s`) or toggle **Close to Tray** / **Minimize to Tray** in settings.

## CLI Usage

`sonic-cli` is a command-line frontend built on the **same `sonic-core` engine** as the desktop app — identical source analysis, YouTube matching, format conversion, tagging, naming, and ZIP logic.

### Build

```bash
cargo build              # builds the CLI by default (desktop app stays on v*)
pnpm cli:binaries        # copies yt-dlp/ffmpeg/deno next to target/debug/sonic-cli
```

The desktop app is still a workspace member, but it is built explicitly via `pnpm tauri build`; plain `cargo build` only produces `target/debug/sonic-cli`.

The sidecars can also be supplied with `--binaries-dir <DIR>` or the `SONIC_BINARIES_DIR` environment variable. Without those, the CLI falls back to `yt-dlp`, `ffmpeg`, and `deno` found on `PATH`.

### Install to your PATH

The installer downloads `sonic-cli` and the three sidecars (`sonic-yt-dlp`, `sonic-ffmpeg`, `sonic-deno`). Tools go in `~/.sonic-cli`, and the `sonic-cli` launcher goes in `~/.local/bin` (added to your PATH automatically).

macOS / Linux:

```bash
curl -fsSL https://raw.githubusercontent.com/TheeHk-blip/sonic-ripper/main/scripts/install-cli.sh | bash
```

Windows PowerShell:

```powershell
Invoke-WebRequest -Uri https://raw.githubusercontent.com/TheeHk-blip/sonic-ripper/main/scripts/install-cli.ps1 -OutFile install-cli.ps1
.\install-cli.ps1
```

Set `SONIC_VERSION` to a release that publishes `sonic-cli-<target>` assets (default `v1.0.9`); `SONIC_SIDECAR_TAG` defaults to `sidecar-binaries-v1`. Reopen your terminal after installing.

### Examples

```bash
# Download a single URL / album / playlist
sonic-cli \
  --url "https://open.spotify.com/album/..." \
  --format flac --bitrate lossless \
  --cookies ./cookies.txt \
  --output-dir /path/to/music/library \
  --mode folder \
  --naming number_artist_title \
  --folder-pattern year_album \
  --skip-missing

# Discover an artist's catalog without downloading
sonic-cli catalog "Sade" --status-only

# Interactively select albums & singles to download
sonic-cli catalog "Sade" --select --output-dir /path/to/music/library

# Download specific albums for one or multiple artists
sonic-cli catalog "Sade" --albums['Diamond Life', 'Love Deluxe']
sonic-cli catalog --artists['cleo sol', 'sade'] --albums[[1,2],[4,5]]

# Download specific songs (single or per-artist nested arrays)
sonic-cli catalog "Sade" --songs['Smooth Operator', 'Your Love Is King']
sonic-cli catalog --artists['sade', 'cleo sol'] --songs[['the big unknown'],['one', 'shine']]

# Run detached in the background with a 500 KB/s bandwidth cap
sonic-cli catalog "Sade" --detach --bandwidth 500k

# Stop a detached session by name/slug, PID, or all
sonic-cli --cancel sade
sonic-cli --cancel all

# Scan and repair artist tags in an existing library folder
sonic-cli fix-tags /path/to/music/library/Sade --dry-run

# Rewrite tags on a single existing audio file
sonic-cli retag /path/to/track.flac --tag artist="Sade"

# Check for or install CLI updates
sonic-cli self-update --check
sonic-cli self-update
```

The final output path (file or ZIP) is printed to stdout; progress and logs go to stderr, so it pipes cleanly into other tools.

### Commands

| Command       | Description                                                                                                                                                                                                                                                                                                                                             |
| ------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `catalog`     | Discover and download one or more artists' catalogs (`--artists`, `--albums`, `--singles`, `--songs`, `--select`, `--status-only`, `--ytm-channel`, `--artist-folder`, `--include-dubs`, `--refresh-index`, `--index-age-days`, `--no-auto-fix-year`, `--json`). `--select` prompts `[F]oreground`, `[D]etached`, or `[q]` cancel after choosing items. |
| `fix-tags`    | Scan and repair artist tags in an existing library folder (`--artist`, `--dry-run`, `--offline`, `--no-refresh-index`, `--strict`, `--force-ytm`, `--workers`, `--json`)                                                                                                                                                                                |
| `retag`       | Rewrite tags on an existing audio file without downloading                                                                                                                                                                                                                                                                                              |
| `self-update` | Check for updates or update `sonic-cli` in place (`[VERSION]`, `--check`, `--force`)                                                                                                                                                                                                                                                                    |

### Updates

On interactive runs, `sonic-cli` checks GitHub Releases at most once every 24 hours (cached in `<config-dir>/update-check.json`) and prints a notice to stderr when a newer version is available. Set `SONIC_NO_UPDATE_CHECK=1`, `NO_UPDATE_NOTIFIER=1`, or `CI=1` to disable the check.

Run `sonic-cli self-update` to replace the current binary in place (or pass a specific version such as `1.0.9` / `v1.0.9`, `--check` to check without installing, or `--force` to reinstall). Release notes are printed after updating.

The desktop app shows a **What's new** dialog on the first launch after an update, using notes from `latest.json` and falling back to the GitHub release body if `latest.json` has empty notes or the app was updated manually.

### Options

Global flags (`--bandwidth`, `--detach`, `--cancel`, `--log-file`, `--no-cache`, `--verbose`, `--spotify-client-token`, `--spotify-playlist-hash`, `--spotify-album-hash`) work before or after subcommands.

| Option                             | Description                                                                                                   |
| ---------------------------------- | ------------------------------------------------------------------------------------------------------------- |
| `--url <URL>`                      | Spotify or YouTube URL (plain text search queries are not supported)                                          |
| `--tag <KEY=VALUE>`                | Extra metadata tag to embed (repeatable)                                                                      |
| `--format <FORMAT>`                | `flac` (default), `mp3`, `m4a`, `wav`, `opus`, `mp4`, `webm`, `mkv`                                           |
| `--bitrate <BITRATE>`              | `lossless` (default), `128k`, `192k`, `256k`, `320k`                                                          |
| `--sample-rate <HZ>`               | Lossless sample rate (`44100` / `48000`)                                                                      |
| `--video-quality <QUALITY>`        | MP4 resolution cap (`360p` … `2160p`, `best`)                                                                 |
| `--cookies <PATH>`                 | Netscape-format `cookies.txt` for YouTube bot checks                                                          |
| `--cookies-from-browser <BROWSER>` | Use a browser profile instead (`chrome`, `firefox`, …)                                                        |
| `--output-dir <DIR>`               | Saving directory (required unless already configured)                                                         |
| `--mode folder\|zip`               | `folder` (default) saves per playlist/album; `zip` writes one archive                                         |
| `--naming <PATTERN>`               | `number_artist_title` (default), `number_title`, `artist_title`, `title_artist`, `title`                      |
| `--folder-pattern <PATTERN>`       | `album_artist` (default), `year_album`, `album`                                                               |
| `--is-album`                       | Apply album folder naming and metadata enrichment                                                             |
| `--playlist-name <NAME>`           | Override the playlist/album name used for the folder or ZIP                                                   |
| `--concurrency <N>`                | Parallel downloads, 1–16 (default `6`)                                                                        |
| `--bandwidth <RATE>`               | Total download bandwidth cap, e.g. `500k`, `2m`, `1024` (bare = KB/s; `0` = unlimited). Alias: `--limit-rate` |
| `--detach`                         | Run in the background (detached session), writing output to a log file                                        |
| `--cancel <NAME_OR_PID>`           | Stop a running detached session by name/slug, PID, or `all`                                                   |
| `--log-file <PATH>`                | Override the log file path used with `--detach`                                                               |
| `--skip-missing`                   | Keep going when a track fails                                                                                 |
| `--no-id3`                         | Skip metadata and cover art embedding                                                                         |
| `--no-cache`                       | Bypass in-memory and on-disk video info caches for this run                                                   |
| `--ytdlp-clients <CLIENTS>`        | yt-dlp client chain, e.g. `web_music;default;tv`                                                              |
| `--spotify-client-token <TOKEN>`   | Spotify Pathfinder client-token (saved for future runs; empty string clears it)                               |
| `--spotify-playlist-hash <HASH>`   | Spotify Pathfinder `fetchPlaylist` `sha256Hash` override (saved for future runs)                              |
| `--spotify-album-hash <HASH>`      | Spotify Pathfinder `getAlbum` `sha256Hash` override (saved for future runs)                                   |
| `--config-dir <DIR>`               | Use a different directory for CLI settings                                                                    |
| `--binaries-dir <DIR>`             | Directory containing the `sonic-*` sidecars                                                                   |
| `-v, --verbose`                    | Show every engine log line above the progress bars                                                            |

The CLI keeps its own `settings.json` (under the OS app data dir for `sonic-ripper-cli`), so its flags don't overwrite the desktop app's saved settings. Values you pass for cookies, output directory, concurrency, bandwidth cap, and clients are remembered for later CLI runs. Detached session pidfiles and logs live under `<config-dir>/detached/` and `<config-dir>/logs/`.

## Configuration

All settings are stored in the Tauri backend and persist between sessions. The default configuration:

| Setting              | Default               | Description                            |
| -------------------- | --------------------- | -------------------------------------- |
| `format`             | `flac`                | Output audio format                    |
| `bitrate`            | `lossless`            | Audio bitrate (ignored for FLAC/WAV)   |
| `saveInFolder`       | `true`                | Save to folder vs. ZIP                 |
| `skipMissingTracks`  | `true`                | Skip failed tracks in batch            |
| `namingPattern`      | `number_artist_title` | File naming scheme                     |
| `embedId3Tags`       | `true`                | Embed ID3 metadata                     |
| `youtubeCookies`     | _(empty)_             | Manual Netscape cookie text            |
| `cookiesFromBrowser` | _(empty)_             | Browser profile extraction mode        |
| `sampleRate`         | `44100`               | Lossless sample rate                   |
| `videoQuality`       | _(undefined)_         | Video resolution (MP4 only)            |
| `downloadFolder`     | `null`                | Path to selected download folder       |
| `concurrency`        | `6`                   | Parallel batch downloads (1–16)        |
| `speedLimitKbps`     | `null`                | Global download speed cap in KB/s      |
| `closeToTray`        | `true`                | Hide window to system tray on close    |
| `minimizeToTray`     | `false`               | Hide window to system tray on minimize |

### YouTube Bot Detection Bypass

Sonic Ripper uses `yt-dlp` which may encounter bot checks on YouTube. Two options are provided:

1. **Browser Profile** – Select your browser from the dropdown. The app will extract session cookies automatically.
2. **Manual Paste** – Paste the contents of your `cookies.txt` (Netscape format) into the textarea. The file should contain lines like:

```
# Netscape HTTP Cookie File
.youtube.com	TRUE	/	TRUE	1791234567	__Secure-3PSID	AIzaSy...
```

**Tip:** If using browser extraction, close the browser first — it may lock its cookie database while running, blocking extraction.

## Development

### Project Structure

```
src/
├── App.tsx           # Main React component with step wizard (source → configure → results)
├── main.tsx          # Entry point
├── App.css           # Tailwind base + custom CSS variables (theme colors, fonts)
├── types.ts          # TypeScript interfaces (Track, DownloadSettings, AudioFormat, etc.)
├── components/       # UI components
│   ├── CatalogView.tsx          # Artist catalog discovery & batch download view
│   ├── LogPanel.tsx             # Live log viewer
│   ├── MediaPlayer.tsx          # Inline YouTube player
│   ├── NetworkSpeedControl.tsx  # Global bandwidth cap control
│   ├── PathFinderSettings.tsx   # Spotify Pathfinder token/hash settings
│   ├── ReleaseNotesDialog.tsx   # Post-update release notes dialog
│   ├── SettingsPanel.tsx        # Configuration panel
│   ├── StepProgress.tsx         # Step wizard progress indicator
│   ├── TagFixerView.tsx         # Artist tag cleanup view
│   ├── Titlebar.tsx             # Custom window titlebar
│   ├── TrackListHeader.tsx      # Track count display
│   ├── TrackRow.tsx             # Individual track row with progress
│   └── UpdateBanner.tsx         # App update notification banner
├── lib/
│   ├── api.ts           # Tauri RPC wrappers (analyze, download, settings)
│   ├── network.ts       # Network speed formatting helpers
│   ├── releaseNotes.ts  # Post-update release notes queue & version check
│   └── useVirtualizer.ts    # Virtualized list with dynamic row heights
└── lib/                 (other lib files)
src-tauri/
├── tauri.conf.json    # Tauri config (window size, CSP, binaries, targets)
├── Cargo.toml         # Rust dependencies
├── build.rs           # Tauri build script
├── gen/               # Generated code
├── capabilities/      # Feature capabilities
└── src/
    ├── lib.rs         # Thin Tauri command wrappers + setup
    ├── host.rs        # TauriHost: implements sonic-core::Host
    ├── tray.rs        # System tray setup and close/minimize handlers
    └── main.rs        # Binary entry point
crates/
├── sonic-core/        # Shared engine (analysis, download, settings, naming, tags)
│   └── src/
│       ├── catalog.rs     # Artist catalog discovery & download orchestration
│       ├── host.rs        # Host seam: processes, events, data dir, cancellation
│       ├── network.rs     # Speed limit state & network status events
│       ├── tag_fixer.rs   # Artist folder tag cleanup engine
│       ├── update.rs      # GitHub release metadata, version comparison & asset download
│       ├── wiki.rs        # Wikipedia discography lookup
│       └── ytm_index.rs   # YouTube Music artist index builder
└── sonic-cli/         # Pure-Rust CLI frontend (commands, detach/cancel, self-update, progress, CliHost)
```

### Key Development Commands

| Command                   | Description                                   |
| ------------------------- | --------------------------------------------- |
| `pnpm dev`                | Start development server + Tauri              |
| `pnpm build`              | Build the frontend (Vite + TSC)               |
| `pnpm tauri`              | Run Tauri commands (build, dev, preview)      |
| `pnpm preview`            | Preview the built Vite app                    |
| `pnpm cli -- --url ...`   | Run the CLI (`--` passes arguments through)   |
| `pnpm cli:binaries`       | Copy the bundled tools next to the CLI binary |
| `pnpm cli:build`          | Build the CLI in release mode                 |
| `cargo build`             | Build only the CLI (workspace default)        |
| `cargo check --workspace` | Type-check all Rust crates                    |

### Adding New Features

- **New UI component** – Add under `src/components/` and import in `App.tsx`.
- **New Tauri command** – Add function in `src-tauri/src/` (Rust), declare in `src-tauri/api.ts` (TypeScript), then invoke from the React app using `invoke`.
- **New binary** – Place in `src-tauri/binaries/` and reference in `tauri.conf.json` under `bundle.externalBin`.

## Build

### Build Frontend Only

```bash
pnpm build
```

Output goes to `dist/`.

### Build Tauri Application

```bash
pnpm tauri build
```

This compiles the Rust backend and packages the frontend. The output binary will be in `src-tauri/target/release/bundle/`.

### Target Platforms

The project is configured to build for Linux, Windows & macOS

## Acknowledgments

- [`yt-dlp`](https://github.com/yt-dlp/yt-dlp) for video/audio extraction
- [`ffmpeg`](https://ffmpeg.org/) for format conversion and tagging
- [Tauri](https://tauri.app/) for the native bridge
- [React](https://react.dev/) and [Vite](https://vitejs.dev/) for the frontend
- [TailwindCSS](https://tailwindcss.com/) for styling
- [lucide-react](https://lucide.dev/) for icons
