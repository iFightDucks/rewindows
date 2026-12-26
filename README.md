# rewindows

Rewriting the replaceable parts of Windows 11 in Rust, one piece at a time.

**Status: phase 1, just started.** `rewindows` can switch off Windows Time and put it back as it was. The Rust clock that takes over is next, so nothing here replaces a part of Windows yet.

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

## Build and test

You need Rust, the Visual Studio C++ build tools, Hyper-V and a Windows 11 image.

```powershell
cargo test
cargo build --release
powershell -ExecutionPolicy Bypass -File lab\new-test-machine.ps1 -Iso <Windows 11 image>
```

The last one makes a Windows 11 machine in Hyper-V and accepts the image's licence terms. Once it reaches its desktop, activate Windows inside it if it's an evaluation image (`slmgr /ato`), then shut it down and save its clean state:

```powershell
Stop-VM rewindows-test
Checkpoint-VM rewindows-test -SnapshotName clean
```

After that, these run the tests inside it, never on your own Windows:

```powershell
powershell -ExecutionPolicy Bypass -File lab\test-hello.ps1
powershell -ExecutionPolicy Bypass -File lab\test-undo.ps1
```

## The command

```
rewindows status         show every piece and what was changed
rewindows off <piece>    switch Windows' own version off
rewindows undo <piece>   put Windows' own version back as it was
```

The only piece so far is `time` (Windows Time). There is no replacement for it yet, so switching it off just means nothing corrects the clock. Use it in the test machine.

## Licence

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), whichever you prefer.

This project is not affiliated with Microsoft. Windows is a trademark of Microsoft.
