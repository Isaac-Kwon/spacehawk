<p align="center">
  <img src="crates/hawk-gui/assets/spacehawk.svg" width="128" height="128" alt="spacehawk logo">
</p>

# spacehawk

spacehawk is a disk space analyzer for Windows, written in safe Rust. It scans drives or
folders, shows what uses the space, accounts for the space that a scan cannot explain, and
helps you clean up. The interface is in Korean and English.

## Download

Get the programs from [Releases](https://github.com/Isaac-Kwon/spacehawk/releases):

- `spacehawk-<version>-x64.zip`: both programs
- `spacehawk.exe`: the application
- `hawk.exe`: the command line tool
- `SHA256SUMS.txt`: checksums. `Get-FileHash <file>` in PowerShell shows the one of your copy.

There is no installer. The programs are not signed, so Windows SmartScreen may warn before the
first start.

### Requirements

- Windows 10 or 11, x64
- For `spacehawk.exe`, the Microsoft
  [Windows App Runtime](https://learn.microsoft.com/windows/apps/windows-app-sdk/downloads) 2.x
  (2.6.4 or later). If it is missing, a message offers the download. `hawk.exe` does not need it.

## What it does

- **Scan.** With administrator rights, spacehawk reads the file table (MFT) of a local NTFS
  drive, which is fast and gives exact sizes. Otherwise it walks the folders; those sizes are
  labelled as estimates. Skipped folders are listed.
- **Explore.** A folder tree, a treemap, file extensions and the largest files, with a filter
  by name, extension, size and date. The treemap can color files by type or by age.
  It starts with the top-level folders as named blocks: click a block to split it in place,
  click its title bar to merge it again, or switch to a view of all files at once.
- **Used space.** Compares the scan of a drive with the usage that Windows reports, and shows
  what remains unexplained.
- **Clean up.** Hints about data that often takes a lot of space, files and folders in which
  nothing was modified for a long time, and build output (such as Rust `target` and
  `node_modules` folders) grouped by project. These lists only inform.
- **Basket.** Collect items from the lists and delete them together. Nothing gets into the
  basket by itself.
- **Changes.** Save a snapshot of a scan and later see what has grown or shrunk since.
  Snapshots stay on your computer, in `%LOCALAPPDATA%\spacehawk\snapshots`.
- **Export** as CSV or JSON.

[docs/milestones.md](docs/milestones.md) lists what was checked and measured.

## Safety

- Scanning only reads. Nothing is ever deleted automatically.
- Deletion goes to the Recycle Bin by default and first shows the items, their count and their
  size. An item that cannot go there is refused, not deleted permanently. Permanent deletion is
  a separate command with its own confirmation.
- System items, drive roots and user profile folders cannot be deleted, nor can anything that
  has changed since the scan. Links are never followed.
- Online-only files are not downloaded; only their metadata is read.
- There is no `unsafe` code in this repository. The Rust standard library and Microsoft's
  crates contain `unsafe` internally.
- External crates are limited to an allowlist from
  [microsoft/windows-rs](https://github.com/microsoft/windows-rs); see
  [docs/dependencies.md](docs/dependencies.md). CI enforces both rules.

No WinDirStat or Space Investigator source code or icons are used.

## Command line

`hawk help` shows every command and option. The main ones:

| Command | Purpose |
|---|---|
| `hawk scan <PATH> [--files]` | The largest items directly in a folder, or the largest files |
| `hawk reconcile <DRIVE>` | Compare a scan with the used space that Windows reports |
| `hawk compare <DRIVE>` | Scan in both ways and explain the differences |
| `hawk export <PATH> --csv <file>` (or `--json <file>`) | Write the results to a file |
| `hawk hints <PATH>` | Data that is often worth cleaning up |
| `hawk old <PATH> [--days <N>]` | Files and folders not modified for N days (default 365) |
| `hawk builds <PATH>` | Build output by project |
| `hawk snapshot <PATH> --out <file>` | Save a scan |
| `hawk diff <OLD> <NEW>` | Compare two snapshots, or a snapshot with a folder as it is now |

`DRIVE` is written like `C:`. `export` and `snapshot` replace an existing file only with
`--force`. `hawk` never deletes your files.

## Known limits

- Without administrator rights, sizes are estimates: too high for files that Windows compresses
  transparently, hard links count more than once, and alternate data streams are missing.
- In the application data folders (`%LOCALAPPDATA%`, `%APPDATA%`) Windows deletes without using
  the Recycle Bin, so "Move to Recycle Bin" is refused there.
- Links, folders that contain links, online-only files and network locations cannot be deleted.
- The treemap zooms with double-click (in the view of all files) and buttons, not with the mouse
  wheel.
- Screen readers get no list structure from the lists.
- Between the last check of an item and its deletion a very short moment remains in which it
  could change.
- Not tested: removable drives without a Recycle Bin, and real OneDrive or Dropbox folders.

## Build

With `rustup` and the MSVC build tools installed (the Rust version is pinned in
`rust-toolchain.toml`):

```
cargo build --locked --release
```

This produces `target\release\spacehawk.exe` and `target\release\hawk.exe`.

## More

- [KICKOFF.md](KICKOFF.md): the project brief
- [CLAUDE.md](CLAUDE.md): rules and commands for development
- [docs/](docs/): results of the milestones, dependencies and the feasibility report
