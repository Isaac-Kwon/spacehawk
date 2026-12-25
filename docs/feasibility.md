# M0 feasibility report

KICKOFF.md section 11 asks whether spacehawk can be built without `unsafe`. Each check below
is a small program. If a check fails, the answer is not `unsafe`: we report the alternatives
and what would be lost.

## Result at a glance

All results are from CI run 51767541431 (commit `e391215`, 2026-12-25), in which every job
succeeded. The reports, the summary and three screenshots of that run are kept in
[feasibility-results/ci-run-51767541431/](feasibility-results/ci-run-51767541431/).

| # | Check | Result | Key output |
|---|---|---|---|
| 1 | Virtualized list, 1,000,000 rows | PASS | 111 rows built; first rows after 376 ms; last row reached |
| 2 | 4K bitmap and mouse coordinates | PASS | 3840 x 2160 bitmap created in 11.9 ms; 121 frames; 5 pointer events |
| 3 | Boot sector with `seek_read` | PASS (administrator) | NTFS geometry parsed; MFT record 0 starts with `FILE` |
| 4 | Recycle Bin with `DeleteAsync` | PASS in ordinary folders, standard and administrator rights. **Permanent deletion in the application data folders** | section 4 |
| 5 | Allocated size of a sparse file | PASS | 1 GiB logical, 65,536 bytes allocated |
| | Volume capacity and free space | PASS | both read in 41 ms |
| | DLL load flags, static C runtime | PASS | 4 files, `DependentLoadFlags=0x0800` |
| | `spacehawk.exe` starts | PASS | window open after 8 s |

No check needed `unsafe`. Two results need a decision by the owner before the milestone that
uses them: the list control (section 1, for M2) and deletion in application data folders
(section 4, for M5).

Nothing in this report was run on the owner's machine. See "What CI cannot prove".

The runner: Windows Server 2025 Datacenter 24H2, build 26100.34034, elevated account, screen
1024 x 768, Windows App Runtime 2.6.4.0.

## How the checks run

The `feasibility` job in `.github/workflows/ci.yml` runs on a `windows-2025` GitHub runner
with an elevated account. It builds the release binaries and examples, runs `xtask pe-info`
on them, installs the Windows App Runtime 2.6.4, runs `ci/run-feasibility.ps1` and uploads the
reports, logs, screenshots and `summary.md` as the artifact `feasibility-results`
(`gh run download <run-id> -n feasibility-results`). The harness runs every check even when an
earlier one failed; a check that is FAIL fails the job.

Every program prints a report of `key: value` lines, starting with `check: <name>` and ending
with `RESULT: PASS`, `RESULT: FAIL <reason>` or `RESULT: SKIP <reason>`, and writes the same
text to the path given by `--report`. Exit codes: 0 PASS, 1 FAIL, 2 usage error, 3 SKIP.

The harness has one more status, HAZARD, used only for the Recycle Bin probes of section 4. It
means that the program reported `FAIL deleted but not found in the Recycle Bin`. A HAZARD is
shown as a warning and in `summary.md` and does not fail the job, because it is a recorded
property of Windows and not a regression. Every other failure of a probe is FAIL.

## 1. Virtualized list with 1 million rows

- **Question:** can a `windows-reactor` window show a list of 1,000,000 rows without creating
  a control for each?
- **Program:** `crates/hawk-gui/examples/feas_virtual_list.rs` (`ItemsRepeater` with a virtual
  source; also takes `--rows <N>` and `--control repeater|listview`)
- **CI:** check `virtual-list`: `feas_virtual_list --auto-exit-ms 30000 --report <path>`. It
  scrolls to the middle and the end by itself.
- **PASS means:** rows near index 0 are built, fewer than 20,000 rows are built in total, and
  rows near the end are built after scrolling there. The report also records `key_calls`,
  time to first rows and notes on what the control lacks (selection, keyboard navigation).

Result: **PASS**

```
rows_total: 1000000
key_calls: 1000000
rows_built: 111
rows_built_initial: 23
min_index_seen: 0
max_index_seen: 999999
ms_to_first_rows: 376
scroll_middle_reached: yes
scroll_end_reached: yes
scroll_end_offset: 31999420
scroll_end_extent_height: 32000000
```

The screenshot [virtual-list.png](feasibility-results/ci-run-51767541431/virtual-list.png)
shows rows 999982 to 999999. Across the four CI runs the first rows appeared after 275 to
400 ms and 88 to 113 rows were built.

What the check also found, from the `windows-reactor` 0.101.0 source and confirmed by the
numbers above:

