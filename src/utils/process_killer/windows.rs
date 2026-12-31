use anyhow::{Context, anyhow, bail};
use std::{mem::size_of, thread};
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_ACCESS_DENIED, ERROR_NOT_ALL_ASSIGNED, FILETIME, GetLastError,
            HANDLE, LUID, SetLastError, WIN32_ERROR,
        },
        Security::{
            AdjustTokenPrivileges, CheckTokenMembership, CreateWellKnownSid, DuplicateTokenEx,
            GetTokenInformation, LookupPrivilegeValueW, PSID, RevertToSelf, SE_DEBUG_NAME,
            SE_PRIVILEGE_ENABLED, SECURITY_MAX_SID_SIZE, SecurityImpersonation,
            TOKEN_ADJUST_PRIVILEGES, TOKEN_DUPLICATE, TOKEN_ELEVATION, TOKEN_IMPERSONATE,
            TOKEN_PRIVILEGES, TOKEN_QUERY, TokenElevation, TokenImpersonation,
            WinBuiltinAdministratorsSid,
        },
        System::Threading::{
            GetCurrentProcess, GetProcessTimes, OpenProcess, OpenProcessToken,
            PROCESS_ACCESS_RIGHTS, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
            SetThreadToken, TerminateProcess,
        },
    },
    core::{BOOL, HRESULT},
};

use crate::collection::processes::Pid;

#[derive(Debug)]
struct Handle(HANDLE);

// SAFETY: Windows process handles are process-wide kernel handles. This wrapper uniquely
// owns the handle, and its Windows API operations can run on any thread.
unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: This handle is owned by this wrapper.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[derive(Debug)]
pub(crate) struct Process(Handle);

impl Process {
    fn open(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> windows::core::Result<Process> {
        // SAFETY: The requested access and PID are passed to the Windows API.
        let process = unsafe { OpenProcess(access, false, pid)? };
        Ok(Process(Handle(process)))
    }

    fn creation_time(&self) -> anyhow::Result<u64> {
        let mut creation_time = FILETIME::default();
        let mut exit_time = FILETIME::default();
        let mut kernel_time = FILETIME::default();
        let mut user_time = FILETIME::default();

        // SAFETY: The handle is valid, and each output points to a writable FILETIME.
        unsafe {
            GetProcessTimes(
                self.0.0,
                &mut creation_time,
                &mut exit_time,
                &mut kernel_time,
                &mut user_time,
            )
            .context("could not read process creation time")?
        };

        Ok(
            (u64::from(creation_time.dwHighDateTime) << 32)
                | u64::from(creation_time.dwLowDateTime),
        )
    }

    fn kill(self, expected_creation_time: u64) -> anyhow::Result<()> {
        if self.creation_time()? != expected_creation_time {
            bail!("the process ID was reused after the confirmation dialog opened.");
        }

        // SAFETY: The owned handle was opened with PROCESS_TERMINATE.
        unsafe {
            TerminateProcess(self.0.0, 1).context("process may have already been terminated.")?
        };

        Ok(())
    }
}

fn ensure_elevated_admin(token: HANDLE) -> anyhow::Result<()> {
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned_length = 0;

    // SAFETY: elevation and returned_length are writable output buffers of the correct size.
    unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned_length,
        )
        .context("could not check the current token elevation")?
    };

    let mut admin_sid = [0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut sid_size = admin_sid.len() as u32;
    let sid = PSID(admin_sid.as_mut_ptr().cast());

    // SAFETY: admin_sid has the maximum documented SID size.
    unsafe {
        CreateWellKnownSid(WinBuiltinAdministratorsSid, None, Some(sid), &mut sid_size)
            .context("could not create the admin group SID")?
    };

    let mut is_admin = BOOL(0);

    // SAFETY: This worker thread is not impersonating yet, so None checks its primary token.
    // The SID is valid, and is_admin is writable.
    unsafe {
        CheckTokenMembership(None, sid, &mut is_admin)
            .context("could not check admin group membership")?
    };

    if elevation.TokenIsElevated == 0 || is_admin.0 == 0 {
        bail!("run bottom from an elevated admin context to modify this process");
    }

    Ok(())
}

