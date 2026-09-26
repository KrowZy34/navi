# Testing Capabilities — teto-assistant

**Strict TDD Mode**: enabled
**Detected**: 2026-09-25

## Test Runner

- Command: `cargo test`
- Framework: Rust built-in test harness (`cargo test`)

## Test Layers

| Layer       | Available | Tool                    |
| ----------- | --------- | ----------------------- |
| Unit        | ✅        | `cargo test --lib`      |
| Integration | ✅        | `cargo test --test '*'` |
| E2E         | ❌        | —                       |

## Coverage

- Available: ❌
- Command: — (Optional future tooling: `cargo-tarpaulin` or `cargo-llvm-cov`)

## Quality Tools

| Tool         | Available | Command                                     |
| ------------ | --------- | ------------------------------------------- |
| Linter       | ✅        | `cargo clippy --all-targets -- -D warnings` |
| Type checker | ✅        | `cargo check`                               |
| Formatter    | ✅        | `cargo fmt --check`                         |
