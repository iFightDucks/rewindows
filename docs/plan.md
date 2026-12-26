# The plan

Replace the parts of Windows that can be replaced with our own Rust code, one at a time, on a PC that stays usable every day.

## What "everything" comes to

Counted on a normal Windows 11 Pro 26H2 laptop: 288 Microsoft services, 104 of them running.

| Group | Services | What happens to them |
|---|---|---|
| Rewrite in Rust | 4 | Built by us, in the order below |
| Switch off | 16 | Not worth rewriting. Check they are unused, then turn them off, with an undo |
| Leave alone | 90 | Windows won't start, sign in, connect or stay secure without them |
| Not a target | 178 | Already off, or asleep until something asks for them |

Every service, its group and the reason are in [services.csv](services.csv).

Processes sort the same way. The desktop (`explorer.exe`, Start, search, Alt+Tab) can be rewritten. The plumbing (`smss`, `csrss`, `wininit`, `services`, `lsass`, `winlogon`, `dwm`) can't.

### Why some of it is off limits

- **Windows checks signatures.** The first programs to start, the password process and the antivirus only run with Microsoft's own signature.
- **Developer Mode doesn't change that.** It allows unpackaged apps, symlinks and remote testing. It doesn't unlock system files, protected processes or unsigned drivers.
- **The rest of Windows calls them privately.** 167 services depend on RPC alone, through interfaces that are mostly undocumented.

## Three ways to do it

