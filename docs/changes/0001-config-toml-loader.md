# Change 0001: Typed `config.toml` Loader and Runtime Wiring

- **Date:** 2026-12-09
- **Issue / PR:** Closes `#1` · PR `#12` (`980e761`)

## Summary
Eliminated hardcoded endpoints, model filenames, CWD-relative `memory.db`, and hardcoded user paths from `src/main.rs` by introducing a strict, validated TOML configuration module (`NaviConfig`) synchronized with `config.example.toml`.

## Key Changes
| File | Change |
| :--- | :--- |
| `Cargo.toml`, `Cargo.lock` | Added `toml = "0.8"`. |
| `src/lib.rs` | Exported `pub mod config`. |
| `src/config/mod.rs` | Implemented `NaviConfig` (`#[serde(default, deny_unknown_fields)]`), `ConfigError`, portable `expand_tilde`, `NAVI_CONFIG` -> `XDG_CONFIG_HOME` -> `~/.config/navi/config.toml` resolution, startup validation, and 7 unit tests. |
| `src/synthesis/piper.rs` | Added `PiperTtsEngine::with_bin` builder to accept configured `piper_bin`. |
| `src/main.rs` | Wired `NaviConfig::load_or_default()`, `EnvFilter` from `daemon.log_level`, automatic SQLite parent directory creation, and configured endpoints/paths/thresholds. |
| `tests/config_test.rs` | Added contract test parsing and validating `config.example.toml` directly plus disk-loading and missing-file tests. |

## Verification
- `cargo fmt --all -- --check` — passed
- `cargo clippy --locked --all-targets -- -D warnings` — passed
- `cargo test --locked` — 131/131 passed (91 unit + 40 integration)
- GitHub Actions CI on PR `#12` — Format, Clippy, and Test all passed
