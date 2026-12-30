use whixpi_core::Result;

#[cfg(windows)]
mod imp {
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use std::sync::atomic::{AtomicBool, Ordering};

    use whixpi_core::{Result, WhixpiError};
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_ABANDONED, WAIT_FAILED,
        WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::System::ErrorReporting::{
        WER_FAULT_REPORTING_FLAG_NOHEAP, WerSetFlags,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
    };
    use windows_sys::Win32::System::Power::{
        PowerClearRequest, PowerCreateRequest, PowerRequestExecutionRequired, PowerSetRequest,
    };
    use windows_sys::Win32::System::Threading::{
        CreateMutexW, POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
        ReleaseMutex, WaitForSingleObject,
    };

    // Win32 SDK winnt.h: #define POWER_REQUEST_CONTEXT_VERSION 0
    const POWER_REQUEST_CONTEXT_VERSION: u32 = 0;

    const ENGINE_GPU_LOCK_NAME: &str = r"Local\WhixpiEngineGpuLock";
    static IN_PROCESS_ENGINE_LOCK: AtomicBool = AtomicBool::new(false);

    fn to_wide_null(value: &str) -> Vec<u16> {
        OsStr::new(value)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn platform_last_error(op: &str) -> WhixpiError {
        let err = io::Error::last_os_error();
        WhixpiError::Platform(format!("{op} failed: {err}"))
    }

    #[allow(unsafe_code)]
    pub fn harden_process_startup() -> Result<()> {
        // SAFETY: SetDefaultDllDirectories takes a pure bitmask of documented
        // LOAD_LIBRARY_SEARCH_* constants and modifies the current process DLL search order.
        let dll_ok = unsafe {
            SetDefaultDllDirectories(
                LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if dll_ok == 0 {
            return Err(platform_last_error("SetDefaultDllDirectories"));
        }

        // SAFETY: WerSetFlags takes a pure bitmask of documented WER_FAULT_REPORTING_FLAG_*
        // constants for the current process and returns an HRESULT (negative indicates failure).
        let hr = unsafe { WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP) };
        if hr < 0 {
            return Err(WhixpiError::Platform(format!(
                "WerSetFlags failed with HRESULT 0x{:08x}",
                hr as u32
            )));
        }

        Ok(())
    }

    pub struct ExecutionKeepAwake {
        handle: isize,
    }

    impl std::fmt::Debug for ExecutionKeepAwake {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("ExecutionKeepAwake").finish_non_exhaustive()
        }
    }

    impl ExecutionKeepAwake {
        #[allow(unsafe_code)]
        pub fn acquire(reason: &str) -> Result<Self> {
            let mut wide_reason = to_wide_null(reason);
            let context = REASON_CONTEXT {
                Version: POWER_REQUEST_CONTEXT_VERSION,
                Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
                Reason: REASON_CONTEXT_0 {
                    SimpleReasonString: wide_reason.as_mut_ptr(),
                },
            };

            // SAFETY: `context` and `wide_reason` remain valid and alive for the entire
            // synchronous PowerCreateRequest call; the returned handle is validated before use.
            let handle = unsafe { PowerCreateRequest(&context) };
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                return Err(platform_last_error("PowerCreateRequest"));
            }

            // SAFETY: `handle` is a valid power request handle created by PowerCreateRequest above.
            let set_ok = unsafe { PowerSetRequest(handle, PowerRequestExecutionRequired) };
            if set_ok == 0 {
                let err = platform_last_error("PowerSetRequest");
                // SAFETY: `handle` is valid and owned exclusively here; we close it on error.
                unsafe {
                    let _ = CloseHandle(handle);
                }
                return Err(err);
            }

            Ok(Self {
                handle: handle as isize,
            })
        }
    }

