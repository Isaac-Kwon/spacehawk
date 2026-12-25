For Windows 10 and 11, x64. `spacehawk.exe` is the application, `hawk.exe` the command line
tool; the zip file holds both.

- The application needs the Microsoft
  [Windows App Runtime](https://learn.microsoft.com/windows/apps/windows-app-sdk/downloads) 2.x,
  version 2.6.4 or later. If it is missing, a message offers the download.
- The programs are not signed, so Windows SmartScreen may warn before the first start. Compare
  the file with `SHA256SUMS.txt` if in doubt.

New: `hawk mcp`, an MCP server for AI clients such as Claude Desktop and Claude Code. Ask "What
fills my C drive?", and the client scans and looks around with 14 tools: folders, largest files,
search, kinds of files, cleanup hints, old files, build output, empty folders and changes since a
snapshot.

- It only reads. No tool deletes, moves or writes anything.
- The names and sizes it returns go to the AI service of your client. `--allow <PATH>` limits it to
  some folders.
- [How to set it up](https://github.com/Isaac-Kwon/spacehawk#ai-clients-mcp)
