# Contributing to All-in-One (`aio`)

Thank you for your interest in contributing to **All-in-One**!

## Prerequisites

- **Rust**: stable toolchain (Edition 2024, recommended Rust 1.85+).
- **Linux**:
  ```bash
  sudo apt-get install -y \
    pkg-config cmake build-essential \
    libdbus-1-dev libxkbcommon-dev libxkbcommon-x11-dev \
    libwayland-dev libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
    libfontconfig1-dev libfreetype6-dev libasound2-dev libvulkan-dev
  ```
- **macOS**: Xcode Command Line Tools (`xcode-select --install`).
- **Windows**: Visual Studio 2022 Build Tools (Desktop development with C++ / MSVC x64).

## Development Workflow

1. Fork the repository and create a short-lived branch from `main` (e.g. `feat/my-feature` or `fix/my-bug`).
2. Run locally:
   ```bash
   cargo run -p aio-app
   ```
3. Before opening a Pull Request, make sure all lints and tests pass with zero warnings:
   ```bash
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
4. Follow [Conventional Commits](https://www.conventionalcommits.org/) (`feat:`, `fix:`, `refactor:`, `perf:`, `docs:`, `chore:`).

## UI & Architecture Guidelines

- UI tokens and component primitives live in `crates/app/src/theme.rs` and `crates/app/src/ui.rs` (documented in [docs/UI-SYSTEM.md](docs/UI-SYSTEM.md)). Avoid scattering raw hex colors or ad-hoc style patches.
- Never commit secrets, personal paths, or real user data in code or test fixtures.
- Keep PRs focused and include unit tests for bug fixes and new core behavior.
