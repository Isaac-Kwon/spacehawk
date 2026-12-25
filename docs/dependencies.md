# Dependencies

This is the recorded dependency list required by KICKOFF.md section 4. CI enforces it:
`cargo run --locked -p xtask -- enforce` compares this file with `Cargo.lock` and the
manifests. A dependency change that does not update this file fails the build.

## Policy summary

- Allowlist: `windows-reactor`, `windows-canvas`, `windows-text` and `windows`, all from
  [microsoft/windows-rs](https://github.com/microsoft/windows-rs), plus the crates of that
  repository they depend on. The standard library for everything else.
- Every direct dependency is pinned with `=` in the root `Cargo.toml`.
- They are upgraded together, never one at a time.
- No `Win32_*` or `Wdk_*` feature, on any crate.
- `windows` is used only by `hawk-platform`, and only for WinRT APIs.
- The preview UI crates (`windows-reactor`, `windows-canvas`, `windows-text`) are used only
  by `hawk-gui`.
- No new dependency of any kind (including dev- and build-dependencies) without the owner's
  approval. The request must state the reason, the cost of writing it ourselves and the full
  list of transitive dependencies.
- `Cargo.lock` is committed and every build uses `--locked`.

## Direct dependencies

| Name | Version | Used by | Features enabled | Purpose |
|---|---|---|---|---|
| **windows** | =0.101.0 | hawk-platform (Windows targets only) | default features off; std, Foundation, Foundation_Collections, Storage, Storage_FileProperties, Storage_Search, Storage_Streams, ApplicationModel, ApplicationModel_DataTransfer, System, System_UserProfile, Globalization | Safe WinRT calls: Recycle Bin deletion, file and volume properties, clipboard (copy path), display language, time zone |
| **windows-reactor** | =0.101.0 | hawk-gui | crate defaults | WinUI 3 windows, lists, menus and dialogs |
| **windows-canvas** | =0.101.0 | hawk-gui | reactor | Direct2D drawing; shows the treemap bitmap |
| **windows-text** | =0.101.0 | hawk-gui | crate defaults | DirectWrite text layout |

`windows` 0.101.0 gates `StorageFolder` behind `Storage_Search` and `StorageFile` behind
`Storage_Streams`, which is why those two are enabled. `ApplicationModel` and
`ApplicationModel_DataTransfer` are for `Clipboard` and `DataPackage` (used only in
`hawk_platform::clipboard`), `System` and `System_UserProfile` for
`GlobalizationPreferences`, and `Globalization` for `Calendar` (used only in
`hawk_platform::local_time`, for the time zone of the computer). These features add no
package.

## Crates linked into the executable

"In the executable" means compiled for `x86_64-pc-windows-msvc` into `spacehawk.exe`
(hawk-gui) or `hawk.exe` (hawk-cli). Both depend on `hawk-platform`, so the `windows` crate
is compiled into both.

| Crate | Version | Publisher | Pulled in by | What it is |
|---|---|---|---|---|
| `windows` | 0.101.0 | Microsoft (microsoft/windows-rs) | direct (hawk-platform) | Typed Win32, COM and WinRT bindings; we enable WinRT namespaces only |
| `windows-canvas` | 0.101.0 | Microsoft (microsoft/windows-rs) | direct (hawk-gui) | Safe 2D drawing built on Direct2D |
| `windows-reactor` | 0.101.0 | Microsoft (microsoft/windows-rs) | direct (hawk-gui); also windows-canvas | Declarative WinUI 3 UI library (preview) |
| `windows-text` | 0.101.0 | Microsoft (microsoft/windows-rs) | direct (hawk-gui); also windows-canvas | DirectWrite fonts and text layout |
| `windows-collections` | 0.101.0 | Microsoft (microsoft/windows-rs) | windows, windows-reactor | WinRT collection interfaces |
| `windows-core` | 0.101.0 | Microsoft (microsoft/windows-rs) | all four direct dependencies | Core COM and WinRT type support |
| `windows-future` | 0.101.0 | Microsoft (microsoft/windows-rs) | windows, windows-reactor | WinRT asynchronous operations |
| `windows-link` | 0.101.0 | Microsoft (microsoft/windows-rs) | windows-core, windows-future, windows-result, windows-strings, windows-threading | Macro that declares DLL imports |
| `windows-numerics` | 0.101.0 | Microsoft (microsoft/windows-rs) | windows, windows-canvas, windows-text | Vector, matrix and rectangle types |
| `windows-reference` | 0.101.0 | Microsoft (microsoft/windows-rs) | windows, windows-reactor | WinRT `IReference<T>` boxing |
| `windows-result` | 0.101.0 | Microsoft (microsoft/windows-rs) | windows-core | Windows status types, errors and `Result` |
| `windows-strings` | 0.101.0 | Microsoft (microsoft/windows-rs) | windows-core | Windows string types |
| `windows-threading` | 0.101.0 | Microsoft (microsoft/windows-rs) | windows-future, windows-reactor | Safe access to the Windows thread pool |
| `windows-time` | 0.101.0 | Microsoft (microsoft/windows-rs) | windows, windows-reactor, windows-reference | WinRT `TimeSpan` and `DateTime` |
| `windows-window` | 0.101.0 | Microsoft (microsoft/windows-rs) | windows-reactor | Desktop window and message loop |

## Build-time-only crates

None. There are no build-dependencies and no proc-macro crates.

The default features of the `windows` crate would enable `windows-core/proc-macros`, which
pulls in the proc-macro crates `windows-implement` and `windows-interface` and with them the
third-party crates `syn`, `quote`, `proc-macro2` and `unicode-ident`. We switch those default
features off (and the other crates depend on `windows-core` without default features), so
none of these are locked or built.

## Locked but never compiled

`windows-composition` is an optional dependency of `windows-canvas` behind its `composition`
feature, which we do not enable. Cargo still records it in `Cargo.lock`.

| Crate | Version | Publisher | Pulled in by | What it is |
|---|---|---|---|---|
| `windows-composition` | 0.101.0 | Microsoft (microsoft/windows-rs) | windows-canvas (optional, disabled) | Retained-mode composition visuals |

## Unsafe code we cannot avoid

The code in this repository contains no `unsafe`. That is not true of what it builds on:

- The Rust standard library contains `unsafe` internally.
- Microsoft's crates contain `unsafe` internally.
- `windows-reactor`, `windows-canvas` and `windows-text` call Win32 and COM through their own
  internal bindings.

What we rely on is that their **public** API is safe. We cannot verify their internals, and
the lint settings of this workspace do not apply to them.

The Windows App Runtime (a Microsoft framework package, not a crate) is also required at run
time by `windows-reactor`; see the README.

## How CI enforces this

The `enforce` job runs `cargo run --locked -p xtask -- enforce`. A separate step of the same job also fails if `Win32`
or `Wdk` appears anywhere in the resolved `cargo tree`. The rules of `enforce`:

- **lints-table**: the root `Cargo.toml` forbids `unsafe_code` in `[workspace.lints.rust]`.
- **lints-inherit**: every member crate has `[lints] workspace = true`.
- **forbid-attr**: every crate root carries `#![forbid(unsafe_code)]`.
- **unsafe-token**: no Rust source in the repository uses `unsafe`.
- **extern-abi**: no foreign (`extern`) ABI declarations.
- **include-macro**: no `include!`.
- **foreign-source**: no C, C++, assembly or other foreign source files or binaries; scripts
  only under `ci/` and `.github/`.
- **process-launch**: `std::process::Command` only in `hawk-platform` and `xtask`.
- **dep-allowlist**: no external crate outside the recorded list.
- **dep-placement**: `windows` only in `hawk-platform`, the UI crates only in `hawk-gui`.
- **dep-pin**: external dependencies are pinned with `=`, all at the same version, and member
  crates refer to them with `workspace = true` only.
- **win32-feature**: no `Win32_*` or `Wdk_*` feature.
- **lock-source**: every locked external package comes from the crates.io registry.
- **deps-doc**: this file lists exactly the external packages of `Cargo.lock`.

For `deps-doc`, every external package appears exactly once in a table row whose first cell
is the crate name in backticks and whose second cell is the bare version. Keep other tables
shaped differently.

## How to upgrade

1. Get the owner's approval if the upgrade adds any new package to the graph.
2. Change all `=x.y.z` pins in the root `Cargo.toml` to the same new version.
3. Run `cargo generate-lockfile`, then
   `cargo tree --locked --workspace --target x86_64-pc-windows-msvc -e normal,build`.
4. Read the diff of `Cargo.lock` and update the tables above.
5. Check the minimum Rust version of the new crates and, if needed, update
   `rust-toolchain.toml`. Check the Windows App Runtime version that the new
   `windows-reactor` requires.
6. Push and let CI build, test and run the feasibility checks. `windows-reactor` is a
   preview, so expect API changes in `hawk-gui`.
