//! This PC's clock: setting it, and making it run faster or slower.

use std::{io, ptr, time::SystemTime};

use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, FILETIME, GetLastError, SYSTEMTIME, SetLastError},
        Security::{
            AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
            SE_PRIVILEGE_ENABLED, SE_SYSTEMTIME_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
        },
        System::{
            SystemInformation::{
                GetSystemTimeAdjustmentPrecise, SetSystemTime, SetSystemTimeAdjustmentPrecise,
            },
            Threading::{GetCurrentProcess, OpenProcessToken},
            Time::FileTimeToSystemTime,
        },
    },
    core::BOOL,
};

const SECOND: i128 = 1_000_000_000;
/// Seconds from 1601, where Windows' time begins, to 1970, where Unix time begins.
const TO_1970: i128 = 11_644_473_600;

/// Asks Windows for the right to change the time. Accounts that have it still start without it.
pub fn unlock() -> io::Result<()> {
    let mut wanted = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Attributes: SE_PRIVILEGE_ENABLED,
            ..Default::default()
        }],
    };
    let mut token = ptr::null_mut();
    // SAFETY: every pointer is valid for its call, and the token is closed once.
    unsafe {
        check(LookupPrivilegeValueW(
            ptr::null(),
            SE_SYSTEMTIME_NAME,
            &mut wanted.Privileges[0].Luid,
        ))?;
        check(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES,
            &mut token,
        ))?;
        // This also succeeds when the account lacks the right, and only then leaves an error.
        SetLastError(0);
        AdjustTokenPrivileges(token, 0, &wanted, 0, ptr::null_mut(), ptr::null_mut());
        let error = GetLastError();
        CloseHandle(token);
        match error {
            0 => Ok(()),
            e => Err(io::Error::from_raw_os_error(e as i32)),
        }
    }
}

/// Moves the clock by this many nanoseconds, all at once.
pub fn set(by: i64) -> io::Result<()> {
    let time = moved(SystemTime::now(), by)?;
    // SAFETY: the time is valid for the whole call.
    check(unsafe { SetSystemTime(&time) })
}

/// Makes the clock gain this many nanoseconds each second. It stays that way, even after this
/// program ends, until someone changes it or the PC restarts.
pub fn run_faster(speed: i64) -> io::Result<()> {
    let (mut now, mut normal, mut unused) = (0, 0, 0);
    // SAFETY: all three are valid for the whole call.
    check(unsafe { GetSystemTimeAdjustmentPrecise(&mut now, &mut normal, &mut unused) })?;
    // SAFETY: takes plain numbers.
    check(unsafe { SetSystemTimeAdjustmentPrecise(setting(normal, speed), 0) })
}

/// Gives the clock back to Windows, at its normal speed.
pub fn release() -> io::Result<()> {
    // SAFETY: takes plain numbers. The first one is ignored because of the second.
    check(unsafe { SetSystemTimeAdjustmentPrecise(0, 1) })
}

/// The setting that makes the clock gain this many nanoseconds each second. `normal` is the setting
/// of a clock that is left alone. Windows' name for it is a frequency: how many ticks of the PC's
/// timer make up a second. So with a higher number, the clock runs slower.
fn setting(normal: u64, speed: i64) -> u64 {
    let faster = SECOND + i128::from(speed);
    ((i128::from(normal) * SECOND + faster / 2) / faster) as u64
}

/// The time `by` nanoseconds from `now`, the way Windows wants it: in whole milliseconds.
fn moved(now: SystemTime, by: i64) -> io::Result<SYSTEMTIME> {
    let since_1970 = match now.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => after.as_nanos() as i128,
        Err(before) => -(before.duration().as_nanos() as i128),
    };
    // Windows drops what is smaller than a millisecond, so add half of one to round.
    let since_1601 = since_1970 + i128::from(by) + TO_1970 * SECOND + 500_000;
    let ticks = u64::try_from(since_1601.div_euclid(100))
        .map_err(|_| io::Error::other("Windows can't show a time before 1601"))?;
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut time = SYSTEMTIME::default();
    // SAFETY: both are valid for the whole call.
    check(unsafe { FileTimeToSystemTime(&file_time, &mut time) })?;
    Ok(time)
}

fn check(ok: BOOL) -> io::Result<()> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The parts that really change the clock are tested by lab/test-time.ps1, in the test machine.
#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn turns_a_speed_into_a_setting() {
        // Ten million is what Windows uses today. Measured in the test machine: with 10,010,000 the
        // clock loses a millisecond each second, and with 9,990,000 it gains one.
        assert_eq!(setting(10_000_000, 0), 10_000_000);
        assert_eq!(setting(10_000_000, 1_000_000), 9_990_010);
        assert_eq!(setting(10_000_000, -1_000_000), 10_010_010);
        assert_eq!(setting(10_000_000, 50_000), 9_999_500);
        // Rounded to the nearest, not down: 3,579,545 / 0.9999 is 3,579,902.99.
        assert_eq!(setting(3_579_545, -100_000), 3_579_903);
        assert_eq!(setting(3_579_545, 100_000), 3_579_187);
    }

    /// Year, month, day, hour, minute, second, millisecond.
    fn parts(t: SYSTEMTIME) -> [u16; 7] {
        [
            t.wYear,
            t.wMonth,
            t.wDay,
            t.wHour,
            t.wMinute,
            t.wSecond,
            t.wMilliseconds,
        ]
    }

    #[test]
    fn moves_the_time() {
        // 26 December 2026, 08:00:00.
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_272_000);
        let at = |by| parts(moved(now, by).unwrap());
        assert_eq!(at(0), [2026, 12, 26, 8, 0, 0, 0]);
        assert_eq!(at(1_332_000_000), [2026, 12, 26, 8, 0, 1, 332]);
        assert_eq!(at(-1_000_000), [2026, 12, 26, 7, 59, 59, 999]);
        // To the nearest millisecond.
        assert_eq!(at(1_600_000), [2026, 12, 26, 8, 0, 0, 2]);
        assert_eq!(at(1_400_000), [2026, 12, 26, 8, 0, 0, 1]);
        // 9,856 days back is 1 January 2000.
        assert_eq!(at(-9_856 * 86_400_000_000_000), [2000, 1, 1, 8, 0, 0, 0]);
    }

    #[test]
    fn a_time_windows_can_not_show_is_an_error() {
        // Windows counts from 1601. This is 1770, less another 292 years.
        let long_ago = SystemTime::UNIX_EPOCH - Duration::from_secs(200 * 365 * 86_400);
        assert!(moved(long_ago, i64::MIN).is_err());
    }
}
