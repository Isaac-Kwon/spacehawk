For Windows 10 and 11, x64. `spacehawk.exe` is the application, `hawk.exe` the command line
tool; the zip file holds both.

- The application needs the Microsoft
  [Windows App Runtime](https://learn.microsoft.com/windows/apps/windows-app-sdk/downloads) 2.x,
  version 2.6.4 or later. If it is missing, a message offers the download.
- The programs are not signed, so Windows SmartScreen may warn before the first start. Compare
  the file with `SHA256SUMS.txt` if in doubt.

New:

- **Search** over all files and folders, with wildcards such as `*.iso`, and the number and total
  size of the matches. Ctrl+F opens it.
- **Kinds of files** in the Extensions tab: how much videos, pictures, archives, documents and so
  on take. Selecting a kind highlights it in the treemap.
- **Empty folders** in the Clean up tab. The list only informs.
- **Local time**: dates are shown in the time zone of the computer instead of UTC. Exported files
  and `hawk` still use UTC.
- **Details** of a file or folder: right-click or Alt+Enter.
- `hawk` has the new commands `find`, `types`, `empty` and `info`.

Exports can now contain the flags `entries-missing` and `entries-lost` for folders that could not
be read completely. Names of new snapshots end in `Z`, because their time is in UTC.
