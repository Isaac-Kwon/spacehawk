# KICKOFF: `spacehawk`, a disk space analyzer in Rust

## 1. Goal

Build a new Windows program in safe Rust, on native Windows facilities, that does what WinAbility's **Space Investigator** (a modified WinDirStat) does. It scans a drive or folder, shows what is using the space as a tree, a treemap and an extension list, and lets the user clean up. Use no external libraries beyond the allowlist in section 4.

It must beat the original in two ways:

1. **Speed**: on NTFS, read the MFT directly so that a whole drive scans quickly.
2. **Unexplained space**: never hide the gap between the usage Windows reports and the scanned total. Break it down by cause.

- Reference environment: a 1.9 TB NTFS SSD that is 94% full, with WSL/Docker virtual disks, online-only Dropbox files, large games, and development folders full of small files.
- Target: Windows 10/11 x64. The deliverable is a single `spacehawk.exe`; it requires the Microsoft Windows App Runtime to be installed.

## 2. Hard rules

1. **Scanning is read-only.** Open volumes for reading only.
2. **Deletion goes to the Recycle Bin by default.** Before acting, show the items, their count and their allocated size, and ask for confirmation. If an item cannot go to the Recycle Bin, fail; never fall back silently to permanent deletion.
3. Permanent deletion has its own menu item and its own confirmation dialog.
4. The app cannot delete system items: `C:\Windows`, `Program Files`, `ProgramData`, drive roots, user profile roots, `pagefile.sys` and the like.
5. Immediately before deleting, check that the target is still the one that was scanned (size, creation time, modified time, attributes). If it differs, abort.
6. Never follow junctions or symbolic links when counting or deleting.
7. **Never read the contents of online-only files.** Reading them triggers a download. Use metadata only.
8. WinDirStat is GPL. Do not copy or port its source or icons. Implement the treemap yourself from published algorithms.
9. During development, test deletion only inside temporary folders created by the tests. Ask me to do any run that needs administrator rights or scans the real `\\.\C:`.
10. **Never add a dependency on your own**, including dev-dependencies. If you think one is needed, stop and ask for approval, stating the reason, the cost of writing it ourselves, and its full list of transitive dependencies.
11. **`unsafe` is banned in this repository, without exception.** That includes tests, build scripts and examples. If a feature is only possible with `unsafe`, drop or reduce it and tell me. Do not hide it in a workaround crate, a macro, C code or `include!`. Calling PowerShell or another program to do the same job also counts as a workaround. External programs may be launched only where sections 4 and 10 say so; `unsafe` has no exceptions at all.

## 3. Scope

### Required

| Feature | Done when |
|---|---|
| Target selection | One drive, several drives, or a specific folder |
| Folder tree | Sorted by allocated size. Percentage bar, size, allocated size, file count, modified date |
| Treemap | One rectangle per file. Colored by extension, zoom in and out, tooltips |
| Extension list | Size, percentage, count and color per extension. Selecting one highlights it in the treemap |
| Linked selection | Selection is synchronized across the tree, treemap, extension list and large-file list |
| Large-file list | Top N files. Filters for name, extension, size and date |
| Free space display | Free space and unexplained space can be toggled in the treemap |
| Cleanup actions | Show in Explorer, copy path, open terminal, Recycle Bin, permanent delete |
| Refresh | Everything, or only the selected folder |
| Progress | Partial results appear during the scan; cancel takes effect immediately |

### Additions

- **Space reconciliation**: used space = scanned files + NTFS metadata + access denied + shadow copies + other unidentified. Distinguish measured values from estimates.
- **Cleanup hints**: identify and group WSL/Docker `.vhdx` files, `node_modules`, Rust `target` folders, package caches, the Recycle Bin and installer leftovers. Explain only; never delete automatically. For `.vhdx` files, tell the user not to delete the file, but to clean up inside it and then compact it.
- **Export**: CSV and JSON.

### Out of scope

Registry cleaning, "one-click optimization", automatic deletion, duplicate finding, network features, telemetry.

## 4. Technology, the `unsafe` ban, and dependency policy

External code can become a vulnerability later, so write as much as possible ourselves. At the same time, our code contains no `unsafe`. Most Win32 functions in the `windows` crate are `unsafe fn`, so **do not call Win32 directly.** Use only the standard library, safe WinRT APIs, and crates in which Microsoft provides safe wrappers.

**Allowlist (all from `microsoft/windows-rs`)**

- `windows-reactor`: WinUI 3 interface
- `windows-canvas`: Direct2D drawing (`reactor` feature), plus `windows-text` if text is needed
- `windows`: WinRT modules only (`Storage` and the like). Never enable a `Win32_*` feature

