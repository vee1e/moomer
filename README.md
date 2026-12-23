# Moomer

![](./banner.webp)

Native macOS zoomer overlay inspired by [tsoding/boomer](https://github.com/tsoding/boomer). Built in a single dependency-free Swift file using `CGDisplayCreateImage` and CoreAnimation (`CALayer`) for zero-copy, flicker-free GPU zooming at native refresh rate.

## Quick Start

```bash
make install
moomer
```

## Controls

| Control | Description |
| --- | --- |
| <kbd>q</kbd> or <kbd>Esc</kbd> | Quit and restore previous app. |
| Drag with left mouse button | Pan the image. |
| Scroll wheel / trackpad / pinch | Zoom in/out centered on cursor. |
| <kbd>+</kbd> / <kbd>-</kbd> | Zoom in/out centered on cursor. |
| <kbd>0</kbd> or <kbd>r</kbd> | Reset zoom and pan. |

## Features

- Captures only the display under the cursor (multi-monitor and Retina aware)
- Zero-copy GPU `IOSurface` capture committed before the window appears (no blank-frame flicker)
- Native Display P3 color matching with no color-profile flash
- GPU-accelerated `CALayer` transforms for 120Hz ProMotion zoom and pan
- Subtle launch indicator: accent-colored cursor ripple and screen-edge pulse on start
- Zero external dependencies, single ~210-line `moomer.swift`, ~98 KB binary
- Works over fullscreen Spaces and from Raycast Script Commands

## Building & Testing

Requires macOS with Xcode Command Line Tools (`swiftc`).

```bash
make          # builds ./moomer
make test     # builds and runs built-in self-tests
make install  # installs to ~/.local/bin/moomer
```

## Raycast Script Command

Import `scripts/moomer-raycast.sh` as a Raycast Script Command (`Mode: Silent`). It launches `~/.local/bin/moomer` detached via `nohup`.