- Only `ItemsRepeater` has a lazy data source. `ListView`, `ListBox`, `GridView` and
  `TreeView` take the whole list at once. `--control listview` therefore reports SKIP.
- `ItemsRepeater` has no selection, no arrow-key navigation and no list semantics for screen
  readers. Its rows can be focusable controls.
- The virtual source builds rows lazily, but it calls the key function for every index when
  the list is mounted and whenever its length or revision changes (`key_calls: 1000000`), and
  it compares all keys when the owning component renders again.
- Scrolling to a position by program works only on `ScrollView`, not on `ScrollViewer`.

**Decision needed before M2.** KICKOFF section 8 asks for lists that are standard controls
with keyboard access and screen reader support. With this version of `windows-reactor` the
two do not come together:

| Option | What we get | What we lose |
|---|---|---|
| `ItemsRepeater`, with selection and keyboard navigation written by us | Millions of rows, as measured here | The list is not a standard list control; selection, keys and list semantics are our own code and must be tested with a screen reader |
| `ListView`, limited to the expanded rows | Standard selection, keyboard and accessibility | No virtual source: every row is handed over at once, so large expanded folders need a cap or paging |
| Wait for a `windows-reactor` release with a virtual `ListView` | Both | Time; the crate is a preview and no such release is announced |

## 2. 4K bitmap with mouse coordinates

- **Question:** can our own 3840 x 2160 pixel buffer be shown through `windows-canvas`, and do
  we receive pointer coordinates over it?
- **Program:** `crates/hawk-gui/examples/feas_bitmap_4k.rs`
- **CI:** check `bitmap-4k`: `feas_bitmap_4k --auto-exit-ms 30000 --require-pointer
  --report <path>`; while it runs, the harness moves the mouse cursor across the screen and
  injects small mouse moves with the WinRT `InputInjector`. Moving the cursor alone raised no
  pointer event in the first CI run.
- **PASS means:** the bitmap is created, at least one frame is presented and at least one
  pointer-move event arrives. The report names the renderer (`note_renderer`: hardware or
  WARP software) and the draw times.

Result: **PASS**

```
bitmap_width: 3840
bitmap_height: 2160
buffer_bytes: 33177600
ms_fill_buffer: 20.578
ms_create_bitmap: 11.851
draws: 121
frames_presented: 121
us_draw_avg: 108
us_draw_max: 11861
device_recreations: 0
canvas_width: 1028.0
canvas_height: 720.0
canvas_scale: 1.00
pointer_events: 5
pointer_last: 136.0,33.0
pointer_last_bitmap_px: 508,99
pointer_last_cell: 3,0 (index 3)
note_renderer: hardware
```

The screenshot [bitmap-4k.png](feasibility-results/ci-run-51767541431/bitmap-4k.png) shows
the coloured cells. The bitmap was uploaded once and reused for all 121 draws. The pointer
events here come from injected input, not from a person. `note_renderer: hardware` only says
that a hardware Direct3D device could be created on the runner; it is a virtual machine, so
this says little about a real GPU.

Notes for M2, from the `windows-canvas` 0.101.0 source:

- `create_bitmap` takes tightly packed premultiplied BGRA.
- `draw_bitmap` always interpolates linearly. For sharp one-pixel borders, render the treemap
  at the canvas size times the scale factor.
- `DrawContext::device_changed` is also true after a resize, so it does not mean that the
  device was lost.
- The default error handler of the canvas panics. The application must set its own.
- There is no query for the largest bitmap size. Only 3840 x 2160 was tried.

## 3. Boot sector read with `seek_read`

- **Question:** can a volume be opened with `std::fs::OpenOptions` and read with
  `FileExt::seek_read`, giving the geometry?
- **Program:** `hawk feasibility boot-sector <DRIVE>`
- **CI:** check `boot-sector` on `C:` of the runner, which is elevated. A SKIP counts as a
  failure there.
- **PASS means:** the boot sector is read, the volume is NTFS, its geometry parses, and MFT
  record 0, read at the computed offset, starts with `FILE`. SKIP means no administrator
  rights or not NTFS.

Result: **PASS** with administrator rights on the runner. Not run on the owner's machine.

```
drive: C:
boot_region_bytes: 4096
filesystem: NTFS
bytes_per_sector: 512
sectors_per_cluster: 8
bytes_per_cluster: 4096
total_sectors: 314335198
total_clusters: 39291899
mft_lcn: 786432
mft_mirror_lcn: 2
bytes_per_file_record: 1024
bytes_per_index_record: 4096
volume_size_bytes: 160939621376
mft_offset_bytes: 3221225472
mft_record0_read_bytes: 1024
mft_record0_signature: FILE
winrt_capacity_bytes: 160939618304
boot_minus_winrt_bytes: 3072
```

