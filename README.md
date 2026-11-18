# claude-swap

Interactive TUI to switch between Claude Code accounts instantly — no re-login, no juggling config dirs.

```
claude-swap · live: me@personal.com · claude is running

   Email                            Plan      Session      Week         Fable        Last       Auth
▸  me@work.com                      max 20x   10% 00:30    61% Aug 1    54% Aug 1    39m ago    ok
✓  me@personal.com                  max 5x    5% 01:40     11% Aug 1    18% Aug 1    now        ok
```

Each row shows the plan (with rate-limit multiplier), usage for the session / weekly / model-scoped windows with **when each window resets**, last use, and token health — fetched live for every account in parallel on launch.

## Install

```sh
cargo install --path .
```

Requires Linux and a nightly-friendly Rust with edition 2024 support. (macOS stores Claude Code credentials in the Keychain, which this tool doesn't speak yet.)

## Usage

Run `claude-swap`. Everything is interactive:

| Key | Action |
| --- | --- |
| `↑↓` / `jk` | move selection |
| `Enter` | swap to the selected account (with confirmation) |
| `Del` / `d` | delete the selected profile (never touches your live session) |
| `Ctrl+A` | add an account via the claude.ai OAuth flow |
| `c` | capture the current live session as a profile |
| `r` | rescan live state + refresh usage |
| `q` / `Esc` | quit |

**Adding an account** (`Ctrl+A`): the dialog shows an authorize URL (`Ctrl+O` opens it, `Ctrl+Y` copies it). Log in on claude.ai, paste the code back, done — the account is saved without touching your current session.

Over SSH, `Ctrl+Y` sends the URL to your *local* terminal's clipboard with an OSC 52 escape sequence (Windows Terminal, iTerm2, kitty, WezTerm, Alacritty, foot, Ghostty; inside tmux, `set -g set-clipboard on`). Locally it uses `wl-copy`, `xclip` or `xsel`, falling back to OSC 52. If your terminal has neither, select the URL with the mouse: it runs edge to edge with no dialog border beside it, so the selection holds only the URL, and browsers drop the line breaks when you paste it.

## How it works

Claude Code on Linux keeps its session in two places:

- `~/.claude/.credentials.json` — OAuth access/refresh tokens
- `~/.claude.json` — the `oauthAccount` identity blob (among lots of unrelated state)

claude-swap stores one profile per account under `~/.config/claude-swap/profiles/` (mode `0600`) and swaps by atomically replacing the credentials file and patching **only** the `oauthAccount` key of `~/.claude.json` — everything else (projects, settings, history) is left untouched and stays shared across accounts.

Housekeeping it does for you:

- **Token sync-back** — Claude Code rotates tokens as it runs; every launch/rescan copies the freshest tokens back into the matching profile.
- **Idle-account refresh** — expired tokens of non-active profiles are refreshed in the background (the active account is never refreshed behind Claude Code's back), so parked accounts stay usable indefinitely.
- Swapping while `claude` is running is detected and warned about — running sessions keep the old account until restarted.

## Caveats

- The OAuth flow, profile, and usage endpoints are undocumented and reverse-engineered from what Claude Code itself does; Anthropic can change them at any time. `examples/login_poc.rs` is a standalone test bench for re-validating/patching the flow when that happens.
- Tokens are stored in plaintext files (owner-only permissions). Treat `~/.config/claude-swap/` like you treat `~/.claude/`.
- Subscription (Pro/Max) accounts only — console/API-billing accounts are out of scope.
- Not affiliated with or endorsed by Anthropic.
