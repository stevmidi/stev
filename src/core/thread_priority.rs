//! Best-effort scheduling priority for the timing threads, `"clock"` and
//! `"midiout"`, so a busy machine doesn't delay a clock firing or a MIDI
//! write (`260-porting.md` § The fixes).
//!
//! - **macOS**: the time-constraint (real-time) policy, as CoreAudio gives its
//!   IO thread. Measured under full load on an Intel Mac: clock gap p99 went
//!   from ~3.5 ms to 1000.1 µs, `"midiout"` lateness p99 from ~1.9 ms to under
//!   10 µs. A QoS class (user-interactive) changed nothing there.
//! - **Linux**: `SCHED_FIFO` at a modest priority, which only succeeds when
//!   the user's `RLIMIT_RTPRIO` allows it (an `audio` group, say). No rtkit.
//! - **Windows**: MMCSS's "Pro Audio" task.
//!
//! Only the macOS path is measured. Each one is a request: a refusal is
//! logged and the thread runs on at normal priority. The audio workers
//! deliberately take no such policy (`170-multicore-scheduling.md`).
//!
//! On Windows the whole process also asks for a 1 ms system timer at start
//! (`request_fine_timer`): without it a timed wait there ends on the
//! 15.6 ms tick, which made `"midiout"` up to ~15 ms late in the probe.

#[cfg(target_os = "windows")]
use log::debug;
use log::warn;
#[cfg(target_os = "macos")]
use mach2::kern_return::KERN_SUCCESS;
#[cfg(target_os = "macos")]
use mach2::mach_init::mach_thread_self;
#[cfg(target_os = "macos")]
use mach2::mach_time::{mach_timebase_info, mach_timebase_info_data_t};
#[cfg(target_os = "macos")]
use mach2::thread_policy::{
    THREAD_TIME_CONSTRAINT_POLICY, THREAD_TIME_CONSTRAINT_POLICY_COUNT, thread_policy_set,
    thread_policy_t, thread_time_constraint_policy,
};

#[cfg(target_os = "linux")]
use libc::{SCHED_FIFO, pthread_self, pthread_setschedparam, sched_param};

#[cfg(any(target_os = "linux", target_os = "windows"))]
use std::io::Error;
#[cfg(target_os = "windows")]
use std::iter::once;
#[cfg(target_os = "windows")]
use windows_sys::Win32::Media::{TIMERR_NOERROR, timeBeginPeriod};
#[cfg(target_os = "windows")]
use windows_sys::Win32::System::Threading::{
    AvSetMmThreadCharacteristicsW, GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION, PROCESS_POWER_THROTTLING_STATE,
    ProcessPowerThrottling, SetProcessInformation,
};

/// How a refusal's `warn!` line starts; the timing probe looks for it to
/// report whether each thread got its priority.
pub(crate) const PRIORITY_REFUSED: &str = "timing priority refused";

/// A timing thread's time-constraint request, in nanoseconds. Each caller
/// builds its own beside the constants it is derived from (`core/timer.rs`,
/// `core/threads/midi_output.rs`). Only macOS reads it; Linux and Windows
/// have no per-thread budget to give.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct TimeConstraint {
    /// How often the thread wants to run; 0 for a thread with no period.
    pub(crate) period: u64,
    /// How much CPU it needs in each run, its spin tail included. A thread
    /// that runs past this without blocking is demoted to normal priority
    /// until it blocks, so a runaway can't starve the machine. macOS accepts
    /// 50 µs to 50 ms.
    pub(crate) computation: u64,
    /// How soon after waking that computation must be done; at least the
    /// computation, and at most the period when there is one.
    pub(crate) constraint: u64,
}

/// Raises the calling thread's priority for its timing role, best effort.
pub(crate) fn raise_timing_priority(wanted: TimeConstraint) {
    debug_assert!(
        (50_000..=50_000_000).contains(&wanted.computation)
            && wanted.computation <= wanted.constraint
            && (wanted.period == 0 || wanted.constraint <= wanted.period),
        "time constraint out of range"
    );
    if let Err(e) = raise(wanted) {
        warn!("{PRIORITY_REFUSED}: {e}");
    }
}

