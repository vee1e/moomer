# Moomer

![](./banner.webp)

Zoomer application for macOS. A poor man's clone of [tsoding/boomer](https://github.com/tsoding/boomer).

## Quick Start

```bash
$ cargo build --release
$ cargo run --release
```

## Controls

| Control                       | Description                           |
|-------------------------------|---------------------------------------|
| <kbd>q</kbd>                  | Quit the application.                 |
| Drag with left mouse button   | Move the image around.                |
| Scroll wheel or trackpad      | Zoom in/out (centered on cursor).     |

## Features

- Zooms **only the display under the cursor** at launch (works with external monitors)
- Fullscreen overlay on that monitor
- Smooth zoom with trackpad gestures
- Native macOS trackpad support
- Pan by clicking and dragging

## Building

### Dependencies

```bash
$ cargo build --release
```

The following Rust crates are used:

- `xcap` - Screen capture (successor to unmaintained `screenshots`)
- `winit` - Window management and input handling
- `pixels` - Pixel buffer rendering
- `image` - Image processing

### CI / tests

GitHub Actions (Linux) runs:

```bash
$ cargo fmt --all -- --check
$ cargo clippy --lib --no-default-features -- -D warnings
$ cargo test --lib --no-default-features
```

Platform-independent logic lives in `src/lib.rs`. The `gui` feature (default on) pulls in
`xcap` / `winit` / `pixels` for the binary; CI disables it so Linux runners never need dbus/X11.

## Running

```bash
$ cargo build --release
$ cargo run --release
```

The application captures the display under your mouse cursor and covers that monitor with a fullscreen overlay. Use your trackpad or mouse to zoom and pan.

### Install to PATH (needed for Raycast)

Raycast scripts usually resolve `moomer` via `~/.local/bin`. After every rebuild:

```bash
$ cargo build --release
$ cp -f target/release/moomer ~/.local/bin/moomer
```

### Raycast Script Command

Import or paste `scripts/moomer-raycast.sh` as a Raycast Script Command:

- **Mode:** Silent  
- Runs `~/.local/bin/moomer` detached (`nohup`) so Raycast doesn’t kill the overlay  
- Logs: `/tmp/moomer.log` and `/tmp/moomer.raycast.out`

If Raycast “does nothing”, check those logs — a stale `~/.local/bin/moomer` was a common cause (it crashed on launch).

