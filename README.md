<p align="center">
  <img src="crates/hawk-gui/assets/spacehawk.svg" width="128" height="128" alt="spacehawk logo">
</p>

<h1 align="center">spacehawk</h1>

<p align="center">
  <b>See what fills your Windows drive, and clean it up safely.</b><br>
  A disk space analyzer in safe Rust, in Korean and English.
</p>

<p align="center">
  <a href="https://github.com/Isaac-Kwon/spacehawk/releases/latest"><img src="https://img.shields.io/github/v/release/Isaac-Kwon/spacehawk?label=release" alt="Latest release"></a>
  <a href="https://github.com/Isaac-Kwon/spacehawk/actions/workflows/ci.yml"><img src="https://github.com/Isaac-Kwon/spacehawk/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI status"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011%20x64-0078D4" alt="Windows 10 and 11, x64">
  <img src="https://img.shields.io/badge/unsafe-forbidden-success" alt="unsafe code is forbidden">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue" alt="License: Apache 2.0"></a>
</p>

<p align="center">
  <a href="#download">Download</a> ·
  <a href="#features">Features</a> ·
  <a href="#safety">Safety</a> ·
  <a href="#command-line">Command line</a> ·
  <a href="#ai-clients-mcp">AI clients</a> ·
  <a href="#known-limits">Known limits</a> ·
  <a href="#build">Build</a>
</p>

<p align="center">
  <img src="docs/images/folder-blocks.png" width="820" alt="A scan of drive C: with the folder tree, the file extensions and the treemap, in which the block of Program Files is split into its folders">
</p>

## Download

