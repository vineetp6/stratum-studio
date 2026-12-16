# Stratum Studio

Stratum Studio is a GPU-rendered desktop design canvas. The app shell is Tauri v2. The core document logic is pure Rust, and the UI is React and TypeScript.

This README covers Phase 1: canvas and persistence.

## Repository layout

| Path | Contents |
| --- | --- |
| `crates/stratum-core` | Scene graph, operations, history, serialization, document store. No GPU or UI dependencies. |
| `crates/stratum-render` | GPU renderer (vello on wgpu). |
| `crates/stratum-app` | Tauri desktop shell and `tauri.conf.json`. |
| `frontend` | React, Vite and Tailwind UI. |
| `docs/performance.md` | 50,000-node benchmark results and how to reproduce them. |

## Prerequisites on Windows 11

1. **Microsoft C++ Build Tools.** Install "Desktop development with C++" from the Visual Studio Build Tools installer.
2. **WebView2 runtime.** It ships with Windows 11. If it is missing, install it from Microsoft.
3. **Rust (stable, MSVC toolchain).** Install with [rustup](https://rustup.rs) and check with `rustc --version`.
4. **Node.js 18 or later (LTS recommended).** Check with `node --version`.
5. **A GPU with a DirectX 12 or Vulkan driver.** Keep the graphics driver up to date. Integrated GPUs work but may fall below 60 fps on very large documents.

## Run in development

Open PowerShell at the repository root.

```powershell
# 1. Install frontend dependencies (this includes the Tauri CLI)
npm --prefix frontend install

# 2. Start the app. This runs the Vite dev server and opens the desktop window.
cd crates\stratum-app
npm --prefix ..\..\frontend exec tauri dev
```

The first run compiles all Rust crates and takes several minutes. Later runs are incremental.

To work on the frontend alone in a browser, run `npm --prefix frontend run dev`. Calls to the Rust backend only work inside the desktop window.

## Build and install as a Windows app

```powershell
npm --prefix frontend install
cd crates\stratum-app
npm --prefix ..\..\frontend exec tauri build
```

The build runs the frontend build first, then compiles Rust in release mode. Installers are written to the workspace `target` folder:

| Output | Location |
| --- | --- |
| NSIS installer (`.exe`) | `target\release\bundle\nsis\` |
| MSI installer | `target\release\bundle\msi\` |
| Portable executable | `target\release\stratum-app.exe` |

The MSI target needs the WiX Toolset. Tauri downloads it automatically on first use. To build only one installer type, add `--bundles nsis` or `--bundles msi`.

### Install

1. Double-click the generated `Stratum Studio_0.1.0_x64-setup.exe` (NSIS) or the `.msi` file.
2. If SmartScreen warns that the publisher is unknown, choose **More info**, then **Run anyway**. The installers are unsigned unless you add a code-signing certificate.
3. Launch **Stratum Studio** from the Start menu.

### Uninstall

Open **Settings > Apps > Installed apps**, find **Stratum Studio**, and choose **Uninstall**.

## Tests

```powershell
# Rust: core, renderer and app tests, including property tests
cargo test --workspace

# Frontend: type check and unit tests
npm --prefix frontend run typecheck
npm --prefix frontend test
```

If linking fails with `LNK1140` (PDB too large) or "no space on device", free disk space and run with reduced debug info:

```powershell
$env:CARGO_PROFILE_DEV_DEBUG = "0"
$env:CARGO_INCREMENTAL = "0"
cargo test --workspace
```

## Benchmarks

```powershell
# Criterion benchmarks for culling and hit-testing on 50,000 nodes
cargo bench -p stratum-core

# Open time, first frame, pan frame time and memory
cargo run --release -p stratum-render --example perf_harness
```

Add `--no-gpu` to skip drawing. Results against the targets, and the items that still need the reference machine, are in [docs/performance.md](docs/performance.md).

## Troubleshooting

- **Blank or crashing window:** update the GPU driver, then confirm WebView2 is installed.
- **`link.exe` not found:** install the C++ Build Tools and restart the terminal.
- **`tauri` command not found:** run `npm --prefix frontend install` first.
- **Port 1420 in use:** close the other process that holds it, or stop any earlier `tauri dev` session.

## License

MIT OR Apache-2.0.
