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

# Scaffold every `cyg new` template into a temp dir and `cyg build` it (NO_CLIENT=1 skips the client bundle)
check-templates:
    scripts/check-templates.sh

# Run clippy lints
clippy:
    cargo clippy --workspace --all-targets

# Run Criterion microbenchmarks
bench:
    cargo bench --workspace

# Run all 10 cyg-bench suites and print a clean CLI summary table
bench-table:
    #!/usr/bin/env python3
    import re, subprocess, sys
    p = subprocess.Popen(
        ["cargo", "bench", "-p", "cyg-bench", "--", "--warm-up-time", "0.5", "--measurement-time", "1"],
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True
    )
    rows, name = [], ""
    for line in p.stdout:
        s = line.strip()
        if "/" in s and "time:" not in s and not s.startswith(("Benchmarking", "Warning", "Found", "Gnuplot", "Analyzing", "change:", "thrpt:", "Running", "Finished", "Compiling", "[")):
            name = s
        if "time:" in s and "[" in s:
            m = re.search(r"time:\s+\[([^\]]+)\]", s)
            if m:
                parts = m.group(1).split()
                if len(parts) >= 6:
                    rows.append((name or s.split("time:")[0].strip(), f"{parts[0]} {parts[1]}", f"{parts[2]} {parts[3]}", f"{parts[4]} {parts[5]}"))
                    name = ""
    rc = p.wait()
    w = max([len(r[0]) for r in rows] + [24])
    sep = f"+-{'-'*w}-+-{'-'*14}-+-{'-'*14}-+-{'-'*14}-+"
    print(sep)
    print(f"| {'Benchmark':<{w}} | {'Min':>14} | {'Median':>14} | {'Max':>14} |")
    print(sep)
    for n, lo, med, hi in rows:
        print(f"| {n:<{w}} | {lo:>14} | {med:>14} | {hi:>14} |")
    print(sep)
    sys.exit(rc)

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
