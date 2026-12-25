<p align="center">
  <img src="crates/hawk-gui/assets/spacehawk.svg" width="128" height="128" alt="spacehawk logo">
</p>

# spacehawk

spacehawk is a disk space analyzer for Windows, written in safe Rust. It is meant to scan a
drive or folder, show what uses the space as a tree, a treemap and an extension list, account
for the space a scan cannot explain, and let you clean up.

## Status

**M0 is complete: skeleton and feasibility checks.** It cannot analyze a disk yet. See
[docs/feasibility.md](docs/feasibility.md) for what was checked and the results.

## Safety

- There is no `unsafe` code in this repository. The Rust standard library and Microsoft's
  crates contain `unsafe` internally.
- External crates are limited to an allowlist from
  [microsoft/windows-rs](https://github.com/microsoft/windows-rs); see
  [docs/dependencies.md](docs/dependencies.md). CI enforces both rules.
- By design, scanning is read-only and deletion goes to the Recycle Bin by default, with
  confirmation. The cleanup actions are not implemented yet.

No WinDirStat or Space Investigator source code or icons are used.

## Requirements

- Windows 10 or 11, x64
- Microsoft Windows App Runtime 2.x (2.6.4 or later) for the graphical application

## Build

With `rustup` and the MSVC build tools installed (the Rust version is pinned in
`rust-toolchain.toml`):

```
cargo build --locked --release
```

This produces `target\release\spacehawk.exe` (the application) and `target\release\hawk.exe`
(the command line tool).

## More

- [KICKOFF.md](KICKOFF.md): the project brief
- [CLAUDE.md](CLAUDE.md): rules and commands for development
- [docs/](docs/): dependencies and the feasibility report
