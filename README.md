<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/logo/fanimate-lockup-dark.svg">
    <img src="brand/logo/fanimate-lockup-light.svg" alt="Fanimate" height="80">
  </picture>
</p>

<p align="center"><strong>Free to animate.</strong><br>
Open-source 2D character animation. Rig it. Draw it. Move it.</p>

<p align="center"><a href="https://fanimate.org"><strong>fanimate.org</strong></a></p>

<p align="center"><a href="https://github.com/toonittmedia/fanimate/releases"><img src="https://img.shields.io/github/v/release/toonittmedia/fanimate?include_prereleases&label=latest%20release" alt="Latest release"></a></p>

---

Fanimate is a free, open-source 2D character animation app for Windows, macOS and Linux. It has Moho Pro's bone rigging and screen layout, drawing and pipeline tools in the spirit of Toon Boom Harmony, and the familiar editing habits of Adobe Animate. It works offline and needs no account.

<p align="center">
  <img src="docs/images/fanimate-assistant.png" alt="Fanimate with a rigged character on the canvas, its keys on the timeline and the Assistant panel on the right" width="100%">
</p>

> **Status: closed alpha, for testers and animators.** Version 1.0 and the public launch come at the end of Phase 2. Expect rough edges, keep backups, and please [report what goes wrong](https://github.com/toonittmedia/fanimate/issues).

## What you can do today

- **Draw:** brush, pen, shapes, boolean operations, gradient fills, raster layers with a paint bucket, and a project palette.
- **Rig:** bones with IK, smooth binding, Smart Bones, actions, sliders and pads, springs and a pose library.
- **Animate:** timeline and graph editor, easing, a camera, frame-by-frame layers with onion skin, the X-sheet, switch layers and lip sync.
- **Add text:** animated text, text on a path, and SRT and WebVTT captions.
- **Composite:** masks, clipping and blend modes.
- **Bring your files:** Moho and Animate projects, Photoshop, OpenRaster, SVG, pictures, sound and video.
- **Export:** video, GIF, APNG and picture sequences, plus SVG, Lottie, sprite sheets, a runtime format for games and OpenTimelineIO.
- **Automate:** a scripting API with Python and Node clients, and plugins.
- **Ask the Assistant (optional):** it edits your project through the agent you already have (Claude Code, Codex, Antigravity, OpenCode or Grok), a key or a local model. Every change can be undone, and one switch turns all AI features off.

Still to come before 1.0: the node graph, symbols and the Library, colour marks, the full brush engine and the handmade templates. The [Phase 2 plan](docs/roadmap/phase-2.md#status) says what is built.

## Download

Get Fanimate from [fanimate.org](https://fanimate.org/#download) or the [releases page](https://github.com/toonittmedia/fanimate/releases).

| Platform | What you get |
|---|---|
| Windows 10 and 11 | Installer or portable zip |
| macOS 13 or later (Apple silicon) | Disk image |
| Linux (x86-64) | AppImage, .deb, Flatpak or archive |
| Browser (WebGPU) | A player for watching and checking projects, with no editing or sound |

The builds are not code-signed yet, so the first start needs one extra click. [Installing and updating](docs/install.md) explains how.

## Build from source

You need [rustup](https://rustup.rs). It installs the Rust version pinned in `rust-toolchain.toml` on the first build. On Linux, also install `libxkbcommon-dev`, `libwayland-dev`, `libgtk-3-dev` (file dialogs) and `libasound2-dev` (sound).

```sh
git clone https://github.com/toonittmedia/fanimate
cd fanimate
cargo run --release -p fanimate-app            # open the app
cargo run --release -p fanimate-app -- --bench # 10-second performance benchmark
```

The command line tool renders, exports and checks projects without a window:

```sh
cargo run --release -p fanimate-cli -- sample hello hello.fnm
cargo run --release -p fanimate-cli -- render hello.fnm -o hello.png --frame 12
cargo run --release -p fanimate-cli -- export hello.fnm -o hello.mp4
cargo run --release -p fanimate-cli -- validate hello.fnm
```

On first start the app asks for a shortcut set: Fanimate's standard shortcuts, or Moho's. You can switch at any time in **Edit › Keyboard Shortcuts**.

## Documents

| Document | What it covers |
|---|---|
| [Guides](docs/site/getting-started.md) | Plain-words help, also on [fanimate.org/docs](https://fanimate.org/docs) |
| [User manual](docs/manual/README.md) | The essentials, chapter by chapter |
| [Installing and updating](docs/install.md) | Installers, updates, offline use and crash reports |
| [Importing](docs/import.md) | What comes through from Moho and Animate projects |
| [The Assistant](docs/assistant.md) | Agents, keys, permissions and what is sent |
| [Scripting](docs/scripting.md) and [Plugins](docs/plugins.md) | Driving Fanimate from your own programs |
| [Fanimate in the browser](docs/web.md) | The web build and its limits |
| [Project format](docs/spec/fnm.md) and [runtime format](docs/spec/runtime.md) | The open `.fnm` and `.fnmr` files |
| [Product vision](docs/product-vision.md) and [roadmap](docs/roadmap/README.md) | Why Fanimate exists and what comes next |
| [Architecture](docs/architecture.md) | How the crates fit together |
| [Brand guidelines](brand/README.md) | Logo, colours, themes and typography |
| [Contributing](CONTRIBUTING.md) and [Governance](GOVERNANCE.md) | How to help and how decisions are made |

## Roadmap

| Phase | Focus | Where it stands |
|---|---|---|
| 1. Foundation | Drawing, rigging, frame-by-frame, lip sync, import and video export | Built. Checks with testers are still open |
| 2. Production | Text, paint, node graph, scripting, plugins, AI helpers, web and game export, showcase films | Under way. Ends in version 1.0 and the public launch |
| 3. Studio | Fanimate Hub, review and approvals, cloud rendering, marketplace | Planned |
| 4. Reach | Tablets, live co-editing, Harmony import, education | Planned |

Each phase ends at a quality gate, not a date.

## Repository layout

```
fanimate/
├── crates/
│   ├── fanimate-core/     Scene graph, animation, bones, evaluation
│   ├── fanimate-text/     Text shaping, layout and bundled fonts
│   ├── fanimate-fnm/      .fnm reader, writer and validator
│   ├── fanimate-render/   Tessellation (lyon) and GPU drawing (wgpu)
│   ├── fanimate-editor/   Editing model: commands, undo, clipboard, keymaps
│   ├── fanimate-api/      Scripting API
│   ├── fanimate-agent/    The Assistant: agents, model providers, MCP server
│   ├── fanimate-plugin/   Plugin host and packages
│   ├── fanimate-ml/       Model policy and packages for optional AI tools
│   ├── fanimate-export/   Video, picture, web and game export
│   ├── fanimate-oscodec/  The system's H.264 and AAC encoders
│   ├── fanimate-import/   Moho and Animate importers
│   ├── fanimate-app/      Desktop app (the `fanimate` binary)
│   ├── fanimate-cli/      Command line tool
│   └── fanimate-web/      Browser player
├── clients/               Python and Node scripting clients
├── runtimes/web/          JavaScript player for the runtime format
├── packaging/             Windows, macOS and Linux installers
├── models/                AI model policy and registry
├── corpus/                Import test files and their consent record
├── brand/                 Logo, icons, design tokens, fonts and build script
├── docs/                  Manual, guides, specifications, roadmap and release notes
└── scripts/               Release, web build and asset scripts
```

## Contributing

Contributions are welcome, from code to benchmark results on your hardware to test files for the importers. Start with the [contribution guide](CONTRIBUTING.md). Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md). Report security problems privately as described in [SECURITY.md](SECURITY.md).

## Licence

Fanimate is dual-licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Fanimate by you, as defined in the Apache-2.0 licence, shall be dual-licensed as above, without any additional terms or conditions.

The fonts in `brand/fonts/` (Inter, JetBrains Mono and Noto Sans) are licensed separately under the SIL Open Font License 1.1; their licence files are beside them. The interface icons in `crates/fanimate-app/icons/` come from [Lucide](https://lucide.dev) under the [ISC licence](crates/fanimate-app/icons/lucide/LICENSE). The Fanimate name and logo identify this project; see the [brand guidelines](brand/README.md#licence).