fn enable_debug_privilege(token: HANDLE) -> anyhow::Result<()> {
    let mut privilege_luid = LUID::default();

    // SAFETY: privilege_luid is writable and SE_DEBUG_NAME is a valid privilege name.
    unsafe {
        LookupPrivilegeValueW(None, SE_DEBUG_NAME, &mut privilege_luid)
            .context("could not look up SeDebugPrivilege")?
    };

    let privileges = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [windows::Win32::Security::LUID_AND_ATTRIBUTES {
            Luid: privilege_luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };

    // AdjustTokenPrivileges can return a success when the token doesn't have the privilege.
    // Clear the last error first so ERROR_NOT_ALL_ASSIGNED is unambiguous.
    //
    // SAFETY: This only clears the calling thread's last-error value.
    unsafe { SetLastError(WIN32_ERROR(0)) };

    // SAFETY: token and privileges are valid, and no previous-state buffer is required
    // because this duplicated token is closed when the worker thread finishes.
    unsafe {
        AdjustTokenPrivileges(
            token,
            false,
            Some(&privileges),
            size_of::<TOKEN_PRIVILEGES>() as u32,
            None,
            None,
        )
        .context("could not enable SeDebugPrivilege")?
    };

    // SAFETY: GetLastError reads the status from the immediately preceding API call.
    if unsafe { GetLastError() } == ERROR_NOT_ALL_ASSIGNED {
        bail!("SeDebugPrivilege is not available in the current administrator token.");
    }

    Ok(())
}

fn open_process_with_debug_privilege(
    pid: u32, access: PROCESS_ACCESS_RIGHTS,
) -> anyhow::Result<Process> {
    thread::Builder::new()
        .name("bottom-process-open".into())
        .spawn(move || {
            let mut primary_token = HANDLE::default();
            // SAFETY: GetCurrentProcess returns a valid pseudo-handle, and primary_token is writable.
            unsafe {
                OpenProcessToken(
                    GetCurrentProcess(),
                    TOKEN_QUERY | TOKEN_DUPLICATE,
                    &mut primary_token,
                )
                .context("could not open the current process token")?
            };
            let primary_token = Handle(primary_token);

            ensure_elevated_admin(primary_token.0)?;

            let mut debug_token = HANDLE::default();
            // SAFETY: The source token is valid and the output is writable.
            unsafe {
                DuplicateTokenEx(
                    primary_token.0,
                    TOKEN_QUERY | TOKEN_ADJUST_PRIVILEGES | TOKEN_IMPERSONATE,
                    None,
                    SecurityImpersonation,
                    TokenImpersonation,
                    &mut debug_token,
                )
                .context("could not create a temporary impersonation token")?
            };
            let debug_token = Handle(debug_token);

            enable_debug_privilege(debug_token.0)?;

            // SAFETY: debug_token is a valid impersonation token.
            unsafe {
                SetThreadToken(None, Some(debug_token.0))
                    .context("could not set the temporary thread token")?
            };

            // SAFETY: The requested access is limited to this operation.
            let process = Process(Handle(unsafe { OpenProcess(access, false, pid)? }));

            // SAFETY: RevertToSelf removes the worker thread's temporary token.
            unsafe { RevertToSelf().context("could not remove the temporary thread token")? };

            Ok(process)
        })
        .context("could not start a temporary process-opening thread")?
        .join()
        .map_err(|_| anyhow!("the temporary process-opening thread panicked"))?
}

fn is_access_denied(error: &windows::core::Error) -> bool {
    error.code() == HRESULT::from_win32(ERROR_ACCESS_DENIED.0)
}

/// Captures the selected process instance before the confirmation dialog opens.
pub fn get_process_creation_time(pid: Pid) -> anyhow::Result<u64> {
    match Process::open(pid as u32, PROCESS_QUERY_LIMITED_INFORMATION) {
        Ok(process) => process.creation_time(),
        Err(error) if is_access_denied(&error) => {
            open_process_with_debug_privilege(pid as u32, PROCESS_QUERY_LIMITED_INFORMATION)
                .and_then(|process| process.creation_time())
        }
        Err(error) => Err(error.into()),
    }
}

/// Kills a process, given a PID, for Windows.
pub fn kill_process_given_pid(pid: Pid, expected_creation_time: u64) -> anyhow::Result<()> {
    let access = PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION;

    match Process::open(pid as u32, access) {
        Ok(process) => process.kill(expected_creation_time),
        Err(error) if is_access_denied(&error) => {
            open_process_with_debug_privilege(pid as u32, access)
                .and_then(|process| process.kill(expected_creation_time))
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command, Stdio};

    struct TestChild(Child);

    impl TestChild {
        fn spawn() -> Self {
            let executable = std::env::current_exe().expect("test executable path should exist");
            let child = Command::new(executable)
                .args(["wait_for_test_termination", "--nocapture"])
                .env("BOTTOM_TEST_PROCESS_KILLER_CHILD", "1")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("test child should start");
            Self(child)
        }
    }

    impl Drop for TestChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn wait_for_test_termination() {
        if std::env::var_os("BOTTOM_TEST_PROCESS_KILLER_CHILD").is_some() {
            loop {
                thread::park();
            }
        }
    }

    #[test]
    fn terminates_a_child_with_regular_process_access() {
        let mut child = TestChild::spawn();
        let pid = child.0.id() as Pid;
        let creation_time =
            get_process_creation_time(pid).expect("the test child creation time should be read");
        kill_process_given_pid(pid, creation_time).expect("the test child should be terminated");
        assert_eq!(
            child.0.wait().expect("the test child should exit").code(),
            Some(1)
        );
    }

    #[test]
    fn refuses_to_kill_when_creation_time_does_not_match() {
        let mut child = TestChild::spawn();
        let pid = child.0.id() as Pid;
        let creation_time =
            get_process_creation_time(pid).expect("the test child creation time should be read");

        let error = kill_process_given_pid(pid, creation_time ^ 1)
            .expect_err("a mismatched creation time should prevent termination");
        assert!(error.to_string().contains("process ID was reused"));
        assert!(
            child
                .0
                .try_wait()
                .expect("the test child status should be readable")
                .is_none(),
            "the child should still be running after the kill is rejected"
        );
    }

    #[test]
    fn debug_privilege_path_requires_an_elevated_administrator() {
        let mut child = TestChild::spawn();
        match open_process_with_debug_privilege(
            child.0.id(),
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
        ) {
            Ok(process) => {
                let creation_time = process
                    .creation_time()
                    .expect("the test child creation time should be readable");
                process
                    .kill(creation_time)
                    .expect("the test child should be terminated");
                assert_eq!(
                    child.0.wait().expect("the test child should exit").code(),
                    Some(1)
                );
            }
            Err(error)
                if error.to_string().contains("elevated admin context")
                    || error
                        .to_string()
                        .contains("SeDebugPrivilege is not available") => {}
            Err(error) => panic!("debug privilege path failed unexpectedly: {error}"),
        }
    }
}
