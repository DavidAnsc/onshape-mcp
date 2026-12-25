# Development Setup

On macOS or Linux, install Rust 1.88 or newer, CMake, and a C++ toolchain. Run the server from the repository root.

```bash
cargo build --locked --manifest-path rust/Cargo.toml
cargo run --locked --manifest-path rust/Cargo.toml
cargo run --locked --manifest-path rust/Cargo.toml -- --http --port 3000
```

The first run command uses stdio. The second serves Streamable HTTP at `http://127.0.0.1:3000/mcp`. To use REST, set `ONSHAPE_API_ENABLED=1`, `ONSHAPE_ACCESS_KEY`, and `ONSHAPE_SECRET_KEY` in the environment or in a `.env` file in the working directory. Use `ONSHAPE_LOG=debug` to log API request totals per tool to stderr.

For an editor client, set its stdio command to the built binary's absolute path. Set a breakpoint by pointing a Rust-capable debugger to `rust/target/debug/onshape-mcp` and setting its working directory to the repository root.

## Encrypted credentials

To launch the server using a GPG-encrypted environment file, run `scripts/run-with-creds.sh` or set it as the client's stdio command. The launcher reads these assignments from `~/.credentials/onshape.env.asc`.

```sh
ONSHAPE_API_ENABLED=1
ONSHAPE_ACCESS_KEY=your_access_key
ONSHAPE_SECRET_KEY=your_secret_key
```

Set `ONSHAPE_CREDS_GPG` to use a different file. The launcher uses `rust/target/release/onshape-mcp` when available, then looks for `onshape-mcp` on `PATH`. Set `ONSHAPE_MCP_BIN` to override the binary. Arguments such as `--http --port 3000` are passed through.

## Checks

Run `make check-all` from the repository root. The [testing guide](TESTING.md) covers fixtures, benchmarks, and CI coverage.
