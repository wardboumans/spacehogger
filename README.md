# Space Hogger

**Where did all the space go?** Space Hogger is a fast disk-usage explorer for Windows. It scans a drive or folder in parallel and shows the result as an interactive treemap, so the biggest space hogs stand out immediately.

![Space Hogger screenshot](docs/screenshot.png)

## Features

- **Parallel scanning** – a full drive with millions of files scans in about a minute (multi-threaded with rayon).
- **Interactive treemap** – click a block to zoom in, use back / forward / up to navigate.
- **Two colour modes** – by folder *depth* or by *file type*, with a legend.
- **Free space** – optionally shown as a block, so you see the whole drive.
- **Details panel** – size, share of the current view, file/folder counts, type and modified date.
- **Largest files** – a ranked list of the biggest files in the current view.
- **Clean-up tools** – show in Explorer, copy path, or move to the Recycle Bin.
- **Light and dark theme.**

## Download

Grab the latest `space-hogger-*-windows-x64.zip` from the [Releases](../../releases) page, unzip it and run `space-hogger.exe`.

## Usage

Start the app and pick a drive (or **Folder…**) to scan. You can also pass a path on the command line:

```
space-hogger.exe D:\Games
```

Headless benchmark (no UI, prints timings and the 5 largest files):

```
space-hogger.exe --bench C:\
```

## Build from source

Requires a recent stable Rust toolchain (edition 2024) on Windows.

```
cargo build --release
```

The binary is written to `target/release/space-hogger.exe`.

## Releasing

Pushing a tag that starts with `v` triggers the [release workflow](.github/workflows/release.yml), which builds the app and publishes a GitHub Release with the zip attached:

```
git tag v0.1.0 && git push origin v0.1.0
```

## Built with

Rust, [egui / eframe](https://github.com/emilk/egui), [rayon](https://github.com/rayon-rs/rayon), [rfd](https://github.com/PolyMeilex/rfd) and [trash](https://github.com/Byron/trash-rs).
