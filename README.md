<div align="center">

<img src="assets/banner.png" alt="Kodemo's banner with icon and Kodemi mascot" width="92%" style="max-width: 1100px; min-width: 280px; height: auto;" />

---

**A native code editor that respects your machine.**

Written in 100% Rust · Built with egui · No Electron · No telemetry

> **Made with DeepSeek V4.1 Flash on Freebuff.** Kodemo is a project for students, hobbyists and small programmers — not a replacement for an enterprise IDE or a serious production toolchain.

[![License](https://img.shields.io/badge/license-GPL--3.0--only-blue.svg)](#license)
[![Platform](https://img.shields.io/badge/platform-linux%20%7C%20windows%20%7C%20macos-lightgrey.svg)](#installation)

[Features](#features) · [Requirements](#requirements) · [Installation](#installation) · [Building](#building-from-source) · [Packaging](#packaging) · [Configuration](#configuration)

</div>

---

## Why Kodemo?

- **Native Rust binary.** One executable, no runtime, no Node.js.
- **Lean on RAM.** About 65 MB idle on Linux; heavy features unload when idle.
- **Zero telemetry.** Kodemo sends nothing to any server.
- **Runs on old hardware.** Vulkan when a GPU driver offers it, OpenGL 2.0 fallback, and automatic software rendering.
- **Fast rendering path.** Vulkan (wgpu) replaces OpenGL automatically when a Vulkan driver is available. The installer and the IDE share the same choice.
- **Cross-platform source.** Linux packages today; Windows and macOS can be built from source.

---

## Features

### Editor

VS Code–style layout with syntax highlighting, line numbers, word wrap, command palette, file tree, automatic bracket/quote closing, diacritics input, and a color popup for `#hex`, `rgb(...)` and CSS color names. Comment-aware highlighting skips keywords inside HTML, CSS, PHP, shell and other comment styles. `Ctrl+=` / `Ctrl+-` zoom only the editor text. Scroll over the tab strip to switch files. Drag to select; the wheel and scrollbars scroll. New files stay as unsaved buffers until `Ctrl+S`.

### Languages and snippets

Rust, Python, JavaScript, TypeScript, HTML, CSS, JSON, Markdown, TOML, YAML, Shell, SQL, C, C++, C#, Java, Go, PHP, Kotlin, Lua, Swift, Ruby, Dart, Scala, R, Perl, Elixir, Haskell, Zig, Nim, Julia, PowerShell, Assembly, Solidity, Objective-C and Groovy.

Word suggestions include keywords, standard-library names, identifiers from the open file and run commands. Snippets cover Emmet (`!`, `html:5`), **Bootstrap 5** (`bs5…`), **Tailwind CSS** (`tw…`) and colon-triggered **code snippets** (`js:fetch`, `ts:interface`, `py:def`, `rs:fn`, `go:main`, `java:class`, `cs:class`, `php:class`, `sql:join`, `sh:loop`, `kt:fun`, `swift:func`, `rb:class` and more) that are inserted exactly as written.

### Local AI ghost autocomplete

**Qwen 2.5 Coder 0.5B (Q4_0)** runs locally through `llama.cpp` — no cloud, no API key, no network after the one-time model download. FIM prompting, prompt caching, multi-line suggestions, duplicate filtering and an opaque bordered ghost chip. Tab accepts, `Ctrl+Enter` accepts while the list is open, Esc dismisses.

The **AI sidebar** is a chat assistant (optional Qwen Coder Instruct model). It can propose create/modify/delete actions inside the workspace, shows a reviewable plan, and only writes after **Apply changes**. Full project generation happens in a fresh sandbox folder. `Run → Debug with AI` reviews the current file and lists problems under **Problems**. If no model is installed, enabling ghost text downloads it automatically through Hugging Face, hf-mirror or ModelScope.

### Whole-file ghost review

`Ctrl+Shift+G` reviews the whole open file. Provable local defects are found in the same frame; changed lines are tinted red with `−`/`+` markers and the card shows the replacement. **Accept all** applies the edits; nothing changes before that. When the Instruct model is running it adds validated row-level suggestions.

### Built-in WebView and PHP server

Embedded WebKitGTK preview for HTML, CSS and JS, served from a local port, with a live viewport size label, soft wheel scrolling and a helper that suspends when hidden. **Run → PHP server + Adminer** starts a user-local PHP dev server and opens Adminer in a WebView; if `php` or `sqlite3` are missing, a static PHP build with SQLite is downloaded to `~/.cache/kodemo/php`. **Import .sql as SQLite** converts a dump to a sibling `.sqlite` database.

### Themes, wallpaper and transparency

18 built-in themes, a theme built from the wallpaper colours, custom theme JSON import, custom TTF/OTF font import, AMOLED black mode, and an optional Kodemo-drawn title bar; every window edge still resizes. Click the Kodemo mark or name in the title bar to open its window menu: **Maximize** / **Restore**, **Minimize** and **Close Kodemo**. Drag the same block to move the window. **Settings → Appearance** offers:

- **Editor wallpaper** — import a PNG, JPEG, WebP, BMP or GIF image; it is copied into Kodemo's config folder.
- **Editor transparency** and **UI transparency** — separate opacity for the code area and the panels, 30–100 %.
- **Editor blur** and **UI blur** — separate wallpaper blur behind the editor and behind the UI, 0–24 px.
- **Theme from wallpaper** — reads the main colours from the editor wallpaper and builds a full theme: dark or light surfaces, an accent colour, borders and readable syntax colours. Choosing another wallpaper updates the theme.
- **Focus mode** — hides the side panels, status bar and tabs. They slide back when the mouse touches the edge that owns them: the left edge for the sidebar, the right edge for live preview and PHP, the bottom edge for the status bar and the top of the editor for the tab strip.
- **Accessibility mode** — locks the theme to High Contrast (black surfaces, white text, yellow accent), turns every animation off and makes UI and editor text 30 % larger. Turning it off restores the previous theme and animation setting.
- **High Contrast theme** — a pure black, white and yellow palette with bright syntax colours and strong borders, also selectable on its own.

The picture is decoded once (capped at 1280 px) and the blur is computed on a small copy only when the slider moves, so the render loop stays one textured quad per region. Theme swatches, the minimap bars and the installer's ambient backdrop are cached in the same way, so each frame reuses them instead of recomputing them. The same blur and transparency apply to popup windows: dialogs, the quick-open panel, the colour picker, the file review card, hover previews, the brand menu and the title-bar menus paint the blurred wallpaper behind their rounded frame while they are open, and stop as soon as they close. Other appearance controls: **Corner roundness**, **Shadow intensity**, **UI sounds** and **Kodemo title bar**. **CSS Design Tools** (`Ctrl+Shift+D`) inserts `border-radius`, `box-shadow` and `font-size` declarations. The About window keeps its Keyboard shortcuts and Close buttons pinned to the bottom of the sheet on every tab, and the Find in Files sidebar uses the same margin on its left and right edges.

### Terminal and diagnostics

A small built-in shell with history and a workspace-relative folder. Drag the top edge of the panel to resize it (150–620 px, limited by the window height); the new height is saved and the next open or close slide travels exactly that height. The panel slides up from the bottom edge with the same motion as the sidebar, turned 90°: the body keeps its settled layout and is clipped by the moving edge, so the terminal never reflows or rewraps mid-slide, and the panel rests at the configured height instead of an old stored one. Scrolling over the output is eased frame by frame: the wheel and trackpad glide without jumping on fast spins, the scrollbar can be dragged at any time (even while following new output), `PageUp`/`PageDown` and `Ctrl+Home`/`Ctrl+End` scroll while the command input is focused, and starting a new command returns the view to the live output. Compiler and interpreter output is parsed into **Problems** with counts in the status bar; click a problem to jump to the line. Missing programs are reported before Run/Compile with an apt-install offer through `pkexec`. The Explorer refreshes when a command finishes.

### Hover previews and media

Hover an image, SVG, video or audio file in the explorer, picker or an editor path to preview it at its real pixel size. Images and videos opened in the editor decode at full resolution (up to 4096 px, Lanczos, mipmapped). Videos play live frames through ffmpeg with optional sound through mpv.

### UI sounds

Every button and menu entry plays `click.wav`; buttons that open an input window play `prompt.wav`; buttons that show or hide a sidebar play `slide.wav`. One press plays one cue. Clips are mono 32 kHz PCM WAV embedded in the binary, mastered 12 dB below the originals. They are cached in `~/.cache/kodemo/sounds` (re-checked against the binary at startup) and played through `pw-play`, `paplay`, `aplay`, `mpv` or `ffplay`. If a player cannot reach the sound server it exits at once and Kodemo tries the next one; missing per-user session paths (`XDG_RUNTIME_DIR`, PulseAudio, D-Bus) are filled in for the player. The **Your setup is done!** window plays the success cue too, including when it opens from the package post-install step. Mute in **Settings → Appearance → UI sounds**.

### More

- **Internationalization** — English, Português (Brasil) and Español, switchable live.
- **Plugins** — manifests in `~/.local/share/kodemo/plugins/<name>` or `<workspace>/.kodemo/plugins/<name>` add top-bar menus and folder actions. See [PLUGINS.md](PLUGINS.md).
- **Setup wizard** — three-step graphical wizard with a labeled progress bar, clickable theme swatches, a live editor preview, option cards for AI quality with a running download-size estimate, an install checklist and step status — or `kodemo --setup --tui`. The wizard uses the same Vulkan/OpenGL renderer choice as the editor, and its backdrop glow is drawn from one cached texture.
- **Updates and recovery** — GitHub release check and a crash window with the error log.
- **Energy Saver** — fewer animations, no ghost text, AMOLED black, WebView suspended and the PHP server stopped.

---

## Requirements

| | Minimum | Recommended |
| :--- | :--- | :--- |
| CPU | 64-bit dual-core, 1.6 GHz | Quad-core 2.0 GHz |
| RAM | 1 GB (2 GB with local AI) | 4 GB |
| Disk | 40 MB without AI · ~450 MB with Q4_0 | 1 GB free |
| GPU | Vulkan 1.0+ or OpenGL 2.0, with Mesa software rendering fallback | Vulkan 1.1+ or OpenGL 3.3 |
| Display | 1024 × 600 | — |
| OS | Linux (X11 or Wayland), Windows 10, macOS 11 | Debian 12 / Ubuntu 22.04+, Windows 11, macOS 13+ |

Linux libraries and helpers: `libgl1`, `libx11-6`, `libxkbcommon0`, `libfontconfig1`, `libwebkit2gtk-4.1-0`, `curl`, `ffmpeg`/`ffprobe`, `mpv`, `pipewire-bin` or `pulseaudio-utils`, and `yad` or `zenity`. `libvulkan1` and a Vulkan driver (`mesa-vulkan-drivers` or the GPU vendor's driver) are optional and enable the Vulkan renderer. `git` is optional for the Git panel.

---

## Installation

### Debian / Ubuntu

```sh
sudo apt install ./Kodemo_0.1.0_amd64.deb
```

The `.deb` installs the lowercase `kodemo` command and the `kodemo-webview` helper. Its post-install step opens the graphical setup wizard (`kodemo --setup-done`), where you pick theme, rendering mode, WebView preview, UI font and optional local AI models. The same choices are available later:

```sh
kodemo --setup        # GUI wizard
kodemo --setup --tui  # text wizard
kodemo --no-setup     # skip the first-run check
```

### Portable and Flatpak

| Artifact | Path |
| :--- | :--- |
| Debian package | `target/Kodemo_0.1.0_amd64.deb` |
| Portable tarball | `target/Kodemo-0.1.0-linux-x86_64.tar.gz` |
| AppImage | `target/Kodemo-0.1.0-x86_64.AppImage` |
| Flatpak bundle | `target/Kodemo-0.1.0-x86_64.flatpak` |

```sh
./Kodemo-0.1.0-x86_64.AppImage
tar -xzf Kodemo-0.1.0-linux-x86_64.tar.gz && ./Kodemo-0.1.0-linux-x86_64/kodemo
flatpak install --user target/Kodemo-0.1.0-x86_64.flatpak
```

---

## Building from source

Rust **1.85 or newer**:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
sudo apt install build-essential pkg-config libgl1-mesa-dev libx11-dev \
    libxkbcommon-dev libfontconfig1-dev libwebkit2gtk-4.1-dev curl
```

```sh
git clone https://github.com/miguel04685/kodemo.git
cd kodemo
cargo build --release --offline --bins   # binaries in target/release/
cargo test --offline
```

Run it with `./target/release/kodemo [folder]`. Kodemo uses Vulkan when a hardware Vulkan driver is present and falls back to OpenGL (then Mesa's software renderer) when it is not. Force a backend with `kodemo --vulkan`, `kodemo --opengl` or `kodemo --software`. See `kodemo --help` for all options.

---

## Packaging

```sh
./packaging/build-deb.sh
./packaging/build-tarball.sh
APPIMAGETOOL=/path/to/appimagetool ./packaging/build-appimage.sh
./packaging/build-flatpak.sh
```

The `.deb` and tarball embed the bundled `llama.cpp` runtime when it is present and are built per architecture. The Flatpak manifest is `packaging/flatpak/io.github.miguel04685.Kodemo.yml` and builds from the release binaries in `target/release/`.

---

## Configuration

Settings live in `~/.config/kodemo/settings.json` (or `$XDG_CONFIG_HOME/kodemo/settings.json`) and in **File → Settings**.

| Variable | Effect |
| :--- | :--- |
| `KODEMO_CONFIG_DIR` | Use a different settings folder |
| `KODEMO_WEBVIEW_HELPER` | Point at a specific `kodemo-webview` binary |
| `KODEMO_LLAMA_SERVER` | Point at a specific `llama-server` binary |
| `KODEMO_RENDERER` | `vulkan` or `opengl`; unset picks Vulkan when a hardware Vulkan driver is present |
| `KODEMO_SOFTWARE_CHILD` | Internal flag for the software-rendering relaunch |
| `LIBGL_ALWAYS_SOFTWARE=1` | Force Mesa's software renderer |

Models are discovered in `~/.local/share/kodemo/models/`; `llama-server` in `~/.local/share/kodemo/llama/`, `~/.local/bin/`, `/usr/lib/kodemo/llama/` or `PATH`. Imported fonts and wallpapers are copied into `fonts/` and `wallpapers/` inside the config folder.

---

## Performance

| State | Approximate memory |
| :--- | :--- |
| Idle, start page, AI off, no WebView | **~65 MB** |
| Project open, AI off, WebView closed | **~100 MB** |
| + Local AI loaded | **~400 MB** |
| + WebView showing a site | **~700 MB** |
| After AI unload + WebView suspend | **~120 MB** |

*RSS for the whole process tree on Linux (Vulkan when available, otherwise Mesa OpenGL). The CPU/RAM readout in the top bar sums every Kodemo process and its subprocesses: all Kodemo windows, the WebView helper, the Qwen server and any terminal child.*

Kodemo picks the Vulkan renderer (wgpu) automatically when a hardware Vulkan driver is present; the installer uses the same choice. If Vulkan cannot open a window, Kodemo retries with OpenGL and then Mesa's software renderer. Expensive per-frame work is cached: resolved themes (including wallpaper-derived palettes), minimap bars, installer theme swatches and the installer backdrop texture are rebuilt only when their inputs change.

---

## Alpha highlights

- **Editor wallpaper, transparency and blur** — separate controls for the code editor and the UI, with the wallpaper imported into Kodemo's config folder.
- **Smooth panel slides** — sidebar, terminal, preview and PHP panels step one display frame at a time, so the edge moves the same distance on every frame; the terminal body is clipped by the moving edge instead of reflowing, and the slide follows the terminal's resized height.
- **Popup blur** — the blur and transparency settings reach dialogs, menus, hover previews and the other popups, with no blurred patch left behind after a menu closes.
- **Full-quality artwork** — the banner, the Kodemi mascots and the logo are drawn from their true-colour originals at native resolution with mipmaps, with no thumbnail or downscale baked in.
- **Title bar menu and icon** — the Kodemo mark sits in the same column as the sidebar activity icons; clicking it offers Maximize, Minimize and Close Kodemo.
- **Completion popup fix** — each suggestion is drawn once; one loop owns the rows.
- **More snippets** — 9 Bootstrap, 10 Tailwind and 66 code snippets with colon triggers.
- **Translation-sized buttons** — Run, CSS Apply and the wizard footer buttons measure their label.
- **Vulkan renderer** — wgpu Vulkan rendering replaces OpenGL automatically when a hardware Vulkan driver is available, for both the IDE and the installer, with OpenGL and software fallbacks.
- **Faster rendering** — cached theme palettes, minimap bars, installer theme swatches and a single textured installer backdrop cut repeated per-frame work in both windows.
- **High Contrast and Accessibility mode** — a black/white/yellow theme plus an Accessibility setting that locks that theme, disables animations and enlarges text by 30 %.
- **Terminal scrolling** — eased wheel and trackpad scrolling, scrollbar dragging while following output, keyboard paging and automatic return to live output on a new command.
- **Setup completion sound** — the “Your setup is done!” window plays its success cue reliably, including from the package post-install step.
- **Focus Mode** — a setting that hides the side panels, status bar and tabs until the mouse touches the matching window edge.
- **Theme from wallpaper** — builds a complete Kodemo theme from the dominant colours of the editor wallpaper.
- **Setup wizard refresh** — theme swatch grid, live preview, AI option cards with a live size estimate and an install checklist.
- **Quiet WAV cues** — click, prompt and slide clips at 12 dB below the originals, with a content-checked cache.
- **Whole-file review** (`Ctrl+Shift+G`), **Spanish UI**, **plugins**, **PHP server + Adminer**, **Energy Saver** and a **tabbed About window**.
- **Alpha limits** — Linux packages are `amd64` only; Windows and macOS builds are not shipped yet.

Detailed package hashes and the complete change list are in the release notes for this alpha.

---

## License

Kodemo is **free software** licensed under the **GNU General Public License, version 3 only** (`GPL-3.0-only`). See [`LICENSE`](LICENSE).

**Proprietary use, proprietary redistribution and closed-source derivative works are not permitted.** If you distribute a modified Kodemo, you must provide its complete corresponding source under the same license.

Bundled third-party assets keep their own licenses: **Inter**, **JetBrains Mono**, **Space Grotesk** (SIL Open Font License 1.1); **Phosphor Icons** (MIT); **llama.cpp**, when bundled (MIT). The local Qwen model is downloaded separately under the Qwen license.