1. **Piece by piece on top of Windows (recommended).** Each swap is useful the day it lands, and Windows' own version is one command away. The kernel and the 90 services above stay Microsoft's.
2. **A new operating system in a virtual machine.** Truly from the ground up, and a great way to learn. It would not run Windows apps, so it never replaces the PC. [Redox OS](https://www.redox-os.org) has been doing this in Rust since 2015 and is the place to start.
3. **A full Windows clone.** This is what [ReactOS](https://reactos.org) is. It has been in progress since the 1990s and is still alpha, so it isn't realistic here.

The phases below follow way 1. Way 2 can run beside it as a side project, because it never touches the PC.

## Rules for every swap

1. **List the features first.** Before replacing anything, write down everything people use it for, shortcuts and mouse buttons included. The swap isn't done until each one works. An all-in-one replacement that silently takes over Alt+Tab is what this rule is for.
2. **Virtual machine first**, then the PC.
3. **Switch the original off, never delete it.**
4. **Save the old settings before changing them.** `rewindows undo <piece>` puts them back.
5. **Fall back without help.** If our version crashes three times, Windows' own version starts again.
6. **One swap at a time.** The next one can be built and tested in the virtual machine while the last one proves itself, but isn't installed before that.
7. **Clean sources only.** Public documentation, open standards and what we can observe. No leaked or decompiled Microsoft code.
8. **No drivers.** Unsigned ones need Windows' protections turned off, which isn't worth it.

## The order

### Phase 0: A safe place to work

- A Windows 11 virtual machine in Hyper-V, with a saved clean state to return to.
- Visual Studio Build Tools (C++), because Rust on Windows needs its linker.
- A full backup of the PC, and a check that it can be restored.

**Done when:** a "hello" service written in Rust installs, runs, survives a restart and uninstalls cleanly in the virtual machine.

### Phase 1: The foundation and a clock

- `rewindows`, the command that installs, checks and undoes every piece.
- A time service that replaces Windows Time (`W32Time`). It is small, the protocol is public (NTP, RFC 5905), and the worst failure is a clock that drifts slowly.

**Done when:** the clock stays within 50 ms of the time servers for a week, through sleep, no network and three forced crashes.

### Phase 2: File search

- A service that reads the drive's file table once, then follows its change log, so every file name is searchable at once.
- It answers in the format of [Everything](https://www.voidtools.com), whose client code is MIT-licensed. Launchers that already support Everything, such as [Vicinae](https://github.com/vicinaehq/vicinae), work with it unchanged.
- Windows Search (`WSearch`) keeps running beside it until the results match, then goes off.

**Limits:** it finds files by name. Windows Search also looks inside documents and serves Start, so those two need an answer before it goes off.

**Done when:** 100 real searches find everything Windows Search finds, and Windows Search has been off for a week with nothing missed.

### Phase 3: Switch off what nobody uses

- `rewindows off <service>` for the 16 in that group, each with a plain question first, such as "Do you ever print, even to PDF?"

**Done when:** every one is either off or has a written reason to stay.

`rewindows status` lists 14 of them with what each is for, so the question is easy to ask. `lab/test-off.ps1` switches off the 11 that the test machine has, and checks that Windows is fine without them after a restart and that undo puts every setting back. It doesn't have `sshd`, `debugregsvc` and `IpOverUsbSvc`, so those are not tested there. Two are not possible with one simple switch: `cbdhsvc` (clipboard history) has a copy for every user who logs in, and `SshdBroker` belongs to `sshd`. Docker Desktop's service needs `LanmanServer`. If you use SSH that came with developer mode, keep `debugregsvc` too: it is probably what starts `sshd`.

### Phase 4: Name lookups

- A local DNS resolver built on [Hickory](https://github.com/hickory-dns/hickory-dns), with a cache, encrypted lookups and ad blocking. Windows' own service stays underneath and points at ours.
- Not for a PC with a VPN or Cloudflare WARP, because those run their own.

**Done when:** a week of normal use, including public Wi-Fi sign-in pages, with no lookup that Windows would have answered and ours didn't.

### Phase 5: The desktop

- Taskbar, Alt+Tab, Start and notifications, as separate pieces that can each be used alone.
- This is the biggest part and the one you see all day. It comes last, when the undo and fallback tools are proven.

**Done when:** each piece passes its own feature list from rule 1.

## Phase 1 in detail

```
crates/
  rw-core/     saves and restores settings, starts and stops services
  rw-time/     the time service
  rewindows/   the command: status, install, undo, off
```

| Decision | Choice |
|---|---|
| Service library | `windows-service` 0.8 |
| Windows calls | `windows-sys` 0.61, the version `windows-service` uses |
| Saved settings | `%ProgramFiles%\rewindows\journal\<piece>.txt`, written before anything changes, and removed only once Windows has the old settings back on the disk. Only administrators can write there, so nobody else can plant settings for undo to follow |
| Crash fallback | Windows' own service recovery: restart twice, then start `rewindows-rescue`, which does the same as `rewindows undo time` and starts Windows Time. If that fails it tries again every minute, also after a restart. A service of its own, because Windows runs the recovery command with the crashed service's few rights, and those can't undo anything |
| Windows Time comes back on | The time service sees it and asks `rewindows-rescue` to switch it off again, because it doesn't have the rights itself. The rescue only removes ours if ours has crashed |
| Time servers | Four, from four operators: Cloudflare, Microsoft, NIST and Netnod. Three must agree, so any one can fail. Not Google or Meta, which spread leap seconds over many hours, so they can't be mixed with the others |
| Small error (under 0.5 s) | Speed the clock up or slow it down, by a millisecond a second at most, so time never jumps. Only the first answer after starting or waking up sets the clock from 50 ms on: Windows has just taken the time from a clock that counts whole seconds |
| Large error | Set the clock once, only if three servers agree |
| Account | `LocalService` with the change-time right only, not full system rights |

Steps, each with its tests:

1. **Save and restore.** Change a service's start mode, undo it, and get exactly the old values. Undo also works after a crash halfway through.
2. **The command.** `status`, `install time` and `undo time`, tested against a dummy service.
3. **Time maths.** Work out the clock error from recorded server replies, including wrong, late and disagreeing ones. No network needed.
4. **The service.** Ask the servers, correct the clock, wait, repeat. Handles sleep, no network and a clock that is years off.
5. **Fallback.** Kill it three times: Windows Time is back and running.
6. **One week in the virtual machine, one week on the PC.**

## Phase 2 in detail

```
crates/
  rw-search/   the file index, the service that keeps it, and the part that answers launchers
```

| Decision | Choice |
|---|---|
| Reading the names | The file table (`$MFT`) straight from the volume, because it also holds the dates that results are sorted by. The volume is flushed first, so nothing recent is missing |
| Keeping up | The change journal (USN), from the position noted before the table was read |
| Drives | NTFS drives inside the PC. ReFS has no such table and comes later |
| Two programs | A service reads the volume, which needs full rights. A small program in the user's session answers launchers, because a service can't have windows there. They talk through a named pipe that only the user who installed it can open |
| Format | Everything's window messages (`WM_COPYDATA`, query 2). Launchers fall back to them when Everything's newer pipe isn't there |
| Search language | Words, `"exact words"`, `!not`, `a\|b`, `*` and `?`, `ext:`, `file:`, `folder:`, `path:`, and a backslash to search the whole path. Anything it doesn't know finds nothing, rather than the wrong things |
| Memory | The index is given back to Windows when nobody has searched for five minutes |
| The part that answers launchers | The service starts it whenever its user is logged in, with that user's rights. So it isn't in anybody's list of startup apps, and it ends together with the service |
| Who may search | Whoever installed it. Everybody else on the PC is refused, because file names can be private |
| Trying it first | `rewindows try search` runs ours next to Windows Search, for the comparison. `install` switches Windows Search off |
| Crash fallback | The same as for the clock, with a rescue service of its own, `rewindows-rescue-search` |
| Windows Search comes back on | The service looks when it starts and every five minutes, and switches it off again |
| Fallback | A launcher set to "automatic" uses Windows Search again as soon as ours stops answering |

Steps, each with its tests:

1. **Read the file table.** Every name on the drive, compared with a normal listing in the virtual machine.
2. **Search it.** The language above, sorted by date or name.
3. **Answer launchers.** Vicinae finds files through it, unchanged.
4. **Keep up.** New, renamed, moved and deleted files show up within a second.
5. **Install and undo.** Through `rewindows install search`, with the same guarantees as the clock.
6. **Compare.** 100 real searches next to Windows Search, then a week on the PC.

Steps 1 to 5 are done. `lab/test-search-install.ps1` proves that ours takes over from Windows Search, survives a restart, and that Windows Search comes back by itself after three crashes, with every setting as it was. `lab/compare-search.ps1` does the comparison of step 6, and its first half is done: in 100 searches on a PC, ours found everything Windows Search did outside the folders that are left out, and Vicinae used it unchanged. `lab/test-search.ps1` proves the first four on a real drive: of the files Windows lists outside those folders, none was missing, and changes showed up within about half a second.

While Windows Search is off, Start and File Explorer search without its index, nothing looks inside documents, and two rarely used services that need it can't start: Work Folders and media sharing (`WMPNetworkSvc`). The search window in Start is a program of its own, `SearchHost.exe`, and keeps running. Start works without it, except for its search box. A redirect under `Image File Execution Options` doesn't stop it, because Windows ignores that for its built-in apps.

Folders that developer tools, browsers and Windows fill by themselves, such as `node_modules`, `.git` and `WinSxS`, are left out (`LEFT_OUT` in `index.rs`). On a drive with many of them, their files crowded a user's own out of the results, and the index took hundreds of megabytes. The folders themselves are found, but not what is in them. When a folder moves out of one, ours looks up what is in it. A file that also has a name outside is found by that one, which matters for Windows' own files: most have a second name in `WinSxS`.

Not there yet: other drives than the one Windows is on, regular expressions, searches where capital letters matter, and Everything's older question format. Finding what is in a folder that is left out. An index of 1.5 million names takes about 90 MB and answers in 15 to 120 ms.

## What to expect

- **Little memory comes back.** Windows Search, the largest service here that we can replace, uses about 26 MB. The reasons to do this are control, speed in the parts you touch, and code you can read.
- **Big Windows updates can undo swaps.** `rewindows status` shows what changed, and `install` puts it back.
