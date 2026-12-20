# Documentation authority

The documentation lives in `docs/`.

# Development environment

Use the development shell defined in `flake.nix` for commands that require
developer tools. Do not rely on globally installed Rust tools or install a
separate toolchain.

Run commands from the repository root through `nix develop --command`, for example:

```sh
nix develop --command cargo check
nix develop --command cargo test
nix develop --command cargo fmt --check
nix develop --command cargo clippy --all-targets -- -D warnings
```

For multiple commands, use `nix develop --command bash -c 'command1 && command2'`.
For interactive work, enter `nix develop` and run developer commands inside that
shell. Basic file inspection and editing do not require the development shell.

The shell provides Cargo, rustc, rustfmt, Clippy, rust-analyzer, pkg-config, a C/C++
compiler, and Rust library sources. Add any additional development dependencies
to `flake.nix` so the environment remains reproducible. Keep `flake.lock` under
version control, and update inputs only when needed for the task.

# Interactive testing

When working on a feature or debugging UI behavior, test-drive the real
`chrominal` executable with `chrominal-harness interactive` (JSONL stdin/stdout
over a PTY with Kitty graphics emulation, screen inspection, screenshots, and
optional `--record` to save a replayable regression scenario). See
`docs/TESTING.md` for the authoritative reference, scenario format, and terminal
profiles.

# Review

Run `qlty` as part of the review step to check for code smells and complexity regressions:
- `qlty smells <path>`: check for smells in the specified path
- `qlty check`: run linters and analyzers
