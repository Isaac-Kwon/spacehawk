# Results of M1 to M9

Measured on GitHub's `windows-2025` runner (elevated, C: with 149.8 GiB and about 1.24 million
files) in the CI run of commit `37b0415`, unless another source is named. Nothing here was
measured on the reference PC. The first run with every job green is the one of commit `d0b0cf6`.
GitHub lists these runs under the hashes from before the author names were corrected: `08840dd`,
`8afccf5` and `8305102`.

| Milestone | What was checked | Result |
|---|---|---|
| M1 walker | `check-sizes` on the fixture | 10 of 10 files exact |
| M1 walker | `scan C:\` | 232 to 309 s in four runs, 18 folders skipped |
| M2 GUI | smoke test on a fixture, `C:\Program Files` and `C:\` | PASS |
| M3 treemap | 2 million synthetic files at 3840x2160 (run of `2786d0e`) | layout 0.47 s, render 0.29 s, both on a worker thread; hit test and selection 3.6 us at the 99th percentile |
| M4 MFT | scan of C: | 3.6 to 9 s; no bad records, no orphans |
| M4 MFT | real images made by `mkntfs`, on Linux | PASS |
| M4 both scanners | `compare C:` | every byte of the difference has a known cause |
| M4 reconciliation | `reconcile C:` (run of `2786d0e`) | 17.1 MiB of 122.8 GiB unexplained |
| M5 deletion | 8 tests on real NTFS | PASS |
| M6 | hints, export, Korean and English | unit tests and smoke test PASS |

## M7 to M9

M7 is the cleanup basket and six more hints, M8 the lists of old files and of build output, M9
the snapshots and their comparison. The treemap can also colour files by age.

| Part | What was checked | Result |
|---|---|---|
| Old files | compared with a naive implementation on 600 random trees | equal |
| Build output | every kind, look-alikes, 300 random trees compared with a direct walk | PASS |
| Snapshot file | round trips, every truncation and changed bit, 40,000 random inputs; 2.75 million mutated files in a separate one-minute run | no panic, no unbounded memory |
| Comparison | 400 random edits compared with a naive model | equal |
| Commands | `old`, `builds`, `snapshot` and `diff` on a real folder, on Linux | sizes as expected |
| Interface | the test mode opens every new view in both languages, also with a real snapshot | PASS (run of `6033444`): fixture, Program Files, C: |

Times for 2 million synthetic files (2.2 million entries, release build, Linux container, one
run): old files 0.10 s, build output 0.68 s, snapshot 1.27 s, writing it 0.09 s (34.8 MB),
reading it 0.60 s, comparing 0.77 s. All of this runs on worker threads.

Limits:

- In a narrow window the last tab is reached by scrolling the row of tabs.
- A modification date is not a date of last use, and installers often keep old dates.
- Build output is reported only with evidence. Some is missed on purpose: CMake builds outside of
  the folder of their project, .NET output below `bin\x64`, environments with other files in them.
- Files under 1 MiB are summed for each folder in a snapshot. A renamed or moved folder appears
  as gone and as new. The time of a snapshot is that of saving, not of the scan.
- The folders of the hints (browser caches, dumps, phone backups) come from documentation, not
  from a PC that has them.

## Folder blocks

The treemap starts with the folders of the first level as named blocks. A click splits a block in
its place, a click on its title bar merges it, and a button shows all files at once as before.

| Part | What was checked | Result |
|---|---|---|
| Layout | random trees with random open folders: nesting, no overlap, other blocks stay in place | PASS |
| Interface | the test mode splits and merges blocks in both languages; on CI injected mouse clicks do so too | PASS (CI run 51786838264): fixture, Program Files, C: |

Limits: `windows-reactor` offers only a key event that comes before the buttons above the map, so
the keyboard splits blocks through the context menu. The title bars and frames take space, so in
this view areas are proportional to sizes only among the items of one folder.

## Search, kinds, empty folders, local time, details

Added in 0.1.2.

| Part | What was checked | Result |
|---|---|---|
| Search | wildcards and totals compared with a naive implementation on random trees; 2.2 million synthetic entries (release build, Linux container) in 0.8 to 1.3 s | PASS |
| Kinds of files | each extension belongs to one kind; the sum over kinds equals the sum over extensions | PASS |
| Empty folders | compared with a naive implementation on random trees; one test for each rule; incomplete folders of both scanners | PASS |
| Local time | made-up zones with and without daylight saving time; on CI the real API of Windows, set to Korean time | PASS |
| Details | compared with a naive implementation on random trees | PASS |
| Interface | the test mode opens every new view in both languages | PASS (CI run 51830045970): fixture, Program Files, C: |

Limits:

- A search word with a wildcard must match the whole name, so `*.*` finds only names with a dot.
  The list shows the 1000 largest matches; count and total cover all of them.
- Files are sorted into kinds by extension only. `.ts` counts as source code; `.bin`, `.dat` and
  `.raw` as other.
- Empty folders are listed only after a complete scan, and not below places of Windows or programs
  or in folders that were read incompletely. A damaged MFT record hides the list for the whole
  drive. Alternate data streams of a folder go unnoticed. Empty folders of programs installed
  elsewhere are listed.
- A change of the time zone needs a restart. Before 1980 and after 2040 the offset is constant.
- If a deletion is requested and the details are opened before its confirmation appears, the
  deletion is dropped and must be requested again.

## Command line: JSON, tree, drives, help, completion

Added in 0.1.3.

| Part | What was checked | Result |
|---|---|---|
| `--json` | every command in Windows PowerShell 5.1 and PowerShell 7 through `ConvertFrom-Json`, with a Korean file name and the code page left as it is; failures are JSON too | PASS |
| `hawk tree` | shown and hidden parts add up to each folder (unit test, and on CI at the top level) | PASS |
| `hawk drives` | the system drive of the runner | PASS |
| Help | the parser accepts every command and option of the table; numbers in the help text are written by hand | PASS |
| Completion | `TabExpansion2` in both versions of PowerShell | PASS |

`ci/check-cli.ps1` holds the checks. Limits:

- The output is written when the scan is complete, and `scan --json` cannot be combined with
  `--report`.
- Windows PowerShell 5.1 completes an option only after its first letter, as in `--j`; after the
  hyphens alone it does not ask the script.
- `files` and `folders` of `scan` leave out links; those of an entry count them.

## MCP server

Added in 0.1.4: `hawk mcp`, for AI clients. Protocol versions 2024-11-05 to 2026-07-28.

| Part | What was checked | Result |
|---|---|---|
| Protocol | both generations of the protocol, cancelling, progress, damaged input; answers compared with the published JSON schemas; the official Python client 2.4.1 (Linux) | PASS |
| Access | Windows path rules as text on every system: network and device paths, streams, device names, `--allow`; links on disk | PASS |
| Tools | against made-up trees; 2 million synthetic files: at most 1.7 s for a tool (release build, Linux container) | PASS |
| On Windows | `ci/check-mcp.ps1` talks to `hawk.exe`, with a network drive | see CI |

Limits:

- At most 2 scans run and 4 results stay in memory, together about 1 GiB; the oldest is dropped.
- A comparison shows one folder level for each call.
- With `--allow`, letters outside ASCII must be written as in the allowed folder, and short names
  such as `PROGRA~1` are refused.
- A folder that is replaced by a link between the check and the scan goes unnoticed.
- Not tested: the desktop clients of AI services on a real PC.

## Known limits

- **The walker overestimates files that Windows compresses transparently** (Compact OS). They
  look like ordinary files in a directory listing. On `C:\Windows\System32` the estimate for a
  sample was 48 to 91 % too high. The MFT scan is exact.
- The walker cannot see alternate data streams.
- `vssadmin` returned exit code 1 on the runner, so shadow copies were "unidentified" there. The
  parser has never seen real output; its test inputs are constructed.
- windows-reactor 0.101.0 has no mouse wheel event, so the treemap zooms with double-click and
  buttons. `ItemsRepeater` has no list semantics for screen readers.
- Between the last check and the deletion a short race remains; closing it needs `unsafe`.
- Not tested: removable drives without a Recycle Bin, real OneDrive or Dropbox folders, response
  time of cancel, memory of a whole scan, the owner's C: drive.
