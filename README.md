# claude-swap

Switch between Claude Code accounts instantly — no re-login, no juggling config dirs. Comes as two independent programs over the same backend:

- **`claude-swap`** — an interactive terminal UI
- **`claude-swap-gui`** — a desktop app built with [gpui](https://gpui.rs)

```
claude-swap · live: me@personal.com · claude is running

   Email                            Plan      Session      Week         Fable        Last       Auth
▸  me@work.com                      max 20x   10% 00:30    61% Aug 1    54% Aug 1    39m ago    ok
✓  me@personal.com                  max 5x    5% 01:40     11% Aug 1    18% Aug 1    now        ok
```

Each account shows its plan (with rate-limit multiplier), usage for the session / weekly / model-scoped windows with **when each window resets**, last use, and token health — fetched live for every account in parallel.

Runs on **Linux** and **Windows**. (macOS stores Claude Code credentials in the Keychain, which this tool doesn't speak yet.)

## Install

Needs Rust 1.85 or newer (edition 2024).

```sh
cargo install --path crates/cli   # claude-swap, the terminal UI
cargo install --path crates/gui   # claude-swap-gui, the desktop app
```

Or build both with `cargo build --release`; the binaries land in `target/release/`.

The terminal UI has no system dependencies. The desktop app needs, to build:

- **Linux** — the development packages of xkbcommon, xcb, Wayland, fontconfig, freetype and Vulkan. Debian/Ubuntu: `sudo apt install libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libx11-xcb-dev libwayland-dev libfontconfig-dev libfreetype-dev libvulkan-dev`. Running it needs a Vulkan driver.
- **Windows** — the MSVC toolchain with the Windows SDK (what `rustup` asks for anyway). A release build compiles its shaders with the SDK's `fxc.exe`; if it isn't found, point `GPUI_FXC_PATH` at it.

## The terminal UI

Run `claude-swap`. Everything is interactive:

| Key | Action |
| --- | --- |
| `↑↓` / `jk` | move selection |
| `Enter` | swap to the selected account (with confirmation) |
| `Del` / `d` | delete the selected profile (not the active one) |
| `Ctrl+A` | add an account via the claude.ai OAuth flow |
| `r` | rescan live state + refresh usage and plans |
| `q` / `Esc` | quit |

**Adding an account** (`Ctrl+A`): the dialog shows an authorize URL (`Ctrl+O` opens it, `Ctrl+Y` copies it). Log in on claude.ai, paste the code back, done — the account is saved without touching your current session.

Over SSH, `Ctrl+Y` sends the URL to your *local* terminal's clipboard with an OSC 52 escape sequence (Windows Terminal, iTerm2, kitty, WezTerm, Alacritty, foot, Ghostty; inside tmux, `set -g set-clipboard on`). Locally it uses `wl-copy`, `xclip` or `xsel` on Linux and `clip` on Windows, falling back to OSC 52. If your terminal has neither, select the URL with the mouse: it runs edge to edge with no dialog border beside it, so the selection holds only the URL, and browsers drop the line breaks when you paste it.

## The desktop app

Run `claude-swap-gui`. Every account is a row with its usage meters and a **Switch** button; **Add account** walks through the same claude.ai login (open the page, paste the code back). The window follows the system's light or dark appearance.

It refreshes usage and plans every five minutes.

| Key | Action |
| --- | --- |
| `Ctrl+N` | add an account |
| `Ctrl+R` / `F5` | rescan live state + refresh usage and plans |
| `Enter` / `Esc` | confirm / cancel a dialog |
| `Ctrl+Q` | quit |

## How it works

Claude Code keeps its session in two places under your home directory (`~` on Linux, `%USERPROFILE%` on Windows):

- `~/.claude/.credentials.json` — OAuth access/refresh tokens
- `~/.claude.json` — the `oauthAccount` identity blob (among lots of unrelated state)

claude-swap stores one profile per account under `~/.config/claude-swap/profiles/` on Linux (mode `0600`) or `%APPDATA%\claude-swap\profiles\` on Windows, and swaps by atomically replacing the credentials file and patching **only** the `oauthAccount` key of `~/.claude.json` — everything else (projects, settings, history) is left untouched and stays shared across accounts.

Housekeeping it does for you:

- **The live session is always saved** — whatever account Claude Code is logged in to becomes a profile the moment claude-swap sees it: at startup, and every few seconds while it is open (so a `claude /login` in another terminal shows up on its own). Swapping therefore never loses a session; if saving one ever fails, swapping is refused until it works. For the same reason the active account's profile can't be deleted — switch away first.
- **Token sync-back** — Claude Code rotates tokens as it runs; every rescan, and every swap, first copies the freshest tokens back into the matching profile.
- **Idle-account refresh** — expired tokens of non-active profiles are refreshed in the background (the active account is never refreshed behind Claude Code's back), so parked accounts stay usable indefinitely.
- **Plan refresh** — Claude Code records an account's plan at login and keeps it, whatever happens to the subscription afterwards. claude-swap asks the server instead, every time it refreshes usage: an upgrade or downgrade shows up in the Plan column and on the status line, and the next swap to that account hands Claude Code its session with the plan as it is now. (To bring the *active* account's session up to date, swap to it again and restart Claude Code.)
- **Usage of the active account** — the usage endpoint is rate limited per account, and Claude Code asks it for the active one too. When it refuses, claude-swap shows the usage Claude Code itself cached (at most an hour old) instead of nothing.
- Swapping while `claude` is running is detected and warned about — running sessions keep the old account until restarted. (On Windows this detects the native `claude.exe`; an npm install runs as `node.exe` and isn't detected.)

## Project layout

| Crate | What it is |
| --- | --- |
| `crates/core` (`claude-swap-core`) | The backend, with no UI code: profile store, live-session IO, the swap, OAuth login and refresh, usage parsing, and `Manager`, which ties them together for any frontend. Slow work comes out as blocking calls and job values each frontend runs on its own threads. |
| `crates/cli` (`claude-swap`) | The terminal UI (ratatui). |
| `crates/gui` (`claude-swap-gui`) | The desktop app (gpui). |

## Caveats

- The OAuth flow, profile, and usage endpoints are undocumented and reverse-engineered from what Claude Code itself does; Anthropic can change them at any time. `crates/core/examples/login_poc.rs` (`cargo run -p claude-swap-core --example login_poc`) is a standalone test bench for re-validating/patching the flow when that happens.
- Tokens are stored in plaintext files readable only by your user. Treat the profiles directory like you treat `~/.claude/`.
- Subscription (Pro/Max) accounts only — console/API-billing accounts are out of scope.
- Not affiliated with or endorsed by Anthropic.
