# rewindows

Rewriting the replaceable parts of Windows 11 in Rust, one piece at a time.

**Status: planning.** There is no code to run yet.

Each piece replaces one part of Windows, can be installed on its own, and can be undone with one command. Windows' own version is switched off, never deleted, and comes back by itself if ours keeps crashing.

| Phase | Piece | Replaces |
|---|---|---|
| 0 | Test setup | |
| 1 | `rewindows` command and a time service | Windows Time |
| 2 | File search | Windows Search |
| 3 | Switching off unused services | |
| 4 | DNS resolver | Sits in front of DNS Client |
| 5 | Taskbar, Alt+Tab, Start, notifications | Parts of Explorer |

- [The plan](docs/plan.md): what can be replaced, what can't, and the order.
- [services.csv](docs/services.csv): 288 Microsoft services, each sorted with a reason.

The kernel, drivers, sign-in and security parts of Windows are out of scope. The plan explains why.

## Licence

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), whichever you prefer.

This project is not affiliated with Microsoft. Windows is a trademark of Microsoft.
