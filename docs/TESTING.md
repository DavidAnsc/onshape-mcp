# Testing Onshape MCP

Run the checks from the repository root.

```bash
make test
make check-all
CASE="list_documents / normal" cargo test --locked --manifest-path rust/Cargo.toml --test replay
```

The tests use local mock servers and test credentials. The replay suite compares the requests the server sends to Onshape, the result it returns, and files it writes. The protocol tests exercise the built binary over stdio and Streamable HTTP.

## Stage fixture updates

The checked-in cases live in `parity/cases/`. To record candidates for one tool or case, set `CASE` to a substring of `tool / case name`. Set `RECORD_TO` to a new directory.

```bash
CASE="list_documents / normal" RECORD_TO="$PWD/rust/target/review-list-documents" \
  cargo test --locked --manifest-path rust/Cargo.toml --test replay record_candidates -- --ignored
```

The recorder writes selected cases to `RECORD_TO`. Compare the candidate requests, results, and files with the baseline. Copy just the approved cases into the corresponding tracked fixture and rerun replay.

For a new scenario or a changed upstream request, prepare a tool JSON file in a separate directory and pass that directory as `RECORD_FROM`. Files in this directory override the matching checked-in tool files while recording. Supply the scenario name, arguments, and the expected Onshape exchanges with their fake responses. Use `"exchanges": []` if the scenario makes no upstream calls. For a timeout, use a recorded status of `0`. The recorder stages the observed result, exchanges, and output files. It reports unexpected or missing requests so the mock responses can be corrected before reviewing the candidate.

## Memory benchmarks

This command measures server RSS during a section screenshot and with up to ten concurrent HTTP sessions using the release build.

```bash
TRIANGLES=20000 cargo test --locked --release --manifest-path rust/Cargo.toml \
  --test protocol -- --ignored --nocapture --test-threads=1
```

The screenshot workload reports idle RSS, sampled peak RSS, RSS after rendering, and elapsed time. The HTTP workload reports RSS at idle and with one, three, and ten sessions.

## Coverage

Run `make test-cov` with `jq`, `llvm-cov`, and `llvm-profdata` on `PATH`. Use LLVM tools from the Rust toolchain's `llvm-tools-preview` component or tools that match the LLVM version in `rustc -vV`. You can set `LLVM_COV` and `LLVM_PROFDATA` to absolute tool paths. CI requires at least 80% Rust line coverage on Linux.
