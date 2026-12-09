# Rot agent rules

- Rust workspace plus `ci/rot-dev.py` (typed Python, `mypy --strict`). Build gate: `cargo clippy --workspace --all-targets -- -D warnings`.
- No comments and no tests anywhere. Testing happens at release, in VMs.
- Use one canonical implementation per concern: processes and OS calls through `rot-sys`; time through `rot_core::locale` (jiff); px rounding through `rot_base`; UI through `rot-ui`. `clippy.toml` enforces this.
- Take sizes and colours from theme tokens and `Metrics`. Never hard-code px or colours.
- No unwrap, expect, panic or indexing outside narrow, justified spots. Keep `unsafe` minimal.
- Refactor rather than patch. No stubs, no compatibility shims, no dead code.
- Never modify the host system. Runtime testing happens only in `ci/rot-dev.py vm`.
