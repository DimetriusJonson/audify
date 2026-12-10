# Cross-platform justfile for audiofy
# Install just: cargo install just

set dotenv-load := true
set export := true

# Default recipe - show available commands
default:
    @just --list

set-env: 
    npx cross-env LEPTOS_TAILWIND_VERSION=\"v4.3.3\"

build: (set-env)
    TAURI_SIGNING_PRIVATE_KEY=$(cat ~/.tauri/audiofy.key) cargo tauri build

# Desktop dev run, cross-platform. On Linux prefer tauri-dev-linux (see clean-linux).
tauri-dev: (set-env)
    cargo tauri dev

# Linux dev run: kills stale dev instances first, then cargo tauri dev.
tauri-dev-linux: (clean-linux)
    cargo tauri dev

# Kill stale dev instances (Linux only; no-op elsewhere) so a new dev run doesn't exit early.
clean-linux: (set-env)
    #!/usr/bin/env bash
    set -e
    # The single-instance plugin keeps a DBus lock (Linux), so an orphaned
    # process makes a new `cargo tauri dev` exit right after the build; the
    # scan below reads /proc and is Linux-only.
    if [ "$(uname -s 2>/dev/null || echo unknown)" != "Linux" ]; then
        echo "clean-linux: not Linux — nothing to clean"
        exit 0
    fi
    # Match on the executable itself, not the command line: `pgrep -f` alone would also
    # catch shells that merely mention the path (this script included). The binary is
    # `audify` (src-tauri package name), not `audiofy` — the workspace dir is just named
    # after the project.
    pids=""
    for pid in $(pgrep -f 'audiofy' || true); do
        exe=$(readlink "/proc/$pid/exe" 2>/dev/null || true)
        case "$exe" in
            */target/debug/audify*|*/target/debug/audiofy*) pids="$pids $pid" ;;
        esac
    done
    # Stale `cargo leptos watch` processes keep the Leptos dev server (3000) and the
    # reload server (3001) bound; cargo-leptos 0.3.10–0.3.13 can hang on shutdown and
    # hold them forever (see the `watch` recipe), which makes the next `cargo tauri dev`
    # fail with "Reload TCP port 127.0.0.1:3001 already in use".
    for pid in $(pgrep -f 'leptos watch' || true); do
        exe=$(readlink "/proc/$pid/exe" 2>/dev/null || true)
        case "$exe" in
            */cargo-leptos*|*/cargo) pids="$pids $pid" ;;
        esac
    done
    if [ -z "${pids// /}" ]; then
        echo "No stale dev processes."
        exit 0
    fi
    echo "Killing stale processes:${pids}"
    kill $pids 2>/dev/null || true
    sleep 1
    for pid in $pids; do
        if kill -0 "$pid" 2>/dev/null; then
            kill -9 "$pid" 2>/dev/null || true
        fi
    done

# Web dev watch. Wraps `cargo leptos watch` because cargo-leptos 0.3.10–0.3.13 hangs on
# Ctrl+C: the reload service probes the reload port with a `TcpStream::connect` that has no
# timeout (SYNs to closed loopback ports hang for ~2 min here), so it cannot react to SIGINT;
# after the probe finally returns it binds the port but subscribes to the shutdown broadcast
# only afterwards, misses the already-sent signal and hangs forever holding the reload port,
# which makes the next run fail with "Reload TCP port ... already in use". Forward the signal,
# then SIGKILL whatever survives (the server child lives in its own process group).
watch:
    #!/usr/bin/env bash
    set -e
    LEPTOS_TAILWIND_VERSION="${LEPTOS_TAILWIND_VERSION:-v4.3.3}" cargo leptos watch &
    watch_pid=$!
    cleanup() {
        trap - INT TERM
        kill -INT "$watch_pid" 2>/dev/null || true
        for _ in $(seq 1 10); do
            kill -0 "$watch_pid" 2>/dev/null || break
            sleep 1
        done
        if kill -0 "$watch_pid" 2>/dev/null; then
            pkill -9 -P "$watch_pid" 2>/dev/null || true
            kill -9 "$watch_pid" 2>/dev/null || true
        fi
        exit 130
    }
    trap cleanup INT TERM
    wait "$watch_pid"

# Tag and push `v<version>`; the release workflow triggers on `v*`, so a bare version never builds.
github-release version:
    #!/usr/bin/env bash
    set -e
    TAG="v${version#v}"
    git tag -a "$TAG" -m "release $TAG"
    git push origin -f "$TAG"
