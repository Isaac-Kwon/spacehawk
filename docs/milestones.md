# Results of M1 to M6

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