As of December 2026 the version is 0.101.0. Pin all of them with `=` and upgrade them together. `windows-reactor` is still a preview and its API may change, so do not use it outside `hawk-gui`. Record transitive dependencies in `docs/dependencies.md`, separating build-time-only crates from those that end up in the executable. The target for all other crates is zero.

| Purpose | Safe approach |
|---|---|
| Windows, lists, menus, dialogs | `windows-reactor`. Use virtualized controls for lists, and flatten the tree to its expanded rows |
| Treemap | Render into our own pixel buffer, then show it through `create_bitmap` in `windows-canvas` |
| Reading a volume | Open `\\.\C:` with `std::fs::OpenOptions` and use `FileExt::seek_read`. Take the volume geometry from the boot sector |
| MFT parser | Written by us from published descriptions of NTFS structures. Do not port code from other implementations |
| Directory walking | `std::fs::read_dir` and `std::os::windows::fs::MetadataExt` |
| Recycle Bin, deletion | `DeleteAsync` on the WinRT `StorageFile`/`StorageFolder` |
| Capacity, allocated size of special files | WinRT properties `System.Capacity`, `System.FreeSpace`, `System.FileAllocationSize` |
| Show in Explorer, open terminal | Start the program by absolute path with `std::process::Command`. Never assemble shell strings |
| Shadow copy usage | Output of `System32\vssadmin.exe`. It varies by language, so if parsing fails, leave the value as "unidentified" |
| Parallelism, errors, logging, CSV/JSON, settings | Written by us on the standard library. In CSV, escape cells that could be read as formulas |

**Enforcement**

- Set `[workspace.lints.rust] unsafe_code = "forbid"` in the workspace `Cargo.toml` and have every crate inherit it. Also put `#![forbid(unsafe_code)]` at each crate root.
- CI fails on any crate that does not inherit the lint, any use of `unsafe` in the repository, any crate outside the recorded list, or any `Win32_*` feature.
- The standard library and Microsoft's crates contain `unsafe` internally. That cannot be avoided, so state it plainly in the documentation.

**Other safety rules**

- Access bytes only through bounds-checked read functions, and use `checked_*` arithmetic for sizes and offsets. Never let a value read from disk drive an unbounded allocation.
- Do not implement cryptography, compression or network protocols.
- Restrict DLL search to System32 with the linker option `/DEPENDENTLOADFLAG:0x800`. If that breaks loading of the Windows App Runtime, remove it and tell me.
- Commit `Cargo.lock` and build with `--locked`.

## 5. Architecture

```
crates/
  hawk-model/   file tree, aggregation, filters, extension stats (platform-independent)
  hawk-scan/    Scanner trait, MFT scanner, directory-walking scanner
  hawk-treemap/ layout computation only (GUI-independent)
  hawk-actions/ Recycle Bin, deletion, Explorer integration, safety checks
  hawk-cli/     scanning, export, benchmarking
  hawk-platform/ volume reads, WinRT calls, launching external programs
  hawk-gui/     windows, lists, treemap view
```

- **Two scanners**: use the MFT scanner when running as administrator on local NTFS. Use the parallel directory walker for everything else (standard rights, FAT/exFAT, network drives, a specific folder). Both produce the same model.
- **Store the tree in an arena.** Use `Vec<Node>` with `u32` indices, and do not store a full path per node. Keep names in one shared buffer. Preserve names that are not valid UTF-16.
- `unsafe` is forbidden in every crate. Keep platform calls in `hawk-platform` so that the rest stays platform-independent.
- Never do I/O, aggregation or full sorts on the GUI thread.
- Use a squarified or cushion treemap. Cache the layout and recompute it only when the size or data changes. Merge items smaller than one pixel. Do not redraw everything every frame; render once to a bitmap, then overlay only the selection and highlights.

## 6. Size accounting pitfalls

Show **allocated size** by default, with logical size alongside it.

- **Online-only files** (Dropbox, OneDrive): the logical size can be tens of GB while the local allocation is 0. Count the allocated size and mark these files with an icon.
- **Sparse and compressed files**: logical and allocated sizes differ. `.vhdx` files can be sparse.
- **Hard links**: identify them by file ID and count them once. WinSxS inflates totals badly otherwise.
- **Alternate data streams** and directory indexes: include them in the allocated size.
- **Small files**: resident data stored inside the MFT uses no clusters of its own.
- **Extension records**: with an `$ATTRIBUTE_LIST`, the size information may be in another record.
- **Volume reads**: align offsets and lengths to the sector size. Do not hard-code 512.
- **MFT parsing**: apply fixups, follow fragmentation of `$MFT` itself, and check the sequence number in parent references. Collect entries with a missing or cyclic parent under "Orphaned items".
- **Access denied**: the directory walker reports how many folders it skipped and lists them. Never treat them silently as 0.
- **Long paths**: support paths over 260 characters.
- **Units**: do not mix GB and GiB. Compute in multiples of 1024 to match Explorer, and label units clearly.

