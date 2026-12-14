# Contributing to blazify

Thanks for helping. This file says what a change needs before it can merge.

## Ground rules

- **Official surfaces only.** The Spotify Web API, the Web Playback SDK and Spotify Soloist. No private or undocumented endpoint, no code or constant taken from another Spotify client, no DRM work of any kind, no offline audio and no free-tier playback.
- **No secrets in the repository.** No client id, token or key in code, tests, fixtures or logs. Your own client id goes in `.cargo/config.toml`, which git ignores.
- **Small changes.** One concern per pull request. Open an issue first for anything larger than a fix, so we can agree on the shape before you write it.

## Setting up

1. Install Rust through [rustup](https://rustup.rs). The toolchain version comes from `rust-toolchain.toml`.
2. Install the build tools of your system, listed under [Requirements](README.md#requirements).
3. Install `cargo-deny` once: `cargo install cargo-deny --locked`.
4. Follow [Getting started](README.md#getting-started) to sign in with your own Spotify app.

## Before you open a pull request

Run the full check. All four must pass:

```powershell
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny check
```

A fix comes with a test that fails without it. Never edit a test to make it pass.

## Code style

The lints in `Cargo.toml` enforce most of this. Never silence one with `#[allow]`. Fix the cause, or put `#[expect(lint, reason = "...")]` on the one site that needs it.

- **Types carry meaning.** Ids, durations and volumes are newtypes, never a bare `String` or integer. A value that is one of several things is an enum with data, not a struct of `Option`s and `bool`s.
- **No escape hatches.** No `unwrap`, `expect`, `panic!` or integer `as` outside tests, and no `unsafe`. Use `try_from`, `?` and typed errors.
- **Parse at the edge.** HTTP replies, WebSocket frames, database rows and environment values are parsed once, in the crate that owns that edge, into typed values.
- **Errors have names.** Each crate has a `thiserror` enum with one variant per cause. Never drop a `Result` with `let _ =`.
- **Match exhaustively.** No wildcard arm over our own enums, so a new variant shows every place that must handle it.
- **Bounded everything.** Every list has a page size, every cache a size limit, every wait a timeout.
- **The UI thread never blocks.** No network, disk or SQL call in `crates/ui`. Work runs on engine threads and comes back as events.
- **Size limits.** Functions stay under 100 lines and files under 800.
- **Docs.** Every item has a rustdoc line. Comments say why, never what.

## Layout

| Crate | Owns |
| --- | --- |
| `model` | plain shared types and ids, no I/O |
| `store` | the SQLite database |
| `spotify-web` | all HTTPS to Spotify, sign-in, rate limits |
| `soloist` | the Soloist child process and its socket |
| `sdk-host` | the webview that runs the Web Playback SDK |
| `engine` | background threads that tie the above together |
| `ui` | GPUI views |
| `app` | the executable |

Dependencies point down this table. A lower crate never names a higher one.

## Commits

Titles look like `(area): summary`: lowercase, imperative, plain ASCII, at most 72 characters, no period. The area is the crate or topic (`ui`, `engine`, `store`, `web`, `soloist`, `sdk`, `model`, `ci`, `build`, `deps`, `docs`). When no area fits, use the kind of change (`add`, `fix`, `improve`, `refactor`, `perf`, `test`, `chore`, `revert`).

```
(store): keep the tracks of opened playlists
(fix): progress bar resets after a seek
```

Each commit builds and passes on its own.

## Performance

blazify aims for under 150 MB of memory with a 50,000 track library, no CPU use when paused and hidden, and a scroll frame under 8 ms. A performance change says what was measured, before and after, with units.

## Licensing

By contributing you agree that your work is licensed under both the MIT and the Apache 2.0 licenses, the same as blazify.
