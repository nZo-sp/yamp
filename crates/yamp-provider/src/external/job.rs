//! Windows: a Job Object holding one provider process and everything it starts, so a kill
//! reaches the whole tree, as the process group does on Unix (spec 044 E10).
//!
//! The only unsafe code in the crate: Win32 calls, each block with a `SAFETY` comment.
#![allow(unsafe_code)]

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};

use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};

/// A job with `KILL_ON_JOB_CLOSE`: dropping it kills every process still in it.
pub(super) struct Job(OwnedHandle);

impl Job {
    /// Creates a job and puts `process` in it; the processes it starts from then on join
    /// the job too.
    pub fn assign(process: RawHandle) -> io::Result<Self> {
        // SAFETY: plain Win32 calls. The job handle is checked, then owned (closed once);
        // `info` outlives the call that reads it; `process` is a live process handle
        // owned by the caller.
        unsafe {
            let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = Self(OwnedHandle::from_raw_handle(raw));
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
            let info = (&raw const info).cast();
            if SetInformationJobObject(raw, JobObjectExtendedLimitInformation, info, size) == 0
                || AssignProcessToJobObject(raw, process) == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }
    }

    /// Kills every process in the job now.
    pub fn kill(&self) {
        // SAFETY: the handle is open while `self` lives.
        unsafe {
            TerminateJobObject(self.0.as_raw_handle(), 1);
        }
    }
}
