# M0 feasibility report

KICKOFF.md section 11 asks whether spacehawk can be built without `unsafe`. Each check below
is a small program. If a check fails, the answer is not `unsafe`: we report the alternatives
and what would be lost.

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

Result: PENDING-CI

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

Result: PENDING-CI

## 3. Boot sector read with `seek_read`

- **Question:** can a volume be opened with `std::fs::OpenOptions` and read with
  `FileExt::seek_read`, giving the geometry?
- **Program:** `hawk feasibility boot-sector <DRIVE>`
- **CI:** check `boot-sector` on `C:` of the runner, which is elevated. A SKIP counts as a
  failure there.
- **PASS means:** the boot sector is read, the volume is NTFS, its geometry parses, and MFT
  record 0, read at the computed offset, starts with `FILE`. SKIP means no administrator
  rights or not NTFS.

Result: PENDING-CI

## 4. Recycle Bin through `DeleteAsync`

- **Question:** does WinRT `DeleteAsync` move a file to the Recycle Bin?
- **Program:** `hawk feasibility recycle [--dir <dir>]`; it only deletes a temporary file it
  created itself, and leaves that file in the Recycle Bin as evidence.
- **CI:** check `recycle-elevated` (administrator), and check `recycle-standard`, which starts
  the same command through `runas /trustlevel:0x20000`. The latter is SKIP if the runner
  cannot start such a process. The harness also records the account's Recycle Bin settings
  (`NukeOnDelete`, `NoRecycleFiles`) in `summary.md`, because either one makes Windows delete
  permanently.
- **PASS means:** the file is gone from its folder, an entry for its path is found in the
  Recycle Bin, and the recycled data is identical to what was written. A deletion without
  such an entry is a FAIL (possible permanent deletion).

Result: PENDING-CI

## 5. Allocated size of a sparse file

- **Question:** does the WinRT property `System.FileAllocationSize` report the allocated size
  of a sparse file?
- **Program:** `hawk feasibility alloc-size [--dir <dir>]`. It creates a normal, a tiny and a
  sparse file (64 KiB of data, 1 GiB logical size), the latter with `fsutil`, which KICKOFF
  section 10 allows for tests only.
- **CI:** check `alloc-size`, in the temporary folder of the runner.
- **PASS means:** the sparse file has the sparse attribute, its allocation is at least its
  data and below 512 MiB, and the normal file is allocated at least its size.

Result: PENDING-CI

## Extra: volume properties

- **Question:** do the WinRT properties `System.Capacity` and `System.FreeSpace` give the
  numbers the space reconciliation needs?
- **Program:** `hawk feasibility volume-props <DRIVE>`
- **CI:** check `volume-props` on `C:` of the runner.
- **PASS means:** both values are read, capacity is above 0 and free space is not above it.

Result: PENDING-CI

## Extra: PE load flags and static C runtime

- **Question:** do the built executables restrict DLL loading to System32
  (`/DEPENDENTLOADFLAG:0x800`) and import only system DLLs (no Visual C++ Redistributable)?
- **Program:** `cargo run --locked -p xtask -- pe-info --expect-load-flags 0x800
  --system-imports-only <file>...`
- **CI:** a step of the `feasibility` job (not the harness), on `spacehawk.exe`, `hawk.exe`,
  `feas_virtual_list.exe` and `feas_bitmap_4k.exe`.
- **PASS means:** every file has `DependentLoadFlags=0x0800` and every static and delay import
  is an allowed system DLL.

Result: PENDING-CI

## Extra: spacehawk smoke start

- **Question:** does `spacehawk.exe`, built with those linker settings, start and load the
  Windows App Runtime?
- **Program:** the `spacehawk` binary (`crates/hawk-gui/src/main.rs`, an empty shell in M0)
- **CI:** check `spacehawk-smoke`: the harness starts it, waits 8 seconds, takes a screenshot
  and stops it.
- **PASS means:** the process is still running after 8 seconds and its window title is not the
  exe name (the caption of the "install the runtime" message box).

Result: PENDING-CI

## What CI cannot prove

The runner is a virtual server machine with an elevated account and no human. The following
needs the owner. CI does not upload binaries, so build on the owner's machine first:

```
cargo build --locked --release -p hawk-cli -p hawk-gui --bins --examples
```

### Standard rights on the real machine

In a normal terminal, from the repository folder:

```
target\release\hawk.exe feasibility boot-sector C: --report feasibility-out\boot-sector-user.txt
target\release\hawk.exe feasibility volume-props C: --report feasibility-out\volume-props-user.txt
target\release\hawk.exe feasibility recycle --report feasibility-out\recycle-user.txt
target\release\hawk.exe feasibility alloc-size --report feasibility-out\alloc-size-user.txt
```

`boot-sector` is expected to report SKIP without administrator rights.

### Administrator run on the real machine

In a terminal started with "Run as administrator", from the repository folder:

```
target\release\hawk.exe feasibility boot-sector C: --report feasibility-out\boot-sector-admin.txt
target\release\hawk.exe feasibility recycle --report feasibility-out\recycle-admin.txt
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

The runner normally has no GPU, so expect the software rasterizer there. Run the two examples
above on a machine with a GPU, also on a 4K display with scaling above 100%, check
`note_renderer` and the draw times, and note visible lag or blur.

### Machine without the Windows App Runtime

On a clean Windows 10 or 11 machine or VM without the runtime, copy `spacehawk.exe` and run:

```
.\spacehawk.exe
```

Expected: a message box saying the Windows App Runtime must be installed and offering the
download, not a crash or a missing-DLL error.
