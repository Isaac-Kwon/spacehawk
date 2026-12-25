For Windows 10 and 11, x64. `spacehawk.exe` is the application, `hawk.exe` the command line
tool; the zip file holds both.

- The application needs the Microsoft
  [Windows App Runtime](https://learn.microsoft.com/windows/apps/windows-app-sdk/downloads) 2.x,
  version 2.6.4 or later. If it is missing, a message offers the download.
- The programs are not signed, so Windows SmartScreen may warn before the first start. Compare
  the file with `SHA256SUMS.txt` if in doubt.

New in the command line tool `hawk`; the application is unchanged:

- **`--json`** for `scan`, `tree`, `find`, `types`, `drives`, `info`, `hints`, `old`, `builds`,
  `empty` and `diff`: one JSON object, ready for `ConvertFrom-Json` in PowerShell.
- **`hawk tree`**: the folders as an indented tree, the largest first, with `--depth`, `--top`,
  `--min 500M` and `--files`.
- **`hawk drives`**: the drives with their capacity and free space.
- **Help** for each command with `hawk help <command>`, a suggestion after a mistyped command, and
  `hawk --version`.
- **Tab completion** in PowerShell; `hawk help completions` explains how to turn it on.

`hawk` still only reads and never deletes your files.