/// macOS: the time-constraint policy.
#[cfg(target_os = "macos")]
fn raise(wanted: TimeConstraint) -> Result<(), String> {
    let mut info = mach_timebase_info_data_t { numer: 0, denom: 0 };
    unsafe { mach_timebase_info(&mut info) };
    let to_mach = |ns| nanos_to_mach(ns, info.numer, info.denom);
    let mut policy = thread_time_constraint_policy {
        period: to_mach(wanted.period),
        computation: to_mach(wanted.computation),
        constraint: to_mach(wanted.constraint),
        preemptible: 1,
    };
    let result = unsafe {
        thread_policy_set(
            mach_thread_self(),
            THREAD_TIME_CONSTRAINT_POLICY,
            (&mut policy as *mut thread_time_constraint_policy).cast() as thread_policy_t,
            THREAD_TIME_CONSTRAINT_POLICY_COUNT,
        )
    };
    if result == KERN_SUCCESS {
        Ok(())
    } else {
        Err(format!("thread_policy_set returned {result}"))
    }
}

/// Linux: `SCHED_FIFO`, when `RLIMIT_RTPRIO` allows.
#[cfg(target_os = "linux")]
fn raise(_wanted: TimeConstraint) -> Result<(), String> {
    // Low in the 1–99 range, under audio servers' own threads; rtkit's
    // default ceiling is 20.
    let param = sched_param { sched_priority: 10 };
    let result = unsafe { pthread_setschedparam(pthread_self(), SCHED_FIFO, &param) };
    if result == 0 {
        Ok(())
    } else {
        Err(format!(
            "pthread_setschedparam: {}",
            Error::from_raw_os_error(result)
        ))
    }
}

/// Windows: MMCSS's "Pro Audio" task.
#[cfg(target_os = "windows")]
fn raise(_wanted: TimeConstraint) -> Result<(), String> {
    let task: Vec<u16> = "Pro Audio".encode_utf16().chain(once(0)).collect();
    let mut task_index = 0u32;
    // The handle would revert the thread on exit; these threads never exit.
    let handle = unsafe { AvSetMmThreadCharacteristicsW(task.as_ptr(), &mut task_index) };
    if handle.is_null() {
        Err(format!(
            "AvSetMmThreadCharacteristicsW failed: {}",
            Error::last_os_error()
        ))
    } else {
        Ok(())
    }
}

/// Windows: asks for a 1 ms system timer for the rest of the process, best
/// effort, before any timing thread starts. Since Windows 10 2004 the
/// resolution is per process, so another app's request doesn't help; and a
/// timed wait (`select!`'s timeout, a condvar) ends on the timer tick, 15.6 ms
/// by default (`260-porting.md` § What's left to measure). Never undone: it
/// lasts until the process exits.
///
/// Windows 11 ignores the request while the process's window is minimised or
/// hidden, unless the process opts out of that, which it does first. Windows
/// 10 has no such rule and refuses the opt-out, so that refusal is only a
/// `debug!`.
#[cfg(target_os = "windows")]
pub(crate) fn request_fine_timer() {
    // The mask names the rule; a state of 0 turns it off.
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: 0,
    };
    let opted_out = unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&state as *const PROCESS_POWER_THROTTLING_STATE).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    };
    if opted_out == 0 {
        debug!(
            "hidden-window timer rule not opted out of: {}",
            Error::last_os_error()
        );
    }
    let result = unsafe { timeBeginPeriod(1) };
    if result != TIMERR_NOERROR {
        warn!(
            "1 ms system timer refused (timeBeginPeriod returned {result}): \
             MIDI Out may be up to ~15 ms late"
        );
    }
}

/// Anywhere else: nothing to ask for.
#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn raise(_wanted: TimeConstraint) -> Result<(), String> {
    Ok(())
}

/// Converts nanoseconds into mach absolute time units using the timebase
/// ratio `numer/denom` (`ns = mach * numer / denom`), in one rational step:
/// computing `numer/denom` first truncates Apple Silicon's 125/3 to 41.
#[cfg(target_os = "macos")]
fn nanos_to_mach(ns: u64, numer: u32, denom: u32) -> u32 {
    if numer == 0 {
        return ns as u32;
    }
    ((u128::from(ns) * u128::from(denom)) / u128::from(numer)) as u32
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn nanos_to_mach_apple_silicon_timebase_is_not_truncated() {
        // 125/3: a true 1 ms is 1_000_000 * 3 / 125 = 24_000 units, where
        // dividing 125/3 first would give 1_000_000 / 41 = 24_390.
        assert_eq!(nanos_to_mach(1_000_000, 125, 3), 24_000);
    }

    #[test]
    fn nanos_to_mach_identity_timebase_is_unchanged() {
        // Intel Macs report 1/1.
        assert_eq!(nanos_to_mach(1_000_000, 1, 1), 1_000_000);
    }

    #[test]
    fn nanos_to_mach_zero_numer_falls_back_to_nanoseconds() {
        assert_eq!(nanos_to_mach(1_000_000, 0, 0), 1_000_000);
    }
}
