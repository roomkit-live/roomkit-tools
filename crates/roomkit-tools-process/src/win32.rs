//! Job objects, which hold a command and every process it starts.
//!
//! Windows has no process groups: a job object is what stops a command's
//! whole tree. This is the crate's only unsafe code on Windows: Win32 has no
//! safe interface. Each unsafe block calls it with arguments built just
//! before, and says why the call is sound.
#![expect(unsafe_code, reason = "Win32 has no safe interface")]

use std::io::{Error, Result};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::PathBuf;

use windows::Win32::Foundation::{
    ERROR_INVALID_PARAMETER, ERROR_MORE_DATA, HANDLE, STILL_ACTIVE, WIN32_ERROR,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicProcessIdList,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject,
};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, OpenThread, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, ResumeThread,
    THREAD_SUSPEND_RESUME,
};
use windows::core::{PCWSTR, PWSTR};

/// The exit code of a process stopped with its job. Windows has no signals:
/// this code, which no program is expected to return, tells a stop from an
/// exit. Bit 29 marks a code that is not the system's.
pub(crate) const STOPPED: u32 = 0xE052_4B54;

/// How many of a job's processes are looked at. A job with more has some that
/// is not a console host.
const LISTED: usize = 64;

/// A job object. While it is armed, closing it stops its processes, even when
/// the host ends without running a destructor.
pub(crate) struct Job(OwnedHandle);

/// `JOBOBJECT_BASIC_PROCESS_ID_LIST` with room for [`LISTED`] processes.
#[repr(C)]
struct Members {
    assigned: u32,
    listed: u32,
    ids: [usize; LISTED],
}

fn system(error: &windows::core::Error) -> Error {
    WIN32_ERROR::from_error(error).map_or_else(
        || Error::other(error.message()),
        |code| Error::from_raw_os_error(code.0.cast_signed()),
    )
}

/// Own a handle the system has just returned.
fn owned(handle: windows::core::Result<HANDLE>) -> Result<OwnedHandle> {
    let handle = handle.map_err(|error| system(&error))?;
    // SAFETY: the call returned a new handle, valid as it succeeded, that
    // nothing else owns; these handles are all closed with CloseHandle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle.0) })
}

fn borrowed(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

fn size_of_u32<T>() -> Result<u32> {
    u32::try_from(size_of::<T>()).map_err(Error::other)
}

impl Job {
    /// An empty job, armed.
    pub(crate) fn new() -> Result<Self> {
        // SAFETY: neither attributes nor a name are given, so nothing is read.
        let job = Self(owned(unsafe { CreateJobObjectW(None, PCWSTR::null()) })?);
        job.arm(true)?;
        Ok(job)
    }

    /// Whether closing the job stops its processes.
    pub(crate) fn arm(&self, armed: bool) -> Result<()> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        if armed {
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        }
        // SAFETY: the handle is a live job; the pointer and the size describe
        // `limits`, of the class's type, which the call only reads.
        unsafe {
            SetInformationJobObject(
                borrowed(&self.0),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_u32::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()?,
            )
        }
        .map_err(|error| system(&error))
    }

    /// Put `process` in the job. What it starts from then on is in it too.
    pub(crate) fn assign(&self, process: RawHandle) -> Result<()> {
        // SAFETY: both handles are live: the caller's child holds `process`.
        unsafe { AssignProcessToJobObject(borrowed(&self.0), HANDLE(process)) }
            .map_err(|error| system(&error))
    }

    /// Stop every process of the job, which then reports [`STOPPED`].
    pub(crate) fn stop(&self) -> Result<()> {
        // SAFETY: the handle is a live job, opened with every right on it.
        unsafe { TerminateJobObject(borrowed(&self.0), STOPPED) }.map_err(|error| system(&error))
    }

    /// Whether a process of the job still runs, besides the console host that
    /// Windows starts for a command without a window: it ends after the
    /// command. A job that cannot be read counts as running.
    pub(crate) fn running(&self) -> bool {
        let mut members = Members {
            assigned: 0,
            listed: 0,
            ids: [0; LISTED],
        };
        let Ok(size) = size_of_u32::<Members>() else {
            return true;
        };
        // SAFETY: the handle is a live job; the pointer and the size describe
        // `members`, laid out as the class's structure with a longer list,
        // whose every field is valid whatever integers are written.
        let read = unsafe {
            QueryInformationJobObject(
                Some(borrowed(&self.0)),
                JobObjectBasicProcessIdList,
                (&raw mut members).cast(),
                size,
                None,
            )
        };
        if let Err(error) = read {
            debug_assert_eq!(WIN32_ERROR::from_error(&error), Some(ERROR_MORE_DATA));
            return true;
        }
        let listed = usize::try_from(members.listed).unwrap_or(LISTED);
        members
            .ids
            .iter()
            .take(listed)
            .filter_map(|id| u32::try_from(*id).ok())
            .any(|id| !ended_or_console_host(id))
    }
}

