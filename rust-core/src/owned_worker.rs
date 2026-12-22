//! Own local inference workers for the lifetime of the app, even when the OS
//! exits the app without running the usual Rust child guards.

use std::{io, process::{Child, Command}};

pub(crate) fn spawn(command: &mut Command) -> io::Result<Child> {
    #[cfg(windows)]
    { windows::spawn(command) }
    #[cfg(not(windows))]
    { command.spawn() }
}

/// Stop further worker launches and terminate only this app's job members.
/// Called on final application exit, not when minimizing/closing to the tray.
pub fn shutdown() {
    #[cfg(windows)]
    windows::shutdown();
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{ffi::c_void, os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle}, ptr, sync::Mutex};

    type Handle = *mut c_void;
    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x2000;

    // Win32 JOBOBJECT_BASIC_LIMIT_INFORMATION / IO_COUNTERS /
    // JOBOBJECT_EXTENDED_LIMIT_INFORMATION from winnt.h.
    #[repr(C)]
    #[derive(Default)]
    struct BasicLimits {
        process_user_time: i64,
        job_user_time: i64,
        flags: u32,
        min_working_set: usize,
        max_working_set: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct ExtendedLimits {
        basic: BasicLimits,
        io_counters: [u64; 6],
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory: usize,
        peak_job_memory: usize,
    }

    #[cfg(target_pointer_width = "64")]
    const _: [(); 144] = [(); std::mem::size_of::<ExtendedLimits>()];
    #[cfg(target_pointer_width = "32")]
    const _: [(); 112] = [(); std::mem::size_of::<ExtendedLimits>()];

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> Handle;
        fn SetInformationJobObject(job: Handle, class: i32, info: *const c_void, len: u32) -> i32;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
    }

    struct Job(OwnedHandle);

    impl Job {
        fn new() -> io::Result<Self> {
            // Null attributes: non-inheritable handle. Null name: no lookup
            // or shared jobs between unrelated app instances.
            let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: CreateJobObjectW returned the only owned handle.
            let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
            let mut limits = ExtendedLimits::default();
            limits.basic.flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: the initialized repr(C) buffer lives for the API call.
            let set = unsafe {
                SetInformationJobObject(
                    handle.as_raw_handle(), JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                    (&limits as *const ExtendedLimits).cast(),
                    std::mem::size_of::<ExtendedLimits>() as u32,
                )
            };
            if set == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(handle))
        }

        fn spawn(&self, command: &mut Command) -> io::Result<Child> {
            let mut child = command.spawn()?;
            // Use this exact owned handle, not a PID: no PID reuse or unrelated
            // process can be killed or attached by this launch path.
            let assigned = unsafe {
                AssignProcessToJobObject(self.0.as_raw_handle(), child.as_raw_handle())
            };
            if assigned == 0 {
                let err = io::Error::last_os_error();
                // A tiny CLI may have already finished by the time we attach.
                // Keep its status/output; it cannot remain resident.
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return Ok(child);
                }
                // Refuse to run a long-lived worker outside the job.
                if child.kill().is_ok() { let _ = child.wait(); }
                return Err(err);
            }
            Ok(child)
        }
    }

    enum State {
        New,
        Active(Job),
        Exiting,
    }
    static STATE: Mutex<State> = Mutex::new(State::New);

    pub(super) fn spawn(command: &mut Command) -> io::Result<Child> {
        let mut state = STATE.lock().map_err(|_| io::Error::other("Local worker ownership unavailable"))?;
        if matches!(*state, State::New) {
            *state = State::Active(Job::new()?);
        }
        match &*state {
            State::Active(job) => job.spawn(command),
            _ => Err(io::Error::new(io::ErrorKind::Interrupted, "App is exiting")),
        }
    }

    pub(super) fn shutdown() {
        let mut state = STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        // Dropping the sole handle terminates the job and its descendants.
        // On abrupt exit Windows closes this handle itself.
        *state = State::Exiting;
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn closing_job_terminates_only_the_owned_worker() {
            let job = Job::new().expect("Windows Job Object");
            use std::{io::{BufRead,BufReader}, process::Stdio,time::{Duration,Instant}};
            #[link(name="kernel32")]
            extern "system"{fn IsProcessInJob(process:Handle,job:Handle,result:*mut i32)->i32;}
            let mut worker = job.spawn(
                Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "owned_worker::windows::tests::wait_in_worker", "--nocapture"])
                    .env("SOULBOT_TEST_WAIT_IN_WORKER", "1").stdout(Stdio::piped())
            ).expect("assign test child");
            let mut member=0;
            assert_ne!(unsafe{IsProcessInJob(worker.as_raw_handle(),job.0.as_raw_handle(),&mut member)},0);
            assert_ne!(member,0,"worker is in the scoped job");
            let pipe=worker.stdout.take().unwrap();
            let (send,recv)=std::sync::mpsc::channel();
            let reader=std::thread::spawn(move||{
                for line in BufReader::new(pipe).lines().map_while(Result::ok){
                    if line.contains("SOULBOT_TEST_WORKER_READY"){let _=send.send(());break;}
                }
            });
            recv.recv_timeout(Duration::from_secs(5)).expect("child actually reached long-running test");
            assert!(worker.try_wait().unwrap().is_none());
            let start=Instant::now();drop(job);
            let status=loop{
                if let Some(status)=worker.try_wait().unwrap(){break status;}
                if start.elapsed()>Duration::from_secs(5){let _=worker.kill();let _=worker.wait();panic!("scoped Job close did not terminate active worker");}
                std::thread::sleep(Duration::from_millis(10));
            };
            // Windows can return exit code zero when closing a kill-on-close
            // job. The synchronized long-running child ending promptly is the
            // invariant, not its platform-specific termination status.
            println!("job membership confirmed; elapsed={:?}, status={status}",start.elapsed());
            let _=reader.join();
        }

        #[test]
        fn wait_in_worker() {
            if std::env::var_os("SOULBOT_TEST_WAIT_IN_WORKER").is_some() {
                use std::io::Write;
                println!("SOULBOT_TEST_WORKER_READY");
                std::io::stdout().flush().unwrap();
                std::thread::sleep(std::time::Duration::from_secs(30));
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn unix_retains_child_pipes_and_status() {
        let child = super::spawn(std::process::Command::new("/bin/sh")
            .args(["-c", "printf ready; exit 7"])
            .stdout(std::process::Stdio::piped())).unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.stdout, b"ready");
        assert_eq!(out.status.code(), Some(7));
    }
}
