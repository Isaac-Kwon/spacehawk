# CLAUDE.md

Standing instructions for coding sessions on spacehawk, a Windows disk space analyzer in safe
Rust. `KICKOFF.md` is the full brief; read it before non-trivial work. If this file and
KICKOFF.md disagree, KICKOFF.md wins.

Milestone status: M0 is complete (`docs/feasibility.md`). **M1 to M9 are implemented** (M7 cleanup
basket and more hints, M8 old files and build output, M9 snapshots; the owner ordered M7 to M9 on
2026-12-25); what was checked, and what was not, is in `docs/milestones.md`. Open: the owner's checks on the reference
PC (KICKOFF section 9 and M4), and the limits listed there.

Decisions taken for the owner (told to the owner, not objected to; the owner may change them):

- M2 lists: `ItemsRepeater` with our own selection and keyboard navigation.
- M8: a folder counts as build output only with evidence and, in doubt, not at all, because the
  user may delete what the list shows.
- M9: only the user saves snapshots, in `%LOCALAPPDATA%\spacehawk\snapshots`, and the program
  never deletes them. Files under 1 MiB are summed for each folder.
- 0.1.2 (search, kinds, empty folders, local time, details): the interface shows local time;
  exports, snapshots and `hawk` keep UTC. Empty folders are listed only where nothing is uncertain.
- M5 deletion in the application data folders: "Move to Recycle Bin" is refused there; a
  folder is tested with a file of our own before deleting; every deletion is verified.

## Working agreements (from the owner)

- Exception, 2026-12-25: inside a cloud container, `cargo check`, `clippy` and `test` are
  allowed. The next rule is about the owner's machine.
- **Build and test on GitHub Actions, not on the development machine.** Do not run
  `cargo build`, `check`, `clippy`, `test`, `run`, `doc` or `bench` locally, and do not run
  project binaries. Locally allowed: `cargo fmt`, `cargo tree`, `cargo metadata`,
  `cargo generate-lockfile`, and reading sources.
- Iterate by pushing and reading CI: `gh run list`, `gh run view <id> --log-failed`,
  `gh run download <id>`.
- Because nothing is compiled locally, open the crate source and confirm every external
  signature, module path, trait bound and feature gate before using it.
- Commit and push without asking first, with the owner as the author (owner, 2026-12-25).
- **Commit in detail** (what and why) and **push frequently** to
  `github.com/Isaac-Kwon/spacehawk`, branch `main`.
- **Releases** (owner, 2026-12-25): when the product is in a reasonable state and CI is green,
  raise `version` in the root `Cargo.toml` (and `Cargo.lock`) by 0.0.1, update
  `ci/release-notes.md`, and start `.github/workflows/release.yml` on `main` with that version.
- **Never add a dependency and never install anything without asking first.**
- **Ask the owner** for any run that needs administrator rights or reads the real `C:`
  volume on their machine.
- **Do not stop between milestones.** On 2026-12-25 the owner replaced KICKOFF's "stop after
  each milestone" with: go on to the end, as fast and as parallel as possible. After each
  milestone report briefly (what works; how it was checked, with actual output; which
  problems remain; what was not tested) and continue. Run independent work in parallel
  agents. This file wins over KICKOFF.md on this one point.

## Hard rules (KICKOFF section 2)

1. Scanning is read-only. Open volumes for reading only.
2. Delete to the Recycle Bin by default. First show the items, their count and allocated
   size, and ask for confirmation. If an item cannot go to the Recycle Bin, fail. Never fall
   back to permanent deletion.
3. Permanent deletion has its own menu item and its own confirmation dialog.
4. Never delete system items: `C:\Windows`, `Program Files`, `ProgramData`, drive roots,
   user profile roots, `pagefile.sys` and the like.
5. Just before deleting, check that the target still matches the scan (size, creation time,
   modified time, attributes). If not, abort.
6. Never follow junctions or symbolic links when counting or deleting.
7. Never read the contents of online-only files (it triggers a download). Metadata only.
8. WinDirStat is GPL. Do not copy or port its source or icons, or code from other NTFS
   implementations. Write the treemap from published algorithms.
9. Tests delete only inside temporary folders they created.