    impl Drop for ExecutionKeepAwake {
        #[allow(unsafe_code)]
        fn drop(&mut self) {
            let handle = self.handle as HANDLE;
            if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
                // SAFETY: `handle` was successfully acquired and activated in `acquire`,
                // and Drop runs exactly once.
                unsafe {
                    let _ = PowerClearRequest(handle, PowerRequestExecutionRequired);
                    let _ = CloseHandle(handle);
                }
            }
        }
    }

    /// Holds the named Win32 GPU/engine mutex on the acquiring thread.
    /// Intentionally `!Send` and `!Sync` because Win32 `ReleaseMutex` has thread affinity.
    pub struct EngineMutexGuard {
        handle: HANDLE,
        abandoned: bool,
    }

    impl std::fmt::Debug for EngineMutexGuard {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("EngineMutexGuard")
                .field("abandoned", &self.abandoned)
                .finish_non_exhaustive()
        }
    }

    impl EngineMutexGuard {
        pub fn try_acquire() -> Result<Self> {
            Self::try_acquire_named(ENGINE_GPU_LOCK_NAME)
        }

        #[must_use]
        pub const fn was_abandoned(&self) -> bool {
            self.abandoned
        }

        #[allow(unsafe_code)]
        pub(crate) fn try_acquire_named(name: &str) -> Result<Self> {
            // Win32 mutexes are re-entrant on the owning thread; guard in-process acquisition
            // first so a second call on the same thread also fails immediately with EngineBusy.
            if IN_PROCESS_ENGINE_LOCK
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_err()
            {
                return Err(WhixpiError::EngineBusy);
            }

            let wide_name = to_wide_null(name);
            // SAFETY: `wide_name` is a valid NUL-terminated UTF-16 string; null security
            // attributes use the default descriptor, and bInitialOwner=0 defers ownership to WaitForSingleObject.
            let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide_name.as_ptr()) };
            if handle.is_null() {
                let err = platform_last_error("CreateMutexW");
                IN_PROCESS_ENGINE_LOCK.store(false, Ordering::Release);
                return Err(err);
            }

            // SAFETY: `handle` is a valid mutex handle returned by CreateMutexW.
            let wait_rc = unsafe { WaitForSingleObject(handle, 0) };
            match wait_rc {
                WAIT_OBJECT_0 => Ok(Self {
                    handle,
                    abandoned: false,
                }),
                WAIT_ABANDONED => Ok(Self {
                    handle,
                    abandoned: true,
                }),
                WAIT_TIMEOUT => {
                    // SAFETY: `handle` is valid and we do not own the mutex, so only close it.
                    unsafe {
                        let _ = CloseHandle(handle);
                    }
                    IN_PROCESS_ENGINE_LOCK.store(false, Ordering::Release);
                    Err(WhixpiError::EngineBusy)
                }
                WAIT_FAILED => {
                    let code = unsafe { GetLastError() };
                    // SAFETY: `handle` is valid and we close it on error.
                    unsafe {
                        let _ = CloseHandle(handle);
                    }
                    IN_PROCESS_ENGINE_LOCK.store(false, Ordering::Release);
                    Err(WhixpiError::Platform(format!(
                        "WaitForSingleObject failed with Win32 error {code}"
                    )))
                }
                other => {
                    // SAFETY: `handle` is valid and we close it on unexpected status.
                    unsafe {
                        let _ = CloseHandle(handle);
                    }
                    IN_PROCESS_ENGINE_LOCK.store(false, Ordering::Release);
                    Err(WhixpiError::Platform(format!(
                        "WaitForSingleObject returned unexpected status {other}"
                    )))
                }
            }
        }
    }

    impl Drop for EngineMutexGuard {
        #[allow(unsafe_code)]
        fn drop(&mut self) {
            if !self.handle.is_null() {
                // SAFETY: This guard is `!Send`/`!Sync` and was only constructed when the
                // current thread successfully obtained mutex ownership (`WAIT_OBJECT_0` or `WAIT_ABANDONED`).
                unsafe {
                    let _ = ReleaseMutex(self.handle);
                    let _ = CloseHandle(self.handle);
                }
            }
            IN_PROCESS_ENGINE_LOCK.store(false, Ordering::Release);
        }
    }

    pub struct ChildJobObject {
        handle: isize,
    }

    impl std::fmt::Debug for ChildJobObject {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("ChildJobObject").finish_non_exhaustive()
        }
    }

    impl ChildJobObject {
        #[allow(unsafe_code)]
        pub fn new() -> Result<Self> {
            // SAFETY: Null security attributes and null name create an anonymous job object.
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return Err(platform_last_error("CreateJobObjectW"));
            }

            // SAFETY: JOBOBJECT_EXTENDED_LIMIT_INFORMATION is a plain-old-data C struct
            // of integers and counters where all-zero bytes is a valid initial state.
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

            let info_size =
                u32::try_from(std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                    .map_err(|_| {
                        WhixpiError::Platform("job info struct size overflow".to_string())
                    })?;

            // SAFETY: `handle` is a valid job object handle and `info` is properly initialized
            // and lives for the full duration of the synchronous call.
            let ok = unsafe {
                SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&info).cast(),
                    info_size,
                )
            };
            if ok == 0 {
                let err = platform_last_error("SetInformationJobObject");
                // SAFETY: `handle` is valid and owned exclusively here; close on failure.
                unsafe {
                    let _ = CloseHandle(handle);
                }
                return Err(err);
            }

            Ok(Self {
                handle: handle as isize,
            })
        }

        #[allow(unsafe_code)]
        pub fn assign_process(&self, child: &std::process::Child) -> Result<()> {
            let job_handle = self.handle as HANDLE;
            let process_handle = child.as_raw_handle() as HANDLE;
            // SAFETY: `job_handle` is owned by `self` and valid; `process_handle` is borrowed
            // from the live `std::process::Child` for the synchronous call.
            let ok = unsafe { AssignProcessToJobObject(job_handle, process_handle) };
            if ok == 0 {
                return Err(platform_last_error("AssignProcessToJobObject"));
            }
            Ok(())
        }
    }

    impl Drop for ChildJobObject {
        #[allow(unsafe_code)]
        fn drop(&mut self) {
            let handle = self.handle as HANDLE;
            if !handle.is_null() {
                // SAFETY: `handle` is owned exclusively by this struct and closed once in Drop.
                unsafe {
                    let _ = CloseHandle(handle);
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};

    use whixpi_core::{Result, WhixpiError};

    static ENGINE_LOCKED: AtomicBool = AtomicBool::new(false);

    pub fn harden_process_startup() -> Result<()> {
        Ok(())
    }

    #[derive(Debug)]
    pub struct ExecutionKeepAwake;

    impl ExecutionKeepAwake {
        pub fn acquire(_reason: &str) -> Result<Self> {
            Ok(Self)
        }
    }

    impl Drop for ExecutionKeepAwake {
        fn drop(&mut self) {}
    }

    #[derive(Debug)]
    pub struct EngineMutexGuard {
        _private: (),
    }

    impl EngineMutexGuard {
        pub fn try_acquire() -> Result<Self> {
            if ENGINE_LOCKED
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                Ok(Self { _private: () })
            } else {
                Err(WhixpiError::EngineBusy)
            }
        }

        #[must_use]
        pub const fn was_abandoned(&self) -> bool {
            false
        }
    }

    impl Drop for EngineMutexGuard {
        fn drop(&mut self) {
            ENGINE_LOCKED.store(false, Ordering::Release);
        }
    }

    #[derive(Debug)]
    pub struct ChildJobObject;

    impl ChildJobObject {
        pub fn new() -> Result<Self> {
            Ok(Self)
        }

        pub fn assign_process(&self, _child: &std::process::Child) -> Result<()> {
            Ok(())
        }
    }

    impl Drop for ChildJobObject {
        fn drop(&mut self) {}
    }
}

pub use imp::{ChildJobObject, EngineMutexGuard, ExecutionKeepAwake};

pub fn harden_process_startup() -> Result<()> {
    imp::harden_process_startup()
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_ENGINE_LOCK_SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn harden_startup_succeeds() -> std::result::Result<(), Box<dyn std::error::Error>> {
        harden_process_startup()?;
        Ok(())
    }

    #[test]
    fn engine_mutex_blocks_same_thread_reentrancy()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let _serial = TEST_ENGINE_LOCK_SERIAL
            .lock()
            .map_err(|_| "test mutex poisoned")?;
        #[cfg(windows)]
        {
            let lock_name = format!(r"Local\WhixpiUnitTestReentrant_{}", std::process::id());
            let guard = imp::EngineMutexGuard::try_acquire_named(&lock_name)?;
            let second = imp::EngineMutexGuard::try_acquire_named(&lock_name);
            assert!(matches!(second, Err(whixpi_core::WhixpiError::EngineBusy)));
            drop(guard);
            let _guard2 = imp::EngineMutexGuard::try_acquire_named(&lock_name)?;
        }
        #[cfg(not(windows))]
        {
            let guard = EngineMutexGuard::try_acquire()?;
            let second = EngineMutexGuard::try_acquire();
            assert!(matches!(second, Err(whixpi_core::WhixpiError::EngineBusy)));
            drop(guard);
            let _guard2 = EngineMutexGuard::try_acquire()?;
        }
        Ok(())
    }

    #[test]
    fn engine_mutex_blocks_second_thread() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let _serial = TEST_ENGINE_LOCK_SERIAL
            .lock()
            .map_err(|_| "test mutex poisoned")?;
        #[cfg(windows)]
        {
            let lock_name = format!(r"Local\WhixpiUnitTestLock_{}", std::process::id());
            let guard = imp::EngineMutexGuard::try_acquire_named(&lock_name)?;
            let name_clone = lock_name.clone();
            let handle = std::thread::spawn(move || {
                matches!(
                    imp::EngineMutexGuard::try_acquire_named(&name_clone),
                    Err(whixpi_core::WhixpiError::EngineBusy)
                )
            });
            let blocked = handle
                .join()
                .map_err(|_| "second thread panicked while acquiring mutex")?;
            assert!(blocked);
            drop(guard);

            // After releasing, another thread can acquire cleanly.
            let handle2 = std::thread::spawn(move || {
                imp::EngineMutexGuard::try_acquire_named(&lock_name).is_ok()
            });
            let acquired_after_drop = handle2
                .join()
                .map_err(|_| "third thread panicked while acquiring mutex")?;
            assert!(acquired_after_drop);
        }
        #[cfg(not(windows))]
        {
            let guard = EngineMutexGuard::try_acquire()?;
            let res = EngineMutexGuard::try_acquire();
            assert!(matches!(res, Err(whixpi_core::WhixpiError::EngineBusy)));
            drop(guard);
            let _guard2 = EngineMutexGuard::try_acquire()?;
        }
        Ok(())
    }

    #[test]
    fn child_job_object_creates_cleanly() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let _job = ChildJobObject::new()?;
        Ok(())
    }
}
