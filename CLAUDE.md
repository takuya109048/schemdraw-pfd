# Rust Project Rules

The implementation lives in `rust/` (`rust/Cargo.toml`).

## Build and run

Run cargo commands inside `rust/`:

- Build release binary: `cargo build --release` (produces `rust/target/release/pfd`)
- Run CLI: `./target/release/pfd ../examples/feed_heating.json -o out.svg`

## Test code

- Run all tests: `cargo test --release`
- Filter snapshot cases: `PFD_CASE=<substring> cargo test --release --test snapshots`
- Update layout/render snapshots after an intended change:
  `PFD_UPDATE_SNAPSHOTS=1 cargo test --release --test snapshots`
- Shared test fixtures live in `tests/cases/`, `tests/snapshots/`, and `examples/`.

## Lint and format

- Check formatting: `cargo fmt --check`
- Format code: `cargo fmt`
- Lint: `cargo clippy --locked --all-targets -- -D warnings`