## No unsafe, no extra dependencies (KICKOFF sections 2 and 4)

- `unsafe` is banned without exception: code, tests, build scripts, examples, macros. Every
  crate root (`src/lib.rs`, `src/main.rs`, `build.rs`, each `examples/*.rs` and `tests/*.rs`)
  starts with `#![forbid(unsafe_code)]`; every crate has `[lints] workspace = true`.
- No workarounds: no `unsafe` hidden in another crate, a macro, C code or `include!`, and no
  calling PowerShell or another program to do what would need `unsafe`. If something is only
  possible with `unsafe`, drop or reduce the feature and tell the owner.
- Do not call Win32 directly. Use the standard library, safe WinRT APIs and Microsoft's safe
  wrappers.
- Allowlist: `windows-reactor`, `windows-canvas` (`reactor` feature), `windows-text`,
  `windows` (WinRT only; never `Win32_*` or `Wdk_*`). All `=0.101.0`, upgraded together.
  Record every change in `docs/dependencies.md`.
- Do not implement cryptography, compression or network protocols.

## Safe approaches to use (KICKOFF section 4)

- Windows, lists, menus, dialogs: `windows-reactor`, virtualized lists, tree flattened to its
  expanded rows.
- Treemap: render into our own pixel buffer, show it with `create_bitmap`.
- Volume reads: `std::fs::OpenOptions` on `\\.\C:` plus `FileExt::seek_read`; geometry from
  the boot sector. The MFT parser is ours.
- Directory walking: `std::fs::read_dir` and `std::os::windows::fs::MetadataExt`.
- `fsutil` (in `hawk-platform`) is for tests and feasibility checks only, never for features.
- Recycle Bin and deletion: WinRT `StorageFile`/`StorageFolder` `DeleteAsync`. It is not
  enough by itself: see "M0 findings" below.
- Capacity and allocated size of special files: WinRT properties `System.Capacity`,
  `System.FreeSpace`, `System.FileAllocationSize`.
- External programs: by absolute path with `std::process::Command`, only where KICKOFF
  allows it (Explorer, terminal, `System32\vssadmin.exe`). Never assemble shell strings. If
  `vssadmin` output cannot be parsed, report "unidentified".
- Parallelism, errors, logging, CSV/JSON, settings: our own, on the standard library. Escape
  CSV cells that could be read as formulas.

## Robustness

- Read bytes only through bounds-checked accessors. Use `checked_*` arithmetic for every size
  and offset from disk or a file. Never let such a value drive an unbounded allocation.
- Never panic or loop forever on malformed input: no indexing, `unwrap` or `expect` on
  data-dependent values outside tests.
- `/DEPENDENTLOADFLAG:0x800` restricts DLL search to System32. If it breaks loading of the
  Windows App Runtime, remove it and tell the owner.

## Architecture (KICKOFF section 5)

- Store the tree in an arena (`Vec<Node>`, `u32` indices), names in one shared buffer, no full
  path per node. Preserve names that are not valid UTF-16.
- MFT scanner when elevated on local NTFS; parallel directory walker otherwise. Both produce
  the same model.
- Never do I/O, aggregation or full sorts on the GUI thread.
- Squarified or cushion treemap; cache the layout; merge items under one pixel; render once
  to a bitmap and overlay only selection and highlights.

## Size accounting (KICKOFF section 6)

- Show allocated size by default, logical size alongside. Units are multiples of 1024,
  labelled clearly; never mix GB and GiB.
- Online-only files count their local allocation (often 0) and get an icon.
- Count hard links once (by file ID). Include alternate data streams and directory indexes.
  Resident files use no clusters of their own. Follow `$ATTRIBUTE_LIST` extension records.
- Align volume reads to the sector size; do not hard-code 512.
- MFT: apply fixups, follow `$MFT` fragmentation, check parent sequence numbers, collect
  missing or cyclic parents under "Orphaned items".
- Report and list folders skipped for access denied; never count them silently as 0.
- Support paths over 260 characters.
- Directory walker sizes are estimates (cluster round-up; online-only as 0;
  `System.FileAllocationSize` only for sparse and compressed files; hard links not
  deduplicated). Label them "estimated".

