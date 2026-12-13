# Audify

Audify is a local music library and player built as a desktop app with Tauri 2 and Rust.

## Features

- Import music folders with tag extraction (ID3, Vorbis comments, etc.) via `lofty`
- Library browsing by artist, album, and track with cover art support
- Full-text search (SQLite FTS5) across tracks, artists, albums, and playlists
- Playlist management with a full CRUD API
- Audio streaming with HTTP `Range` support (MP3, FLAC, Vorbis, WAV, AAC)
- Loudness analysis and volume normalization (EBU R128)
- Fingerprinting and metadata enrichment (Chromaprint / AcoustID)
- Built-in SQLite database (WAL mode) with sqlx migrations
- Light/dark theme UI built with Leptos (CSR) and Tailwind CSS 4
- Auto-updates via Tauri updater

## Architecture

| Crate | Role |
|---|---|
| `server` | Axum HTTP server: REST API, audio streaming, static assets, SPA shell |
| `app` | Leptos components, pages, and client-side state |
| `frontend` | WASM entry point (`cdylib`) |
| `model` | Domain models, sqlx repositories, configuration |
| `src-tauri` | Tauri application shell, window, and updater |

The frontend runs in a WebView and talks to a loopback-only Axum server embedded in the same process.

## Prerequisites

- [Rust](https://rustup.rs/) (edition 2024 toolchain)
- [just](https://github.com/casey/just) — `cargo install just`
- Tauri CLI — `cargo install tauri-cli`
- cargo-leptos — `cargo install cargo-leptos`
- Platform dependencies for [Tauri 2](https://tauri.app/start/prerequisites/)

## Build & Run

All commands are defined in the [justfile](justfile):

```sh
just                # list available recipes
```

### Development

```sh
just tauri-dev        # desktop dev mode (cross-platform)
just tauri-dev-linux  # desktop dev mode on Linux (cleans stale processes first)
just watch            # web dev mode: Axum + Leptos hot-reload at 127.0.0.1:3000
```

### Release build

```sh
just build            # builds and bundles the app (requires ~/.tauri/audiofy.key signing key)
```

Or build manually:

```sh
cargo tauri build
```

### Release

```sh
just github-release 0.1.4   # tags v0.1.4 and pushes it; the GitHub workflow builds the release
```
