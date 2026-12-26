# rewindows

Rewriting the replaceable parts of Windows 11 in Rust, one piece at a time.

**Status: phases 1 and 2, being tested.** The Rust clock and the Rust file search take over from Windows Time and Windows Search, which come back by themselves if ours keep crashing. Both pass their tests in the test machine and have just started their first week on a real PC, so don't rely on them yet.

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

The last one makes a Windows 11 machine in Hyper-V and accepts the image's licence terms. It installs an update and restarts by itself first, so wait until you see its desktop: a clean state saved earlier than that restarts in the middle of every test. Then activate Windows inside it if it's an evaluation image (`slmgr /ato`), shut it down and save its clean state:

```powershell
Stop-VM rewindows-test
Checkpoint-VM rewindows-test -SnapshotName clean
```

After that, these run the tests inside it, never on your own Windows:

```powershell
powershell -ExecutionPolicy Bypass -File lab\test-hello.ps1
powershell -ExecutionPolicy Bypass -File lab\test-undo.ps1
powershell -ExecutionPolicy Bypass -File lab\test-time.ps1
powershell -ExecutionPolicy Bypass -File lab\test-sleep.ps1
powershell -ExecutionPolicy Bypass -File lab\test-fallback.ps1
powershell -ExecutionPolicy Bypass -File lab\test-back-on.ps1
powershell -ExecutionPolicy Bypass -File lab\test-search.ps1
powershell -ExecutionPolicy Bypass -File lab\test-search-install.ps1
powershell -ExecutionPolicy Bypass -File lab\test-off.ps1
```

## The command

```
rewindows status            show every piece and what was changed
rewindows install <piece>   replace Windows' own version with ours
rewindows try <piece>       run ours next to Windows' own, to compare them
rewindows off <piece>       switch Windows' own version off
rewindows undo <piece>      put Windows' own version back as it was
```

The pieces so far are `time` (Windows Time) and `search` (Windows Search). Use them in the test machine for now.

`status` also lists services of Windows that only serve one feature, such as printing. `off` and `undo` take their names too: `rewindows off Spooler`.

## The clock

`rewindows-time` asks four time servers every five minutes: Cloudflare, Microsoft, NIST and Netnod. If at least three agree, it corrects the clock: a small error by letting the clock run up to a millisecond a second faster or slower, an error of half a second or more by setting it. Right after starting or waking up it already sets the clock for 50 milliseconds, because Windows then only knows the time to the second. If they don't agree, it leaves the clock alone. It learns how fast your PC's clock drifts, so it stays close without a network too.

It runs as `LocalService`, with changing the time as its only special right. What it does is in the event log, under Application, source `rewindows`.

If it crashes three times in a day, `rewindows-rescue` puts Windows Time back and starts it.

Windows can switch Windows Time back on by itself, most likely through the repair program of Windows Update. Our service looks for that when it starts and every time it asks the servers, at most five minutes apart, and has `rewindows-rescue` switch Windows Time off again. The event log says when that happened. Windows leaves one setting of its own behind (`DelayedAutostart`), which an undo doesn't remove and which means nothing for a service that is started by hand.

## File search

`rewindows-search` reads the names of all files from the file table of the drive Windows is on, which takes a second on a new Windows and up to half a minute on a drive with millions of files, and follows the drive's change log from then on. Launchers find it the way they find [Everything](https://www.voidtools.com), so one that supports Everything needs no changes. It finds files by name, not by what is in them. What is in `node_modules`, `.git`, `site-packages`, `WinSxS` and a few folders like them is left out, because those files would bury your own.

Only the user who installed it can search with it. If it crashes three times in a day, `rewindows-rescue-search` puts Windows Search back.

This replaces the service `WSearch`. The search window in Start (`SearchHost.exe`) is a separate program that keeps running, and finds less without that service.

## Licence

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), whichever you prefer.

This project is not affiliated with Microsoft. Windows is a trademark of Microsoft.