**Limits of the directory walker.** The stable standard library does not expose allocated size, file ID or link count. So round regular files up to whole clusters as an estimate, detect online-only files by their attributes and count them as 0, and query `System.FileAllocationSize` only for sparse and compressed files. Hard-link duplicates cannot be removed. Label the results "estimated" and explain that the MFT scan gives exact values.

A panic or an infinite loop on corrupt MFT data is a bug.

## 7. Privileges

- Start with standard rights. Do not force elevation through the manifest.
- When the user picks a drive scan, explain that it is faster and exact with administrator rights, and show how to close the app and use right-click, "Run as administrator". Self-elevation would need `unsafe`, so leave it out. If the user declines, continue with the directory walker.

## 8. Interface

- Top left: folder tree. Top right: tabs for the extension list and large files. Bottom: treemap. Panel borders can be dragged.
- Top bar: target, scan/cancel, filter. Bottom bar: selected path, allocated size, reconciliation summary.
- `F5` refresh, `Ctrl+C` copy path, `Del` Recycle Bin, `Backspace` go up.
- Never convey meaning by color alone. Support light and dark themes.
- Korean and English. Use the system UI font.
- Support Per-Monitor V2 DPI. The lists are standard controls, so keyboard and screen reader use must work, and everything the treemap shows must also be reachable from the lists.

## 9. Performance targets

I will measure these myself on the C drive of the reference PC. They are targets; if one is missed, report the measured value and the bottleneck.

| Item | Target |
|---|---|
| MFT scan, 2 million files | within 15 seconds |
| Memory, 2 million files | within 500 MB |
| Tree and treemap interaction after the scan | 60 fps |
| Response to cancel | within 0.5 seconds |

## 10. Testing

- Directory walker: in a temporary folder, create regular, hard-linked, symlinked, ADS, long-path and Korean-named files, and compare against expected values. For junctions and sparse files, tests alone may use `mklink /J` and `fsutil`.
- MFT scanner: test on images built in WSL without root, using `mkntfs -F` and `ntfscp`, and check against `ntfsls` and `ntfsinfo` output. Create corruption cases by modifying bytes.
- Run both scanners on the same target, compare the results and explain any difference.
- For randomized tests, write a small seeded random number generator in the test code. Print the seed on failure.
- MFT parser: feed it large numbers of random bytes and mutated valid records, and check for panics, infinite loops and excessive allocation.
- Model invariants: parent size = sum of children + its own share. Treemap rectangles do not overlap, and their area is proportional to size.
- Recycle Bin: verify that `DeleteAsync` really moves items there, and that it does not turn into permanent deletion where there is no Recycle Bin, such as on removable drives. Disable deletion wherever this cannot be guaranteed.
- Deletion: test separately that protected paths are refused, that files beyond a junction survive, and that files changed since the scan are refused.
- Every milestone passes `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test`.

## 11. Milestones

| | Content | Done when |
|---|---|---|
| M0 | Skeleton and a feasibility check without `unsafe` | `docs/dependencies.md`, CI with the enforcement checks, results of the checks below |
| M1 | Model and directory walker | The CLI prints a folder's largest items with correct allocated sizes |
| M2 | Basic GUI | Tree, extension list, large files, progress and cancel |
| M3 | Treemap | Linked selection, zoom, performance checked on 2 million synthetic files |
| M4 | MFT scanner and reconciliation | Image tests pass, then I verify it on the C drive |
| M5 | Cleanup actions | Every deletion test in section 10 passes |
| M6 | Finishing | Cleanup hints, export, Korean/English, single exe |

**M0 feasibility check.** Confirm each point with a small example. If one fails, do not solve it with `unsafe`; report the alternatives and what we would lose.

1. A virtualized list of 1 million rows in a `windows-reactor` window
2. A 4K bitmap shown through `windows-canvas`, with mouse coordinates received
3. The volume boot sector read with `seek_read` (ask me to do the administrator run)
4. A temporary file sent to the Recycle Bin with `DeleteAsync` (once with standard rights, once as administrator)
5. The allocated size of a sparse file read through `System.FileAllocationSize`

Stop after each milestone and report what works, how you checked it with the actual output, what problems remain, and the next step. If something was not tested, say so.

## 12. First session

1. Read this document and ask at most 5 questions about contradictions or decisions you need from me. If there are none, proceed.
2. Check the toolchain (`rustc`, the MSVC target, the `ntfs-3g` tools in WSL). Ask before installing anything.
3. Create a `CLAUDE.md` that summarizes the key points of sections 2, 4, 5, 6 and 10.
4. Complete M0 only, then stop.
