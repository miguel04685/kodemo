<div align="center">

<img src="assets/banner.png" alt="Kodemo's banner with icon and Kodemi mascot" width="92%" style="max-width: 1100px; min-width: 280px; height: auto;" />

---

**A native code editor that respects your machine.**

Written in 100% Rust · Built with egui · No Electron · No telemetry

> **Made with DeepSeek V4.1 Flash on Freebuff.** Kodemo is a project for students, hobbyists and small programmers — not a replacement for an enterprise IDE or a serious production toolchain.

[![License](https://img.shields.io/badge/license-GPL--3.0--only-blue.svg)](#license)
[![Platform](https://img.shields.io/badge/platform-linux%20%7C%20windows%20%7C%20macos-lightgrey.svg)](#installation)

[Features](#features) · [Requirements](#requirements) · [Installation](#installation) · [Building](#building-from-source) · [Packaging](#packaging-a-deb) · [Configuration](#configuration)

</div>

---

## Why Kodemo?

Most modern editors are built on Electron and quietly send usage data to a server. Kodemo is not.

- **Native Rust binary.** One executable, no runtime, no Node.js.
- **Lean on RAM.** Around 90 MB idle on Linux, and heavy features unload when idle.
- **Zero telemetry.** Kodemo sends nothing to any server. Audit it yourself — it's open source.
- **Runs on old hardware.** From OpenGL 2.0 GPUs to modern ones, with software fallback.
- **Cross-platform.** Linux, Windows and macOS — same editor everywhere.

---

## Features

### 🖥️ Native and cross-platform

Linux (`.deb`, AppImage), Windows (`.exe`), macOS (`.dmg`). Runs on OpenGL 2.0 hardware with automatic software-rendering fallback.

### 📝 Editor

VS Code–style layout, syntax highlighting, line numbers, font ligatures, command palette, file tree, right-click **Select All**, word wrap on by default, automatic HTML/bracket/quote closing, diacritics input, and a color popup that appears while you type `#hex`, `rgb(...)` or a CSS color name. Comment-aware highlighting ignores keywords inside HTML `<!-- -->`, CSS `/* */`, PHP `//`, `#` and `/* */` blocks, and other language comment styles. New files stay as unsaved buffers until **Ctrl+S**. Ctrl+= and Ctrl+- zoom only the editor text; the rest of the UI stays put. Scroll over the tab strip to switch files.

Drag to select text immediately; use the mouse wheel, trackpad scrolling, or scrollbars to scroll the editor. Drag-to-scroll is disabled in the editor, including for touch.

### 🌍 Languages

Rust, Python, JavaScript, TypeScript, HTML, CSS, JSON, Markdown, TOML, YAML, Shell, SQL, C, C++, C#, Java, Go, PHP, Kotlin, Lua, Swift, Ruby, Dart, Scala, R, Perl, Elixir, Haskell, Zig, Nim, Julia, PowerShell, Assembly, Solidity, Objective-C and Groovy. Local word suggestions include language keywords, standard-library names, identifiers from the open file, and ready-to-run compile/test commands on an empty line. The AI ghost and suggestion list can appear together: use Up/Down and Tab or click to choose a word or the AI entry. Ctrl+Enter accepts the AI suggestion directly while the list is open; Esc dismisses the list.

### 🤖 Local AI ghost autocomplete

**Qwen 2.5 Coder 0.5B (code-only, Q4_0)** running locally via `llama.cpp`. No cloud, no API key, no network after the one-time model download. FIM prompting, context-aware multi-line suggestions, prompt caching, and a CPU priority boost for the local server. The sidebar shows the active GGUF and can switch between installed models.

Ghost text fades in token by token in an opaque, bordered block, so it never sits transparently on top of the surrounding source. It retries with a wider prompt when Qwen is slow and stops after repeated failures instead of looping. The **AI sidebar** is a responsive chat assistant with the optional Qwen Coder **Instruct** model; it works without an open file. It can propose create/modify/delete actions inside the active workspace, shows a reviewable plan, and only writes files after **Apply changes**. Full project generation happens in a fresh sandbox folder chosen by the model, which then becomes the workspace, so it cannot overwrite user files. Run → **Debug with AI** reviews the current file and lists suspected problems under **Problems**, with red underlines on the named lines. If no model is installed, enabling ghost text downloads Q4_0 or Q4_K_M automatically through Hugging Face, hf-mirror or ModelScope, choosing the fastest reachable mirror. The installer can fetch the code model, the optional chat model, or both.

### 🌐 Built-in WebView

Embedded WebKitGTK panel for live-previewing HTML, CSS, and JS. Serves your workspace on a local port, or opens the last `.html` file directly with `file://` when no folder is open, so its relative assets still resolve. The header reports the live viewport resolution and aspect ratio. Soft mouse-wheel scrolling works over the whole page (X11 passive wheel grabs plus the JS bridge), hardware rendering lets WebKit use its GPU compositor, software mode disables DMABUF/compositing, and the helper **suspends when hidden**. The panel slides and fades in and out, and does not open at startup when no workspace exists.

### 🐘 PHP server, SQLite and Adminer

**Run → PHP server + Adminer** starts a user-local PHP development server for the workspace and opens the Adminer database manager in its own WebView. Running a `.php` file starts the same server and opens that page in the PHP preview, so requests behave like a normal XAMPP/Apache document root instead of running the file as a CLI script; the globe button switches the same panel back to Adminer. PHP is optional: if the machine has no `php` or `sqlite3`, Kodemo downloads a self-contained static PHP build (with SQLite) into `~/.cache/kodemo/php` and Adminer into the same cache, so nothing needs root or a package manager. Adminer is fetched from several mirrors (adminer.org and the latest GitHub release) with a progress bar, and the server only opens its WebView after it answers a real HTTP request, which avoids spurious “connection refused” pages. **Import .sql as SQLite** converts a dump into a sibling `.sqlite` database, using the `sqlite3` CLI when available and PHP's SQLite3 extension otherwise. Adminer uses its own stylesheet for maximum readability, and Energy Saver stops the server with the rest of Kodemo's background work.

### 🎨 Themes and design tools

17 built-in themes, custom theme JSON import, custom TTF/OTF font import, full light/dark support, an AMOLED black mode, and an optional Kodemo-drawn title bar with modern, responsive window controls. Even with the built-in title bar, **every edge and corner of the window still resizes**: Kodemo draws an invisible 6 px grip band around the viewport and forwards it to the window manager, with the matching resize cursor. **Settings → Appearance** exposes **Corner roundness** (0–16 px) and **Shadow intensity** (0–200 %), applied live to panels, tabs, buttons, popups and dialogs. The color popup is compact and repositions above the caret near the window edge, with a live type preview, editable HEX field, hue scrolling and preset swatches. **CSS Design Tools** (`Ctrl+Shift+D`) previews and inserts `border-radius`, `box-shadow` and `font-size` declarations with numeric pickers, a shadow preview and copy/insert actions.

### 🌍 Internationalization

**English**, **Brazilian Portuguese** and **Spanish** out of the box, with instant switching across menus, settings, dialogs, the About window and status messages. Accented Latin characters and emoji are supported in the editor. The setup wizard follows the machine's `LANG` (`pt*`, `es*`, otherwise English) when choosing its initial language, and new HTML files use the system locale for `<html lang="…">`.

### 🧠 Whole-file ghost review

Inline ghost text completes the line you are typing. For changes elsewhere, `Ctrl+Shift+G` (View → **Review the whole file**, or the command palette) sends the entire open file to the local model and asks for a short list of insertions, replacements and deletions on **other lines**. The proposals appear in a floating card with the current line struck through next to each suggestion; **Accept all** applies them atomically and nothing changes until you accept. The parser tolerates loose local-model output (`12: code`, `Line 12: …`, `12: DELETE`, bullets and backticks) and ignores out-of-range or duplicate lines.

### 🖼️ Hover previews

Hover an image, SVG, video or audio file in the explorer, file picker or an editor path. Images and SVGs render at their original aspect ratio with the **original pixel size** in the caption. Opening an image or video in the editor decodes the **full-resolution asset** (up to a GPU-safe 4096 px, Lanczos-resampled) and uploads it with mipmaps, instead of stretching the 320 px hover thumbnail; the bundled logo and About banner are also filtered with Lanczos and mipmapped, so no asset looks compressed or softened by bilinear scaling. MP4/MKV/WebM/AVI/MOV and other videos play live frames inside the hover card (looping through ffmpeg) with a short sound sample through mpv or ffplay. Long names wrap onto their own row so size and resolution never overlap. Audio uses a low-latency buffer, and video hover sound can be disabled in Settings.

### 🛠️ Terminal and diagnostics

Type any command in the built-in terminal and press Enter — `fastfetch`, `ls`, `git status`, a compiler or a script all behave like a normal shell, with history and a workspace-relative working folder. Commands can also be inserted from the editor's right-click menu (selection or file path included). Compiler and interpreter output is parsed into **Problems**, with the error/warning count in the status bar; click a problem to jump to its file and line. Before Run or Compile starts, Kodemo checks the command against `PATH`, so a missing executable (`python3`, `lua`, `node`, `gcc`, `javac`, `ruby`, `php` and many others) is reported immediately with every missing program in one dialog; the same detection also catches shell errors in bash, zsh, fish and dash wording. Kodemo offers to install the matching apt packages through `pkexec`, with the install streamed in the terminal. Errors and crashes have optional sound cues.

The Explorer refreshes when a terminal command finishes, including plugin commands that generate project files.
Click a file or folder in the Explorer, then use Up/Down to navigate, Shift+Up/Down or Shift-click to select a range, and Ctrl-click (Cmd-click on macOS) to toggle individual items. Delete opens a confirmation before permanently deleting the selected items, including folder contents.

### Plugins

Kodemo loads plugin manifests from `~/.local/share/kodemo/plugins/<plugin>/kodemo-plugin.json` and `<workspace>/.kodemo/plugins/<plugin>/kodemo-plugin.json` when the workspace opens. Plugins can add top-bar menus and folder context-menu actions. Top-bar actions run in the workspace; folder actions run in the folder clicked. Plugin scripts run with your user permissions, so install only plugins you trust. VS Code extensions cannot run directly in Kodemo.

See the [plugin authoring guide](PLUGINS.md) for the manifest format and a complete example.

### 🎨 Appearance and setup

17 built-in themes, custom palettes, custom theme JSON and TTF import, three bundled UI font families (Inter, System Mono, Space Grotesk), an AMOLED black mode, and an optional built-in title bar. First-run setup is a three-step, responsive graphical wizard with live previews, or a text wizard (`kodemo --setup --tui`). The bundled Welcome project opens only on the first launch after installation; later launches reopen your last folder or start with a calm empty workspace (sidebar and WebView stay closed until a folder is opened). Settings can clear the cache or reinstall Kodemo from scratch.

### 🔔 Updates and recovery

Kodemo checks GitHub releases at startup and shows Kodemi the detective when a newer version or a missing local component is found. Unexpected crashes open a window with Kodemi and the error log in red instead of disappearing silently.

### ⚡ Auto-scaffold

Create an empty file and Kodemo fills in idiomatic boilerplate. One undo removes it. Multi-file scaffolds via `!axum`, `!react`, `!fastapi`.

### 🧩 Snippets

Emmet-compatible (`!`, `html:5`) plus a full **Bootstrap 5** library: `bs5` for the starter page and `bs5:navbar`, `bs5:card`, `bs5:form`, `bs5:modal`, `bs5:accordion`, `bs5:alert`, `bs5:badge`, `bs5:breadcrumb`, `bs5:button`, `bs5:button-group`, `bs5:carousel`, `bs5:collapse`, `bs5:dropdown`, `bs5:list-group`, `bs5:tabs`, `bs5:offcanvas`, `bs5:pagination`, `bs5:progress`, `bs5:spinner`, `bs5:table`, `bs5:toast`, `bs5:tooltip`, `bs5:input-group`, `bs5:floating-label`, `bs5:select`, `bs5:checks`, `bs5:range`, `bs5:validation`, `bs5:placeholder`, `bs5:figure`, `bs5:ratio`, `bs5:grid`, `bs5:hero`, `bs5:sidebar` and `bs5:footer`. **Tailwind CSS** is covered by `tw`, `tw:button`, `tw:card`, `tw:navbar`, `tw:hero`, `tw:alert`, `tw:badge`, `tw:form`, `tw:modal`, `tw:grid`, `tw:table`, `tw:dropdown`, `tw:tabs` and `tw:sidebar`. The trigger is included in each suggestion, and the popup shows the short trigger name instead of the full snippet body. File-name and path completion uses the workspace file list, and ghost suggestions don't hijack Enter — it always inserts a line break.

### 🔋 Energy Saver

Battery-aware profile that throttles CPU, suspends the WebView, and disables ghost text on low power. Fully configurable.

---

## Requirements

Kodemo targets machines that other IDEs have left behind.

### Minimum

| | |
| :--- | :--- |
| CPU | 64-bit dual-core, 1.6 GHz (x86-64 or ARM64) |
| RAM | **1 GB** (2 GB recommended for the local AI) |
| Disk | 40 MB without AI · **~450 MB** with the Q4_0 model · ~550 MB with Q4_K_M |
| GPU | OpenGL 2.0, or Mesa's software renderer |
| Display | 1024 × 600 |
| OS | Linux (X11 or Wayland), Windows 10, macOS 11 |
| Libraries | `libgl1`, `libx11-6`, `libxkbcommon0`, `libfontconfig1`, `libwebkit2gtk-4.1-0`, `curl` |
| Media and UI helpers (required) | `ffmpeg`/`ffprobe` for SVG and video hover frames, `mpv` for hover sound and inline media, `pipewire-bin` or `pulseaudio-utils` for low-latency UI cues, `yad` or `zenity` for native file and folder dialogs |
| Optional | `git` for the Git panel |

### Recommended

| | |
| :--- | :--- |
| CPU | Quad-core 2.0 GHz or better |
| RAM | 4 GB |
| Disk | 1 GB free for the editor, model and projects |
| GPU | Any OpenGL 3.3-capable GPU |
| OS | Debian 12 / Ubuntu 22.04 or newer, Windows 11, macOS 13+ |

A 2-core / 1.5 GB machine (tested on a POSITIVO Intel Celeron B800 laptop) runs the editor and the 0.5B model comfortably even with WebKit preview open. Keeping a Electron-class browser open at the same time is what makes a small machine swap.

---

## Installation

### Debian / Ubuntu

Download the `.deb` for your architecture (`amd64` or `arm64`) and install it:

```sh
sudo apt install ./Kodemo_0.1.0_amd64.deb
```

The installer asks, through debconf:

1. which **color theme** to start with;
2. whether to use **hardware (OpenGL) or software rendering**;
3. whether to enable the **WebKitGTK website preview** (`libwebkit2gtk-4.1-0` is a package dependency and is reused when already present);
4. which **UI font** to use;
5. whether to install the bundled **llama.cpp `llama-server`** and the local **Qwen Coder Q4_0** model now;
6. whether to also install the optional **Instruct** model for the chat sidebar.

After installation, the same choices are available in the three-step graphical wizard (appearance with live font/theme preview, local AI with resource warnings, then installs with progress). It opens automatically on first launch:

```sh
kodemo --setup        # GUI wizard
kodemo --setup --tui  # text wizard (neon truecolor banner)
kodemo --no-setup     # skip the first-run check
```

The final screen is centered and responsive; **Open Kodemo** launches the IDE directly. The package post-install step now launches that exact `kodemo --setup-done` window, so the `.deb` completion screen has the same 720 × 520 size, centered Kodemi artwork and type scale instead of a Yad notification with side-by-side content.

Skip a model during setup and Kodemo will offer to download it the first time you enable ghost suggestions; the Instruct model can be added later from **Settings → Local AI**.

Packages install the lowercase **`kodemo`** command (and the `kodemo-webview` helper). The capitalised **Kodemo** name is reserved for the desktop entry and package artifacts (`Kodemo_*.deb`, `Kodemo-*.tar.gz`, `Kodemo-*.AppImage`, `Kodemo-*.flatpak`):

```sh
kodemo ~/projects/my-app
kodemo --help
```

### Other platforms

Prebuilt Windows and macOS binaries are on the roadmap. For now, build from source.

---

## Building from source

### 1. Install the toolchain

Rust **1.85 or newer**:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
# or: sudo apt install cargo rustc
```

Linux build dependencies:

```sh
sudo apt install build-essential pkg-config libgl1-mesa-dev libx11-dev \
    libxkbcommon-dev libfontconfig1-dev libwebkit2gtk-4.1-dev \
    curl
```

The WebKitGTK and `curl` runtime pieces are required for the embedded preview and model downloads. The `.deb` also depends on `ffmpeg`, `mpv`, `pipewire-bin | pulseaudio-utils` and `yad | zenity`: hover previews, inline media, UI sounds and the native file dialog now work out of the box instead of silently falling back. `git` stays optional for source control.

### 2. Build

```sh
git clone https://github.com/miguel04685/kodemo.git
cd kodemo
cargo build --release --offline --bins
```

The `--offline` flag is supported and recommended for reproducible builds; delete it if you need Cargo to fetch crates for the first time.

Binaries land in `target/release/`:

- `kodemo` — the editor;
- `kodemo-webview` — the WebKit helper (optional at runtime).

Run it:

```sh
./target/release/kodemo
./target/release/kodemo ~/projects/my-app
```

If the GPU driver refuses to create a context, Kodemo relaunches itself with Mesa's software rasterizer. Force it with:

```sh
kodemo --software
```

For a complete option list, including model download commands and the setup wizards:

```sh
kodemo --help
```

### 3. Test

```sh
cargo test --offline
```

---

## Packaging a .deb

```sh
./packaging/build-deb.sh
```

This builds both binaries, stages the desktop file, icons, the jumping Kodemi image and — when available — the bundled `llama.cpp` runtime, then writes:

```
target/Kodemo_0.1.0_amd64.deb
```

Cross-building is intentionally refused: the package embeds native shared libraries, so build the ARM64 package on an ARM64 machine (or in an ARM64 container). The same script then produces `Kodemo_0.1.0_arm64.deb`.

Package contents, installation size and dependency prompts live in `packaging/debian/` (`control.in`, `postinst`, `templates`).

### Portable tarball

```sh
./packaging/build-tarball.sh
```

Produces `target/Kodemo-0.1.0-linux-<arch>.tar.gz` with both lowercase binaries, the license, README, desktop file, icon and the locally bundled `llama.cpp` runtime when present.

### AppImage

```sh
APPIMAGETOOL=/path/to/appimagetool ./packaging/build-appimage.sh
```

Produces `target/Kodemo-0.1.0-<arch>.AppImage`. The `AppRun` launcher puts `kodemo-webview` on `KODEMO_WEBVIEW_HELPER` and keeps the helper beside the editor. `appimagetool` is a build-time tool and is not bundled.

### Flatpak

```sh
./packaging/build-flatpak.sh
flatpak install --user target/Kodemo-0.1.0-<arch>.flatpak
```

The manifest is `packaging/flatpak/io.github.miguel04685.Kodemo.yml` (app ID `io.github.miguel04685.Kodemo`) and uses the GNOME 50 runtime so WebKitGTK is the runtime copy. It needs `org.flatpak.Builder` and `org.gnome.Sdk//50` installed:

```sh
flatpak install --user flathub org.flatpak.Builder org.gnome.Sdk//50
```

The Flatpak is built from the release binaries already in `target/release/`, so run the release build first (the script does it automatically).

### Release artifacts for the first Alpha

The current Linux AMD64 build produces:

| Artifact | Path |
| :--- | :--- |
| Debian package | `target/Kodemo_0.1.0_amd64.deb` |
| Portable tarball | `target/Kodemo-0.1.0-linux-x86_64.tar.gz` |
| AppImage | `target/Kodemo-0.1.0-x86_64.AppImage` |
| Flatpak bundle | `target/Kodemo-0.1.0-x86_64.flatpak` |

---

## Configuration

Settings live in `~/.config/kodemo/settings.json` (or `$XDG_CONFIG_HOME/kodemo/settings.json`) and can be edited by hand or through **File → Settings**.

Useful environment variables:

| Variable | Effect |
| :--- | :--- |
| `KODEMO_CONFIG_DIR` | Use a different settings folder (portable installs, tests) |
| `KODEMO_WEBVIEW_HELPER` | Point at a specific `kodemo-webview` binary |
| `KODEMO_LLAMA_SERVER` | Point at a specific `llama-server` binary (portable/AppImage builds set this) |
| `KODEMO_SOFTWARE_CHILD` | Internal flag used by the software-rendering relaunch |
| `LIBGL_ALWAYS_SOFTWARE=1` | Force Mesa's software renderer |

Model files are discovered in `~/.local/share/kodemo/models/`; `llama-server` in `~/.local/share/kodemo/llama/`, `~/.local/bin/`, `/usr/lib/kodemo/llama/` or `PATH`.

---

## Performance

Kodemo releases resources when they aren't in use:

| State | Approximate memory |
| :--- | :--- |
| Idle, start page, AI off, no WebView | **~65 MB** (77 MB with the first-run missing-dependency popup) |
| Project open, AI off, WebView closed | **~100 MB** |
| + Local AI loaded | **~400 MB** |
| + WebView showing a real website | **~700 MB** |
| **After AI unload + WebView suspend** | **~120 MB** |

*Measured as RSS for the whole process tree on Linux (Hardware OpenGL, AMD/Intel Mesa driver). The CPU/RAM indicator in the top bar sums Kodemo, the WebView helper, the Qwen server and any terminal child process.*

---

## Alpha release notes

This first GitHub Alpha focuses on the details that make the editor feel finished:

- **Window resizing with the built-in title bar** — the frameless window now tracks the pointer within 6 px of every edge and corner, shows the correct resize cursor and starts a native `_NET_WM_MOVERESIZE` drag, so the internal window controls no longer cost you resize handles.
- **True asset quality** — editor image/video viewing decodes at full resolution (capped at 4096 px) with Lanczos resampling and mipmapped textures; the logo and About banner are no longer downscaled to a soft 256/560 px copy.
- **Appearance controls** — **Corner roundness** and **Shadow intensity** sliders in Settings drive every widget, tab, popup, modal and window shadow live.
- **Continuous editor drag-scroll** — while a mouse selection is being dragged, the editor keeps scrolling when the pointer sits still above or below the text area, with speed ramping up to 2× the edge distance.
- **Whole-file ghost review** (`Ctrl+Shift+G`) — Qwen reads the entire file before answering (only the model's own context limit trims the excerpt, from the end) and proposes replacements and deletions on specific lines. The lines it would change are underlined in red inside the editor, the card shows the current line struck through in red above its green replacement, and nothing is written until **Accept all**.
- **Spanish** — full UI translation with the same instant switching as English and Portuguese, plus `es` detection in the setup wizard and CLI.
- **Neon TUI** — `kodemo --help` and `kodemo --setup --tui` print a truecolor banner and blue/green/purple section headers (plain text when piped).
- **About** — a tabbed, frosted modal (Overview / Story / Q&A / License) with a banner hero, version and runtime chips, device card, the Positivo Celeron B800 / 1.5 GB RAM story, a short Q&A and a plain-language explanation of the GNU GPL v3. It paints above every other floating surface.
- **One slide animation** — the terminal panel now uses the sidebar's exact 180 ms cubic-out curve and clipping (no separate opacity fade), so both panels move like the same material.
- **Modern chrome** — softer accent hover halos, rounded tabs that follow the roundness setting, a translucent tab hover wash, hairline status bar, and a roomier Bootstrap-5/Deepin-style spacing scale.

- **Responsive chrome** — the Run/Executar button measures its label, CPU/RAM and Energy Saver indicators only appear at widths that leave room for search, and window controls are drawn as modern rounded hover targets.
- **AI sidebar** — bubbles wrap inside both side gutters, the composer stacks vertically on narrow sidebars, the send button measures its label, and Enter sends only from the focused composer.
- **Terminal** — the panel slides up from the bottom edge when it opens and slides back down when it closes, with the contents riding the moving edge instead of squeezing and fading. Arbitrary typed commands work with history, and missing interpreters/compilers trigger an apt-install prompt.
- **Preview panel** — stable width, soft wheel scrolling, direct `file://` preview when no folder is open, and a live viewport resolution/aspect-ratio label.
- **Editor input** accepts dead keys and composed diacritics (for example `á`, `é`, `ç`) on X11, including empty pre-edit events.
- **Ghost autocomplete** is drawn as an opaque rounded chip with a border on one line, placed after existing text; Tab inserts the full multi-line suggestion. Suggestions are sampled a little hotter (with presence/frequency penalties) and any line already present in the document is dropped, so completions add new code instead of echoing the file. The default model is **Coder Base** rather than Instruct. Every answer is checked before it is shown: English sentences, guesses that close blocks the code never opened, and one-letter trailing noise are discarded instead of being drawn as ghost text.
- **Memory with AI on** — the local model is released after four quiet minutes and restarted on the next keystroke; the server also runs an 8-bit KV cache so the context costs about half the RAM.
- **Model installs** try every mirror (Hugging Face, hf-mirror, ModelScope), validate the GGUF magic bytes before installing, and the CLI download commands use the same fallbacks.
- **Sidebars** — creating a folder switches to the explorer, the AI assistant keeps its own wider width, and the Send button wraps under the composer instead of overflowing at narrow widths.
- **Tabs** — the active underline and scroll handles use the current palette, and one mouse-wheel notch moves exactly one tab with a short cooldown, so the strip no longer flashes through documents.
- **Title bar search** grows to fill all free space and only shrinks when the CPU/RAM readout needs the room.
- **Model downloads** use bartowski's Qwen 2.5 Coder 0.5B GGUF mirrors for Q4_0/Q4_K_M (the official Qwen base GGUF repo is private/401), and the Download button appears whenever the code model is absent, even if an Instruct model exists.
- **Bootstrap 5 and Tailwind CSS snippets** cover the component libraries and display readable trigger labels in the popup.
- **CSS Design Tools** add border-radius, box-shadow and font-size pickers with a live preview.
- **PHP comments** (`//`, `#`, `/* */`) and HTML/CSS comment blocks are excluded from keyword highlighting.
- **Video hover previews** play the video with ffmpeg instead of freezing on one frame, loop while hovered, and stop the decoder when the pointer leaves.
- **Setup completion** places “Your setup is done!” exactly in the center of the window, both horizontally and vertically. The `.deb` post-install step launches that same `kodemo --setup-done` window instead of a Yad dialog, so both paths share the 720 × 520 layout and typography.
- **UI sounds** use preloaded PCM WAV clips with low-latency players (`pw-play`, `paplay`, `aplay`, then `mpv`/`ffplay`), so success and error cues start without the previous MP3 delay.
- **Ghost autocomplete, second pass** — suggestions are compared with collapsed whitespace, so a line rewritten with different indentation is still recognised as a duplicate; text that repeats the line being typed or the code already to the right of the caret is dropped, and an empty or all-duplicate answer is retried once with the same FIM anchors before the caret is left bare. A tiny line-spanning filter keeps the ghost chip from covering existing characters.
- **Ghost autocomplete, third pass** — the prompt now starts at the top of the file (or at a whole-line boundary once the file outgrows the small context), so llama.cpp reuses its prompt cache instead of re-reading a shifting window, and only one request is in flight at a time: keystrokes during a slow answer no longer queue behind stale work. Measured on two old cores with Qwen 0.5B, a cached suggestion returns in ~0.3 s while a cold prompt prefills at ~13 tokens/s, which is why the inline window stays compact and the full-file read belongs to the explicit whole-file review.
- **Butter-smooth terminal** — the terminal renders only the rows inside the viewport on a fixed row grid (thousands of lines no longer cost a layout pass each frame) and the wheel moves an eased scroll target, so output follows a frame-rate independent curve instead of jumping in discrete steps. Follow mode keeps the newest line in view until you scroll up.
- **Popup close animations** — every dialog (About, Settings, Help, Quick Open, CSS Design Tools, maintenance/update, prompt, confirm, missing-tool and the inline colour picker) fades out over 130 ms with its backdrop and panel fill, matching the fade it gets on open; interactions are disabled while it fades.
- **Start page** — the Recent heading and its “Close All” action are centred together on one 16 px baseline, over a centred block of recent files/folders that use 17 px rows with a 1 px gap, so the section lines up with the hero above and each remove button stays next to its name.
- **Title bar** — the logo and “Kodemo” label are flush to the bar's own gutter with no extra horizontal margin, and the transparent matte around the icon is colour-bled from the mark so no pale rim can appear at any size or theme.
- **Window fade-in** — measured from the first painted frame rather than process start, so the 220 ms fade actually appears instead of being consumed by font and model startup.
- **Editor drag scroll** — dragging a selection past the top or bottom edge scrolls the view, with speed ramping the further the pointer moves beyond the edge.
- **Mandatory media helpers** — the `.deb` now depends on `ffmpeg`, `mpv`, `pipewire-bin | pulseaudio-utils` and `yad | zenity`, so hover previews, inline audio/video, UI cues and the native picker are guaranteed present.
- **Chrome details** — the title bar measures the logo and “Kodemo” label instead of using a fixed box, the sidebar search field wraps long queries mid-word, recent files/folders keep their remove button tight against the name, and the AI composer's Send button uses the high-contrast on-accent text colour.
- **Asset cleanup** — the PNGs had semi-transparent white edge pixels left by background removal; those fringe pixels now take the colour of the neighbouring subject, removing the pale outline around Kodemi, the banner and the icon.
- **About** keeps its creator note, “Made in Brazil 🇧🇷, with ❤️”, with the flag and heart painted as vectors so no emoji font is needed.
- **Lower overhead** — the editor no longer clones the whole document on every frame to detect auto-close pairs, and the GL surface requests no depth, stencil or MSAA attachments so drivers pick their fastest config.

---

## License

Kodemo is **free software** licensed under the **GNU General Public License, version 3 only** (`GPL-3.0-only`). See [`LICENSE`](LICENSE), which opens with Kodemo's copyright notice and a summary of bundled asset licenses before the full GPL text.

You may use, study, share and modify Kodemo under the GPL. **Proprietary use, proprietary redistribution and closed-source derivative works are not permitted.** If you distribute a modified Kodemo, you must provide its complete corresponding source under the same license.

Bundled third-party assets keep their own licenses:

- **Inter**, **JetBrains Mono**, **Space Grotesk** — SIL Open Font License 1.1;
- **Phosphor Icons** — MIT;
- **llama.cpp**, when bundled in a package — MIT.

The local Qwen model is downloaded separately and is subject to the Qwen license.