## Testing (KICKOFF section 10)

- Walker: regular, hard-linked, symlinked, ADS, long-path and Korean-named files in a temp
  folder. Only tests may use `mklink /J` and `fsutil`.
- MFT: images built in WSL without root (`mkntfs -F`, `ntfscp`), checked against `ntfsls` and
  `ntfsinfo`; corruption by modifying bytes; fuzz with random and mutated records.
- Compare both scanners on one target and explain differences.
- Randomized tests use our own seeded generator and print the seed on failure.
- Invariants: parent = children + own share; treemap rectangles do not overlap and area is
  proportional to size.
- Deletion: protected paths refused, files beyond a junction survive, changed files refused.
  Verify `DeleteAsync` never becomes permanent deletion (removable drives); disable deletion
  where that cannot be guaranteed.

## Commands

CI runs these. Per the working agreements, only `cargo fmt` is run locally. The harness moves
the mouse cursor, injects mouse input, takes screenshots and reads the given drive, so ask
before running it on the owner's machine.

```
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo run --locked -p xtask -- enforce
cargo run --locked -p xtask -- pe-info --expect-load-flags 0x800 --system-imports-only <exe>...
hawk help [<command>]
hawk completions powershell
hawk scan <PATH> [--mft|--walk]
hawk tree <PATH> [--depth N] [--top N] [--min SIZE] [--files]
hawk find <PATH> <QUERY> [--files|--folders] [--top N]
hawk drives
hawk mcp [--allow <PATH>]...
hawk types|info|hints|empty <PATH>
hawk compare <DRIVE>
hawk old <PATH> [--days N] [--top N]
hawk builds <PATH> [--top N]
hawk snapshot <PATH> --out <file> [--force]
hawk diff <OLD> <NEW> [--depth N] [--top N]
hawk export <PATH> --csv|--json <file> [--folders-only] [--force]
hawk reconcile <DRIVE> [--report <path>]
spacehawk --smoke <DIR> --report <path> [--auto-exit-ms N]
ci/run-gui.ps1
ci/check-cli.ps1 [-BinDir target\release]
ci/check-mcp.ps1 [-BinDir target\release]
hawk feasibility boot-sector <DRIVE> [--report <path>]
hawk feasibility volume-props <DRIVE> [--report <path>]
hawk feasibility recycle [--dir <dir>] [--report <path>]
hawk feasibility alloc-size [--dir <dir>] [--report <path>]
ci/run-feasibility.ps1 [-BinDir target\release] [-OutDir feasibility-out] [-Drive C:]
```

`scan`, `tree`, `find`, `types`, `drives`, `info`, `hints`, `old`, `builds`, `empty` and `diff`
also take `--json` (`json_out.rs`). A new `hawk` command needs a row in the table of
`crates/hawk-cli/src/help.rs`; help and completion are made from it.

Feasibility programs print `key: value` lines ending in `RESULT: PASS|FAIL|SKIP` and exit
with 0 (PASS), 1 (FAIL), 2 (usage) or 3 (SKIP). The harness adds the status HAZARD for a
Recycle Bin probe that found a permanent deletion; it is reported and does not fail the job.

## Repository map

