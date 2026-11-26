# cyg-server workspace Justfile

default:
    @just --list

# Run all workspace tests
test:
    cargo test --workspace

# Run tests for a specific crate (e.g. `just test-crate engine-server`)
test-crate crate:
    cargo test -p {{crate}}

# Run only bug-regression tests
test-bugs:
    cargo test --workspace -- bug

# Check all crates and tests
check:
    cargo check --workspace --all-targets

# Run clippy lints
clippy:
    cargo clippy --workspace --all-targets

# Run Criterion microbenchmarks
bench:
    cargo bench --workspace

# Run a single fuzz target (e.g. `just fuzz fuzz_decode_frame 10`)
fuzz target="fuzz_decode_frame" secs="10":
    cargo +nightly fuzz run {{target}} -- -max_total_time={{secs}}

# Run all 7 fuzz targets sequentially
fuzz-all secs="5":
    for t in fuzz_decode_frame fuzz_fragment_assembler fuzz_client_feed_packet fuzz_schema_decode fuzz_signaling_json fuzz_nav_json fuzz_physics_json; do \
        echo "=== Fuzzing $t ({{secs}}s) ==="; \
        cargo +nightly fuzz run $t -- -max_total_time={{secs}}; \
    done

# Build debug binaries
build:
    cargo build --workspace

# Build release binaries (LTO + abort)
build-release:
    cargo build --workspace --release

# Run cyg-server (debug)
run *args:
    cargo run -p cyg-server -- {{args}}

# Run cyg-server (release)
run-release *args:
    cargo run -p cyg-server --release -- {{args}}

# Run cyg-loadtest with any short flags (e.g. `just lt -m bot -t all -c 200 -p 20 -d 5 -s`)
lt *args:
    cargo run -p cyg-loadtest --release -- {{args}}

# Run UDP loadtest (self-hosted, release, default 1 core)
loadtest clients="200" pps="20" duration="10" cores="1":
    systemd-run --user --scope -p CPUQuota=$(({{cores}} * 100))% cargo run -p cyg-loadtest --release -- --self-hosted --clients {{clients}} --pps {{pps}} --duration {{duration}}

# Run Bot loadtest (self-hosted, release, default 1 core)
loadtest-bot clients="200" pps="20" duration="10" cores="1":
    systemd-run --user --scope -p CPUQuota=$(({{cores}} * 100))% cargo run -p cyg-loadtest --release -- --mode bot --self-hosted --clients {{clients}} --pps {{pps}} --duration {{duration}}

# Profile CPU, memory & context-switches / idle time during a 1-core loadtest (builds first, times binary only)
profile-loadtest clients="200" pps="20" duration="5":
    cargo build -p cyg-loadtest --release
    /usr/bin/time -v systemd-run --user --scope -p CPUQuota=100% ./target/release/cyg-loadtest --mode bot --self-hosted --clients {{clients}} --pps {{pps}} --duration {{duration}}

# Run cyg-server with Tracy profiler enabled
run-tracy *args:
    cargo run -p cyg-server --release --features engine-server/tracy -- {{args}}