| File | Contents |
|---|---|
| [**spacehawk.exe**](https://github.com/Isaac-Kwon/spacehawk/releases/latest/download/spacehawk.exe) | The application |
| [**hawk.exe**](https://github.com/Isaac-Kwon/spacehawk/releases/latest/download/hawk.exe) | The command line tool |
| [SHA256SUMS.txt](https://github.com/Isaac-Kwon/spacehawk/releases/latest/download/SHA256SUMS.txt) | Checksums, to compare with `Get-FileHash <file>` in PowerShell |

A zip file with both programs and all earlier versions are under
[Releases](https://github.com/Isaac-Kwon/spacehawk/releases).

1. Download `spacehawk.exe`. There is no installer. You need Windows 10 or 11, x64.
2. Install the Microsoft
   [Windows App Runtime](https://learn.microsoft.com/windows/apps/windows-app-sdk/downloads) 2.x
   (2.6.4 or later). If it is missing, a message offers the download. `hawk.exe` does not need it.
3. Start the program. It is not signed, so Windows SmartScreen may warn before the first start.
4. For exact sizes and a much faster scan of an NTFS drive, right-click the program and choose
   "Run as administrator". It also works without.

## Features

| | |
|---|---|
| **Fast, exact scan** | With administrator rights, spacehawk reads the file table (MFT) of a local NTFS drive. Otherwise it walks the folders; those sizes are labelled as estimates. Skipped folders are listed. |
| **Treemap of folder blocks** | Starts with the top-level folders as named blocks. Click a block to split it in place, click its title bar to merge it again, or show all files at once. Colors show the file type or the age. |
| **Lists and filters** | Folder tree, file extensions and largest files, filtered by name, extension, size and date. |
| **Search** | Finds files and folders by name, with wildcards such as `*.iso`, and shows the number and total size of all matches. The list holds the 1000 largest. |
| **Kinds of files** | How much videos, pictures, documents, archives, programs and other kinds take. Selecting a kind highlights it in the treemap. |
| **Details** | Sizes, dates, attributes and, for a folder, its largest files. |
| **Used space explained** | Compares the scan of a drive with the usage that Windows reports, and shows what remains unexplained. |
| **Cleanup hints** | Explains data that often takes a lot of space, such as virtual disks, package caches, memory dumps and old Windows installations. |
| **Old files** | Files and folders in which nothing was modified for a long time. |
| **Build output by project** | Rust `target`, `node_modules`, .NET, CMake and Gradle builds, Python environments and caches. |
| **Empty folders** | Folders without a single file, after a complete scan. Places of Windows and programs are left out. |
| **Basket** | Collect items from the lists and delete them together. Nothing gets into the basket by itself. |
| **Snapshots** | Save a scan and later see what has grown or shrunk since. Snapshots stay on your computer, in `%LOCALAPPDATA%\spacehawk\snapshots`. |
| **Export** | CSV or JSON. |
| **For AI clients** | [`hawk mcp`](#ai-clients-mcp) lets Claude and other MCP clients look at your drives. They can only read. |

The hints and lists only inform; you decide what to delete.

### Screenshots

<table>
  <tr>
    <td width="50%"><img src="docs/images/all-files-dark.png" alt="Treemap of all files on drive C: in the dark theme"><br>All files at once, dark theme</td>
    <td width="50%"><img src="docs/images/age-colors-korean.png" alt="Treemap colored by the age of the files, with the interface in Korean"><br>Colors by age, Korean interface</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/images/search.png" alt="Search over all files and folders with the number and total size of the matches"><br>Search with the total of all matches</td>
    <td width="50%"><img src="docs/images/kinds.png" alt="Sizes by kind of file, with programs and libraries highlighted in the treemap"><br>Kinds of files, highlighted in the treemap</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/images/cleanup-hints.png" alt="Cleanup hints that explain installer leftovers and temporary files"><br>Cleanup hints with explanations</td>
    <td width="50%"><img src="docs/images/confirm-recycle.png" alt="Confirmation that shows the item, the number of files and their size before moving them to the Recycle Bin"><br>Confirmation before anything is deleted</td>
  </tr>
</table>

### Speed

Drive C: of a GitHub `windows-2025` runner, with about 1.24 million files, in several runs:

| Scan | Time |
|---|---|
| File table (MFT), with administrator rights | 3.6 to 19.7 s |
| Walking the folders | 232 to 309 s |

Your drive will differ. [docs/milestones.md](docs/milestones.md) lists everything that was
checked and measured.

### Keys

| Key | Action |
|---|---|
| Arrow keys, `Page Up`, `Page Down`, `Home`, `End` | Move in the lists; left and right close and open folders |
| `Enter` | Open or close a folder in the tree |
| `Backspace` | Zoom the treemap out, or select the parent folder |
| `Ctrl+F` | Search |
| `Alt+Enter` | Show the details |
| `F5` | Scan again |
| `Esc` | Clear the highlight of an extension |
| `Ctrl+C` | Copy the path |
| `Del` | Move to the Recycle Bin, after a confirmation. Permanent deletion has no key on purpose. |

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

`hawk` lists the commands, and `hawk help <command>` explains one with its options.

| Command | Purpose |
|---|---|
| `hawk scan <PATH> [--files]` | The largest items directly in a folder, or the largest files |
| `hawk tree <PATH> [--depth <N>]` | The folders as an indented tree, the largest first |
| `hawk find <PATH> <QUERY>` | The largest files and folders whose name or path matches |
| `hawk types <PATH>` | Sizes by kind of file, such as videos or documents |
| `hawk drives` | The drives with their capacity and free space |
| `hawk info <PATH>` | Details of one folder |
| `hawk hints <PATH>` | Data that is often worth cleaning up |
| `hawk old <PATH> [--days <N>]` | Files and folders not modified for N days (default 365) |
| `hawk builds <PATH>` | Build output by project |
| `hawk empty <PATH>` | Folders without any files |
| `hawk snapshot <PATH> --out <file>` | Save a scan |
| `hawk diff <OLD> <NEW>` | Compare two snapshots, or a snapshot with a folder as it is now |
| `hawk export <PATH> --csv <file>` (or `--json <file>`) | Write the results to a file |
| `hawk mcp [--allow <PATH>]` | Let an AI client look at your drives, see [below](#ai-clients-mcp) |
| `hawk reconcile <DRIVE>` | Compare a scan with the used space that Windows reports |
| `hawk compare <DRIVE>` | Scan in both ways and explain the differences |

`DRIVE` is written like `C:`. `export` and `snapshot` replace an existing file only with
`--force`. `hawk` never deletes your files.

The commands from `scan` to `empty`, and `diff`, print one JSON object with `--json`, with sizes
in bytes. In PowerShell:

```powershell
(hawk find C:\ *.iso --json | ConvertFrom-Json).entries | Select-Object path, allocated
```

To complete commands and options with the Tab key, add this line to your PowerShell profile
(`hawk help completions` explains it):

```powershell
hawk completions powershell | Out-String | Invoke-Expression
```

## AI clients (MCP)

`hawk mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server. With it you can
ask an AI client such as Claude "What fills my C drive?" or "What has grown since my last
snapshot?". The client starts `hawk.exe` itself; there is nothing to keep running.

**Claude Desktop**: open Settings, Developer, Edit Config, add this with the path of your
`hawk.exe`, and restart Claude:

```json
{
  "mcpServers": {
    "spacehawk": {
      "command": "C:\\Tools\\hawk.exe",
      "args": ["mcp"]
    }
  }
}
```

**Claude Code**: `claude mcp add --scope user spacehawk -- C:\Tools\hawk.exe mcp`

| Tools | Purpose |
|---|---|
| `list_drives`, `scan`, `scan_status`, `close_scan` | Drives, and scans that run in the background |
| `list_folder`, `largest_files`, `search`, `file_types` | Look around in a finished scan |
| `cleanup_hints`, `old_files`, `build_output`, `empty_folders` | What may be worth cleaning up, with explanations |
| `list_snapshots`, `compare_snapshot` | What has changed since a snapshot that you saved |

- **It only reads.** There is no tool that deletes, moves or writes. You delete things yourself.
- **Names leave your computer.** The names, sizes and dates that a tool returns go to the AI
  service of your client. File contents are never read. To limit scans to some folders, use
  `"args": ["mcp", "--allow", "D:\\Projects"]`; `--allow` can be repeated.
- Network folders and links are refused, and network drives unless you allow them.
- Exact sizes and fast scans of whole drives need administrator rights, which `hawk.exe` has only
  if the client runs with them. Without them, sizes are estimates, and scanning a drive takes
  minutes.

## Known limits

- Without administrator rights, sizes are estimates: too high for files that Windows compresses
  transparently, hard links count more than once, and alternate data streams are missing.
- In the application data folders (`%LOCALAPPDATA%`, `%APPDATA%`) Windows deletes without using
  the Recycle Bin, so "Move to Recycle Bin" is refused there.
- Links, folders that contain links, online-only files and network locations cannot be deleted.
- The treemap zooms with double-click (in the view of all files) and buttons, not with the mouse
  wheel.
- Kinds of files are told apart by extension only.
- The application shows dates in local time; exported files and `hawk` use UTC. A change of the time
  zone needs a restart.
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

### How it is put together

```mermaid
flowchart LR
  gui["hawk-gui<br>spacehawk.exe"] --> actions["hawk-actions<br>safe deletion"]
  gui --> scan["hawk-scan<br>MFT and folder scanners"]
  gui --> treemap["hawk-treemap<br>layout and rendering"]
  cli["hawk-cli<br>hawk.exe"] --> scan
  cli --> treemap
  cli --> mcp["hawk-mcp<br>MCP server"]
  mcp --> scan
  actions --> platform["hawk-platform<br>all calls to Windows"]
  scan --> platform
  actions --> model["hawk-model<br>tree, search, hints, snapshots"]
  scan --> model
  treemap --> model
```

The two programs also use `hawk-model` and `hawk-platform` directly.

## More

- [KICKOFF.md](KICKOFF.md): the project brief
- [CLAUDE.md](CLAUDE.md): rules and commands for development
- [docs/](docs/): results of the milestones, dependencies and the feasibility report

## License

Copyright 2026 Minjae Kwon. Licensed under the [Apache License, Version 2.0](LICENSE).