| Path | Contents | Limits |
|---|---|---|
| `crates/hawk-model` | Tree arena, aggregation, filters, extension statistics, hints, old files, build output, search, kinds of files, empty folders, details, time zones, snapshots and their comparison | Platform-independent; no platform calls |
| `crates/hawk-scan` | `Scanner` trait, MFT scanner, directory walker | Platform calls go through `hawk-platform`; read-only |
| `crates/hawk-treemap` | Treemap layout | GUI-independent, computation only |
| `crates/hawk-actions` | Recycle Bin, deletion, Explorer integration, safety checks | No `windows` crate and no `Command`; goes through `hawk-platform` |
| `crates/hawk-platform` | Volume reads, WinRT calls, launching programs, the files of the application (`app_files`) | The only crate that may use `windows`, open volumes or (besides `xtask`) use `std::process::Command` |
| `crates/hawk-cli` | `hawk`: scanning, export, benchmarking, feasibility | No UI crates |
| `crates/hawk-mcp` | The MCP server behind `hawk mcp`: JSON parser, protocol, access rules, background scans, tools | Read-only: no tool may delete, move, write or save a snapshot. Never print to standard output. Names from the disk go through `output::clean` |
| `crates/hawk-gui` | `spacehawk`: windows, lists, treemap view; GUI examples | The only crate that may use the preview UI crates |
| `crates/hawk-gui/assets` | Our own logo: `spacehawk.svg` (title bar, README) and `spacehawk.ico`, rendered from it in 8 sizes; `build.rs` puts the `.ico` into `spacehawk.exe` | Change both files together |
| `xtask` | `enforce` and `pe-info` | Standard library only; may use `Command` |
| `ci/` | Scripts used by CI, including the feasibility harness | |
| `docs/` | `dependencies.md` (enforced by CI), `feasibility.md` (M0 report), `milestones.md` (results and limits of M1 to M9), `feasibility-results/` (reports and screenshots of the CI run it cites), `images/` (README screenshots, cut from the `gui-results` artifact of CI run 51830045970) | |
| `.github/workflows/ci.yml` | Jobs `enforce`, `lint-test`, `portable`, `feasibility`, `m1`, `gui` | |
| `.github/workflows/release.yml` | Builds, tests and publishes a release | Started by hand on `main`, or by a tag `v*` |

## Facts to remember

- Rust 1.100.1 (`rust-toolchain.toml`), edition 2024, resolver 3. The UI crates need 1.95+.
- `.cargo/config.toml` links the C runtime statically for `x86_64-pc-windows-msvc`. Setting
  `RUSTFLAGS` would override it.
- `windows-reactor` is framework-dependent: it needs the Windows App Runtime 2.x (2.6.4 or
  later) and shows a message box offering the download when it is missing.
- The CI `portable` job builds and tests every crate except `hawk-gui` on Linux, so keep
  Windows-only code behind `cfg(windows)` without leaving unused items on Linux.
- A CI run takes about 2.5 minutes with a warm cache. A new push cancels the run in progress.
- GitHub's `windows-2025` runners have an interactive desktop and an elevated account: GUI
  programs open windows there, and `\\.\C:` can be read. The harness injects mouse input with
  the WinRT `InputInjector`; setting the cursor position alone raises no pointer events.
- Cargo warns about unused dependencies in `hawk-actions`, `hawk-scan` and `hawk-gui`. These
  are the planned crate edges of the skeleton; the warnings go away as the milestones use
  them.

## M0 findings (details in `docs/feasibility.md`)

- **`DeleteAsync(StorageDeleteOption::Default)` deletes permanently, without any error, for
  files below `%LOCALAPPDATA%` (including `Temp`) and `%APPDATA%`.** In ordinary folders and
  on other volumes it recycles, with standard and with administrator rights. Never assume a
  file was recycled: look for its record with `hawk_platform::recycle_bin`. How M5 handles
  the application data folders is an open decision of the owner.
- Tests that expect a file in the Recycle Bin must not create it in the temporary folder.
- Only `ItemsRepeater` has a virtual data source in `windows-reactor` 0.101.0, and it has no
  selection, keyboard navigation or list semantics. `ListView`, `ListBox`, `GridView` and
  `TreeView` take the whole list. Which one M2 uses is an open decision of the owner.
- The virtual source calls the key function for every index at mount and whenever the length
  or revision changes, and compares all keys on each render of the owning component.
  Scrolling by program needs `ScrollView`, not `ScrollViewer`.
- `windows-canvas`: `create_bitmap` takes premultiplied BGRA; `draw_bitmap` interpolates
  linearly, so render at canvas size times scale; `device_changed` is also true after a
  resize; the default error handler panics, so set one.
- `System.FileAllocationSize` costs 2 to 36 ms per file. `System.Capacity` equals the cluster
  count times the cluster size, which is up to one cluster less than the sector count times
  the sector size.
- `/DEPENDENTLOADFLAG:0x800` and the static C runtime do not stop the Windows App Runtime
  from loading.
- `windows` 0.101.0 gates `StorageFolder` behind the feature `Storage_Search` and
  `StorageFile` behind `Storage_Streams`.
