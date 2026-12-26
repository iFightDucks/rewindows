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
6. **One swap at a time**, used for a week before the next one starts.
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
| Saved settings | `%ProgramFiles%\rewindows\journal\<piece>.txt`, written before anything changes. Only administrators can write there, so nobody else can plant settings for undo to follow |
| Crash fallback | Windows' own service recovery: restart twice, then run `rewindows undo time` |
| Time servers | Four, from two providers. Three must agree |
| Small error (under 0.5 s) | Speed the clock up or slow it down, so time never jumps |
| Large error | Set the clock once, only if three servers agree |
| Account | `LocalService` with the change-time right only, not full system rights |

Steps, each with its tests:

1. **Save and restore.** Change a service's start mode, undo it, and get exactly the old values. Undo also works after a crash halfway through.
2. **The command.** `status`, `install time` and `undo time`, tested against a dummy service.
3. **Time maths.** Work out the clock error from recorded server replies, including wrong, late and disagreeing ones. No network needed.
4. **The service.** Ask the servers, correct the clock, wait, repeat. Handles sleep, no network and a clock that is years off.
5. **Fallback.** Kill it three times: Windows Time is back and running.
6. **One week in the virtual machine, one week on the PC.**

## What to expect

- **Little memory comes back.** Windows Search, the largest service here that we can replace, uses about 26 MB. The reasons to do this are control, speed in the parts you touch, and code you can read.
- **Big Windows updates can undo swaps.** `rewindows status` shows what changed, and `install` puts it back.
