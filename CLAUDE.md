# Rust Project Rules

## Build and run

- Build release binary: `cargo build --release` (produces `target/release/pfd`)
- Run CLI: `./target/release/pfd examples/feed_heating.json -o out.svg`

## Test code

- Run all tests: `cargo test --release`
- Filter snapshot cases: `PFD_CASE=<substring> cargo test --release --test snapshots`
- Update layout/render snapshots after an intended change:
  `PFD_UPDATE_SNAPSHOTS=1 cargo test --release --test snapshots`
- Integration tests live in `tests/*.rs`; shared fixtures live in `tests/cases/`, `tests/snapshots/`, and `examples/`.

## Lint and format

- Check formatting: `cargo fmt --check`
- Format code: `cargo fmt`
- Lint: `cargo clippy --locked --all-targets -- -D warnings`