The volume is opened for reading only. `System.Capacity` equals `total_clusters` times
`bytes_per_cluster` (39,291,899 x 4,096). The 3,072 bytes of difference are the sectors
after the last whole cluster. The space reconciliation of M6 should use the cluster count.

## 4. Recycle Bin through `DeleteAsync`

- **Question:** does WinRT `DeleteAsync` move a file to the Recycle Bin?
- **Program:** `hawk feasibility recycle [--dir <dir>]`. It creates a folder with one small
  file below `<dir>` (default: the temporary folder), deletes that file with
  `StorageFile::DeleteAsync(StorageDeleteOption::Default)` and then looks for its record in
  `$Recycle.Bin` of the volume. It only deletes the file it created, and leaves it in the
  Recycle Bin as evidence.
- **PASS means:** the file is gone from its folder, a `$I` record with its path is found in
  the Recycle Bin, and the `$R` data is identical to what was written. A deletion without
  such a record is a FAIL (possible permanent deletion), after waiting 3 seconds for it.
- **CI:** the same check in several places. Three must pass. Four are probes (see "How the
  checks run"). The harness also records the account's Recycle Bin settings.

Result: **PASS in ordinary folders. Permanent deletion in the application data folders.**

| Check | Folder of the test file | Rights | Result |
|---|---|---|---|
| `recycle-profile` | `C:\Users\runneradmin\` | administrator | PASS |
| `recycle-profile-standard` | `C:\Users\runneradmin\` | standard (`runas /trustlevel:0x20000`) | PASS |
| `recycle-outdir` | `D:\a\spacehawk\spacehawk\feasibility-out\` (another volume) | administrator | PASS |
| `recycle-temp` | `C:\Users\runneradmin\AppData\Local\Temp\` | administrator | HAZARD |
| `recycle-temp-standard` | `C:\Users\runneradmin\AppData\Local\Temp\` | standard | HAZARD |
| `recycle-localappdata` | `C:\Users\runneradmin\AppData\Local\` | administrator | HAZARD |
| `recycle-roaming` | `C:\Users\runneradmin\AppData\Roaming\` | administrator | HAZARD |

A passing run (`recycle-profile-standard`):

```
elevated: no
delete_elapsed_ms: 94
file_removed: yes
entry_search_ms: 0
recycle_entry_found: yes
index_path: C:\$Recycle.Bin\S-1-5-21-1326781838-1725453237-3268527573-500\$IKQWJGO.txt
data_path: C:\$Recycle.Bin\S-1-5-21-1326781838-1725453237-3268527573-500\$RKQWJGO.txt
recorded_size_bytes: 48
data_length_matches: yes
data_content_matches: yes
RESULT: PASS
```

A probe that found the hazard (`recycle-localappdata`):

```
elevated: yes
bin_index_files_before: 2
delete_elapsed_ms: 74
file_removed: yes
entry_search_ms: 3024
recycle_entry_found: no
bin_index_files_after: 2
bin_index_files_parsed: 2
RESULT: FAIL deleted but not found in the Recycle Bin (possible permanent deletion)
```

### The finding

In the application data folders `DeleteAsync` returned success, the file was gone, and no
Recycle Bin record was written: the number of records on the volume did not change. The
Recycle Bin was enabled (`NukeOnDelete=0`), and the same program with the same rights
recycled a file in the profile folder itself. In `Temp` the result was the same with standard
and with administrator rights.

This agrees with Microsoft's reference for `StorageDeleteOption.Default`. It says that an item
"in an application storage location" is "permanently deleted", and that an item elsewhere "is
deleted according to the default behavior of File Explorer for that location", where it "may
be moved to the Recycle Bin, or it may be permanently deleted"
(<https://learn.microsoft.com/en-us/uwp/api/windows.storage.storagedeleteoption>). The
reference does not say which folders count for a program that is not a packaged app; the
table above is what was measured. The call gives no sign of which of the two happened.

So `DeleteAsync` alone cannot satisfy KICKOFF rule 2 ("If an item cannot go to the Recycle
Bin, fail; never fall back silently to permanent deletion"). The application data folders
matter for a disk cleaner: caches and temporary files live there.

### Options for M5, without `unsafe`

| Option | How | What we lose |
|---|---|---|
| A. Refuse by location | "Move to Recycle Bin" is disabled below the application data folders, with the reason shown. Only the separate "Delete permanently" action works there | No undo for caches and temporary files. The list of locations is our reading of Windows, and could be incomplete |
| B. Test first | Before deleting in a folder, create a small file of our own there, delete it with `DeleteAsync` and look for its record. Recycle the real items only if the record exists | Writes one file to the folder and leaves it in the Recycle Bin; about 0.1 s per folder; cannot be done in a folder we cannot write to. A strong predictor, not a guarantee |
| C. Verify afterwards | After every deletion, look for the record (as this check does). If it is missing, stop and tell the user | Detects, does not prevent: that item is already gone |
| D. Move, then recycle | Move the item with `std::fs::rename` to an ordinary folder on the same volume and recycle it from there | "Restore" in the Recycle Bin puts the item in that folder, not where it was |

Recommendation: A, B and C together. A covers the known case. B covers the unknown ones,
including drives without a Recycle Bin, which KICKOFF section 10 wants detected. C reports
anything that still slips through. D changes what "restore" means and is the owner's call.
Only the procedure of C has been run (it is what this check does); B and D are proposals.

What is given up by the `unsafe` ban: the Win32 interface `IFileOperation`, which File
Explorer uses. It has flags to ask for the Recycle Bin explicitly and to be warned before an
item is destroyed instead of recycled. It is not available through safe WinRT.

Not tested yet, for M5: folders (`StorageFolder::DeleteAsync`), files larger than the Recycle
Bin's size limit, removable and network drives, `AppData\LocalLow`, application data folders
of another user, files in a OneDrive folder.

## 5. Allocated size of a sparse file

- **Question:** does the WinRT property `System.FileAllocationSize` report the allocated size
  of a sparse file?
- **Program:** `hawk feasibility alloc-size [--dir <dir>]`. It creates a normal, a tiny and a
  sparse file (64 KiB of data, 1 GiB logical size), the latter with `fsutil`, which KICKOFF
  section 10 allows for tests only.
- **CI:** check `alloc-size`, in the temporary folder of the runner.
- **PASS means:** the sparse file has the sparse attribute, its allocation is at least its
  data and below 512 MiB, and the normal file is allocated at least its size.

Result: **PASS**

```
normal_logical_bytes: 100000
normal_attributes: 0x00000020
normal_allocated_bytes: 102400
normal_query_us: 36000
tiny_logical_bytes: 10
tiny_allocated_bytes: 0
tiny_query_us: 7022
sparse_logical_bytes: 1073741824
sparse_attributes: 0x00000220
sparse_sparse_attribute: yes
sparse_allocated_bytes: 65536
sparse_query_us: 2971
```

- The sparse attribute (0x200) is visible through `std::os::windows::fs::MetadataExt`, so the
  directory walker can tell which files need the query.
- One query took 1.7 to 36 ms in the CI runs; in every run the first query was the slowest.
  That is too slow for every file and fine for the sparse and compressed ones, as KICKOFF
  section 6 plans.
- The 10 byte file reports an allocation of 0: it is stored inside its MFT record.

## Extra: volume properties

- **Question:** do the WinRT properties `System.Capacity` and `System.FreeSpace` give the
  numbers the space reconciliation needs?
- **Program:** `hawk feasibility volume-props <DRIVE>`
- **CI:** check `volume-props` on `C:` of the runner.
- **PASS means:** both values are read, capacity is above 0 and free space is not above it.

Result: **PASS**

```
drive: C:
capacity_bytes: 160939618304
capacity_human: 149.8 GiB
free_bytes: 28734525440
free_human: 26.7 GiB
query_time_us: 41085
```

## Extra: PE load flags and static C runtime

- **Question:** do the built executables restrict DLL loading to System32
  (`/DEPENDENTLOADFLAG:0x800`) and import only system DLLs (no Visual C++ Redistributable)?
- **Program:** `cargo run --locked -p xtask -- pe-info --expect-load-flags 0x800
  --system-imports-only <file>...`
- **CI:** a step of the `feasibility` job (not the harness), on `spacehawk.exe`, `hawk.exe`,
  `feas_virtual_list.exe` and `feas_bitmap_4k.exe`.
- **PASS means:** every file has `DependentLoadFlags=0x0800` and every static and delay import
  is an allowed system DLL.

Result: **PASS** (`pe-info: OK (4 files)`)

```
file: target\release\spacehawk.exe
format: PE32+
subsystem: windows-gui (2)
DependentLoadFlags=0x0800
import: user32.dll
import: kernel32.dll
import: ole32.dll
import: shell32.dll
import: api-ms-win-appmodel-runtime-l1-1-5.dll
import: shlwapi.dll
import: api-ms-win-shcore-stream-winrt-l1-1-0.dll
import: api-ms-win-core-winrt-l1-1-0.dll
import: oleaut32.dll
import: api-ms-win-core-winrt-error-l1-1-0.dll
import: bcryptprimitives.dll
import: KERNEL32.dll
import: ntdll.dll
import: api-ms-win-core-synch-l1-2-0.dll
```

No file imports `vcruntime140.dll`. `feas_bitmap_4k.exe` also imports `d3d11.dll`, `d2d1.dll`
and `dwrite.dll`. The full output is in
[pe-info.txt](feasibility-results/ci-run-51767541431/pe-info.txt). The load flag did not stop
the Windows App Runtime from loading: both examples and `spacehawk.exe` opened their windows.

## Extra: spacehawk smoke start

- **Question:** does `spacehawk.exe`, built with those linker settings, start and load the
  Windows App Runtime?
- **Program:** the `spacehawk` binary (`crates/hawk-gui/src/main.rs`, an empty shell in M0)
- **CI:** check `spacehawk-smoke`: the harness starts it, waits 8 seconds, takes a screenshot
  and stops it.
- **PASS means:** the process is still running after 8 seconds and its window title is not the
  exe name (the caption of the "install the runtime" message box).

Result: **PASS** (`still running after 8 s, main window title 'spacehawk'`). Screenshot:
[spacehawk-smoke.png](feasibility-results/ci-run-51767541431/spacehawk-smoke.png).

## What CI cannot prove

The runner is a virtual server machine with an elevated account and no human. The following
needs the owner. CI does not upload binaries, so build on the owner's machine first:

```
cargo build --locked --release -p hawk-cli -p hawk-gui --bins --examples
```

The `recycle` commands below create a folder with one small file in the given folder, delete
only that file and leave it in the Recycle Bin.

### Standard rights on the real machine

In a normal terminal, from the repository folder:

```
target\release\hawk.exe feasibility boot-sector C: --report feasibility-out\boot-sector-user.txt
target\release\hawk.exe feasibility volume-props C: --report feasibility-out\volume-props-user.txt
target\release\hawk.exe feasibility recycle --dir %USERPROFILE% --report feasibility-out\recycle-user.txt
target\release\hawk.exe feasibility recycle --report feasibility-out\recycle-temp-user.txt
target\release\hawk.exe feasibility alloc-size --report feasibility-out\alloc-size-user.txt
```

`boot-sector` is expected to report SKIP without administrator rights. The `recycle` command
without `--dir` uses the temporary folder and is expected to report
`FAIL deleted but not found in the Recycle Bin`, as on CI. A PASS there would be news.

### Administrator run on the real machine

In a terminal started with "Run as administrator", from the repository folder:

```
target\release\hawk.exe feasibility boot-sector C: --report feasibility-out\boot-sector-admin.txt
target\release\hawk.exe feasibility recycle --dir %USERPROFILE% --report feasibility-out\recycle-admin.txt
```

`boot-sector` only reads.

### Mouse input by a human

```
target\release\examples\feas_bitmap_4k.exe --require-pointer --report feasibility-out\bitmap-human.txt
target\release\examples\feas_virtual_list.exe --report feasibility-out\list-human.txt
```

Move the mouse over the bitmap, scroll the list to its end, then close each window; the report
is written on close. Compare `pointer_last_bitmap_px` with where you pointed.

### Removable drive without a Recycle Bin

With a removable drive mounted as `E:` and an existing folder on it:

```
target\release\hawk.exe feasibility recycle --dir E:\spacehawk-test --report feasibility-out\recycle-removable.txt
```

The program deletes only its own temporary file. What matters is that it does **not** report
PASS when the file was deleted permanently. Until this is known, deletion on such drives must
stay disabled.

### GPU rendering

The runner is a virtual machine. Run the two examples above on a machine with a GPU, also on
a 4K display with scaling above 100%, check `note_renderer` and the draw times, and note
visible lag or blur.

### Machine without the Windows App Runtime

On a clean Windows 10 or 11 machine or VM without the runtime, copy `spacehawk.exe` and run:

```
.\spacehawk.exe
```

Expected: a message box saying the Windows App Runtime must be installed and offering the
download, not a crash or a missing-DLL error.