/// Whether the process `id` ended meanwhile, or is a console host.
fn ended_or_console_host(id: u32) -> bool {
    // SAFETY: the call reads its arguments by value.
    let process = match owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) })
    {
        Ok(process) => process,
        Err(error) => {
            return error.raw_os_error() == Some(ERROR_INVALID_PARAMETER.0.cast_signed());
        }
    };
    let mut name = [0_u16; 1024];
    let mut length = 1024_u32;
    // SAFETY: the handle is live and has the right this query needs; `length`
    // is the size of `name`, which the call does not write past.
    let read = unsafe {
        QueryFullProcessImageNameW(
            borrowed(&process),
            PROCESS_NAME_WIN32,
            PWSTR(name.as_mut_ptr()),
            &raw mut length,
        )
    };
    // After the name, which a process that is ending may no longer have.
    if ended(&process) {
        return true;
    }
    let length = usize::try_from(length).unwrap_or_default();
    let (Ok(()), Some(name)) = (read, name.get(..length)) else {
        return false;
    };
    let name = PathBuf::from(String::from_utf16_lossy(name));
    name.file_name().is_some_and(|name| {
        name.eq_ignore_ascii_case("conhost.exe") || name.eq_ignore_ascii_case("openconsole.exe")
    })
}

/// Whether `process`, which can be queried, has an exit code.
fn ended(process: &OwnedHandle) -> bool {
    let mut code = 0;
    // SAFETY: the handle is live and has the right this query needs, and
    // `code` is written before the call returns.
    let read = unsafe { GetExitCodeProcess(borrowed(process), &raw mut code) };
    read.is_ok() && code != STILL_ACTIVE.0.cast_unsigned()
}

/// Let the process `id`, created suspended, run.
pub(crate) fn resume(id: u32) -> Result<()> {
    // SAFETY: the call reads its arguments by value.
    let threads = owned(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) })?;
    let mut entry = THREADENTRY32 {
        dwSize: size_of_u32::<THREADENTRY32>()?,
        ..THREADENTRY32::default()
    };
    let mut resumed = false;
    // SAFETY: the handle is a live snapshot of threads, and `entry` is of the
    // size it states, which the call writes within.
    let mut found = unsafe { Thread32First(borrowed(&threads), &raw mut entry) };
    while found.is_ok() {
        if entry.th32OwnerProcessID == id {
            // SAFETY: the call reads its arguments by value.
            let thread =
                owned(unsafe { OpenThread(THREAD_SUSPEND_RESUME, false, entry.th32ThreadID) })?;
            // SAFETY: the handle is live and has the right to resume.
            if unsafe { ResumeThread(borrowed(&thread)) } == u32::MAX {
                return Err(Error::last_os_error());
            }
            resumed = true;
        }
        // SAFETY: as for the first entry.
        found = unsafe { Thread32Next(borrowed(&threads), &raw mut entry) };
    }
    if resumed {
        Ok(())
    } else {
        Err(Error::other("the command has no thread to resume"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The host keeps a handle on its shell, so Windows still opens it.
    #[test]
    fn a_process_that_ended_is_told_from_one_that_runs() {
        let mut child = std::process::Command::new("cmd")
            .args(["/c", "set /p wait="])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        assert!(!ended_or_console_host(child.id()));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(ended_or_console_host(child.id()));
    }
}
