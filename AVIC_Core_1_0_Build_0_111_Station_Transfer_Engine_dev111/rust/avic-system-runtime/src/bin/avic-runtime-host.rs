//! Standalone AVIC Runtime Host process.
//!
//! Service managers own OS startup/restart policy. This executable owns the
//! Supervisor epoch, trusted Worker registry, authenticated Host Control
//! listener and all Worker process lifecycles.

use avic_system_runtime::host_control_runtime::HostControlRuntime;
use avic_system_runtime::worker_registry::WorkerRegistry;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::sync::atomic::AtomicPtr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

static SHUTDOWN: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static IS_WINDOWS_SERVICE: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static WINDOWS_SERVICE_HANDLE: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

#[derive(Debug)]
struct Arguments {
    values: BTreeMap<String, String>,
}

impl Arguments {
    fn parse() -> io::Result<Self> {
        let mut values = BTreeMap::new();
        let mut args = std::env::args().skip(1);
        while let Some(key) = args.next() {
            if key == "--help" || key == "-h" {
                print_help();
                std::process::exit(0);
            }
            if key == "--console" {
                continue;
            }
            if !key.starts_with("--") {
                return Err(invalid(format!("unexpected argument: {key}")));
            }
            let value = args
                .next()
                .ok_or_else(|| invalid(format!("missing value for {key}")))?;
            if values.insert(key.clone(), value).is_some() {
                return Err(invalid(format!("duplicate argument: {key}")));
            }
        }
        Ok(Self { values })
    }

    fn required(&self, key: &str) -> io::Result<&str> {
        self.values
            .get(key)
            .map(String::as_str)
            .ok_or_else(|| invalid(format!("required argument {key} is missing")))
    }

    fn path(&self, key: &str) -> io::Result<PathBuf> {
        let path = PathBuf::from(self.required(key)?);
        if !path.is_absolute() {
            return Err(invalid(format!("{key} must be an absolute path")));
        }
        Ok(path)
    }

    #[cfg(target_os = "linux")]
    fn number<T: std::str::FromStr>(&self, key: &str) -> io::Result<T> {
        self.required(key)?
            .parse()
            .map_err(|_| invalid(format!("{key} has an invalid number")))
    }
}

fn print_help() {
    println!(
        "AVIC Runtime Host\n\
         Required: --config PATH --config-sha256 HEX --state-dir PATH --runtime-dir PATH --installation-id ID\n\
         Linux:    --core-uid UID --core-gid GID\n\
         Windows:  --host-sid SID --core-sid SID\n\
         Host Control v1 is read-only; v2 is DriverInstance-scoped. This binary is control-only: provisioning dependencies are not configured, so DriverInstance start is unavailable."
    );
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

fn main() {
    #[cfg(windows)]
    let result = if std::env::args().any(|arg| arg == "--console") {
        run()
    } else {
        run_as_windows_service()
    };
    #[cfg(not(windows))]
    let result = run();

    if let Err(error) = result {
        eprintln!("AVIC Runtime Host startup/runtime failure: {error}");
        std::process::exit(1);
    }
}

fn run() -> io::Result<()> {
    let args = Arguments::parse()?;
    install_shutdown_handler()?;

    let config_path = args.path("--config")?;
    let state_dir = args.path("--state-dir")?;
    let runtime_dir = args.path("--runtime-dir")?;
    let config_digest = args.required("--config-sha256")?;
    let _installation_id = args.required("--installation-id")?.to_owned();
    #[cfg(windows)]
    let host_sid = args.required("--host-sid")?.to_owned();

    prepare_private_directory(&state_dir, {
        #[cfg(windows)]
        {
            Some(host_sid.as_str())
        }
        #[cfg(not(windows))]
        {
            None
        }
    })?;
    prepare_private_directory(&runtime_dir, {
        #[cfg(windows)]
        {
            Some(host_sid.as_str())
        }
        #[cfg(not(windows))]
        {
            None
        }
    })?;
    #[cfg(windows)]
    let registry = WorkerRegistry::load_for_service(&config_path, config_digest, &host_sid)?;
    #[cfg(not(windows))]
    let registry = WorkerRegistry::load(&config_path, config_digest)?;
    eprintln!(
        "AVIC Runtime Host starting: registered_workers={} registry_digest_pinned=true",
        registry.len()
    );

    // Create the process shutdown signal before Supervisor startup so an
    // audit-journal failure can stop both the owner thread and IPC listener.
    let bridge = ShutdownBridge::start()?;
    let shutdown = bridge.shutdown.clone();
    let host = HostControlRuntime::start_production(&state_dir, registry, Arc::clone(&shutdown))?;
    let client = host.client();

    #[cfg(target_os = "linux")]
    let result = {
        use avic_system_runtime::host_control_uds::{
            UdsHostControlConfig, UdsHostControlServer, UdsPeerCredentials,
        };
        use std::os::unix::fs::MetadataExt;
        let core_uid: u32 = args.number("--core-uid")?;
        let core_gid: u32 = args.number("--core-gid")?;
        let host_uid = unsafe { libc::geteuid() };
        let metadata = std::fs::symlink_metadata(&runtime_dir)?;
        if metadata.uid() != host_uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "runtime directory owner does not match Host UID",
            ));
        }
        let server = UdsHostControlServer::bind(UdsHostControlConfig {
            socket_path: runtime_dir.join("runtime-host.sock"),
            host_uid,
            allowed_peers: vec![UdsPeerCredentials {
                uid: core_uid,
                gid: core_gid,
            }],
            connection_workers: 4,
            request_timeout: std::time::Duration::from_secs(5),
        })?;
        eprintln!("AVIC Runtime Host control endpoint ready: transport=linux-uds; driver_instance_provisioning=disabled");
        mark_windows_service_running()?;
        server.run(client, shutdown.clone())
    };

    #[cfg(windows)]
    let result = {
        use avic_system_runtime::host_control_named_pipe::{
            NamedPipeHostControlConfig, NamedPipeHostControlServer,
        };
        let core_sid = args.required("--core-sid")?.to_owned();
        let server = NamedPipeHostControlServer::bind(NamedPipeHostControlConfig {
            pipe_name: format!(r"\\.\pipe\avic-runtime-host-{_installation_id}"),
            host_sid,
            allowed_client_sids: vec![core_sid],
            connection_workers: 4,
            request_timeout: std::time::Duration::from_secs(5),
        })?;
        eprintln!("AVIC Runtime Host control endpoint ready: transport=windows-named-pipe; driver_instance_provisioning=disabled");
        mark_windows_service_running()?;
        server.run(client, shutdown.clone())
    };

    #[cfg(not(any(target_os = "linux", windows)))]
    let result: io::Result<()> = Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "AVIC Runtime Host currently supports Linux and Windows only",
    ));

    // A watchdog journal failure requests transport shutdown without an OS
    // stop signal. Return a failure so systemd/SCM can apply restart policy.
    let result = result.and_then(|()| {
        if shutdown.load(Ordering::Acquire) && !SHUTDOWN.load(Ordering::Acquire) {
            Err(io::Error::other(
                "watchdog audit journal failed; Host stopped fail-closed",
            ))
        } else {
            Ok(())
        }
    });
    drop(bridge);
    let shutdown_result = host
        .shutdown()
        .map_err(|_| io::Error::other("Supervisor owner thread panicked"));
    result.and(shutdown_result)
}

struct ShutdownBridge {
    shutdown: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl ShutdownBridge {
    fn start() -> io::Result<Self> {
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_shutdown = Arc::clone(&shutdown);
        let join = std::thread::Builder::new()
            .name("avic-runtime-host-signal".to_owned())
            .spawn(move || {
                while !SHUTDOWN.load(Ordering::Acquire) && !thread_shutdown.load(Ordering::Acquire)
                {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                if SHUTDOWN.load(Ordering::Acquire) {
                    thread_shutdown.store(true, Ordering::Release);
                }
            })?;
        Ok(Self {
            shutdown,
            join: Some(join),
        })
    }
}

impl Drop for ShutdownBridge {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn prepare_private_directory(path: &Path, service_sid: Option<&str>) -> io::Result<()> {
    std::fs::create_dir_all(path)?;
    let canonical = path.canonicalize()?;
    if canonical != path {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Host directory path must be canonical and must not traverse symlinks",
        ));
    }
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Host directory must be a real directory",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if metadata.uid() != unsafe { libc::geteuid() } {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Host directory owner mismatch",
            ));
        }
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(windows)]
    {
        let sid = service_sid.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Windows Host directory protection requires the configured service SID",
            )
        })?;
        avic_system_runtime::station_control_secret_store_windows::verify_host_object_acl(
            path, sid,
        )?;
    }
    #[cfg(not(windows))]
    let _ = service_sid;
    Ok(())
}

#[cfg(unix)]
fn install_shutdown_handler() -> io::Result<()> {
    extern "C" fn handle_signal(_: libc::c_int) {
        SHUTDOWN.store(true, Ordering::Release);
    }
    unsafe {
        if libc::signal(
            libc::SIGTERM,
            handle_signal as *const () as libc::sighandler_t,
        ) == libc::SIG_ERR
            || libc::signal(
                libc::SIGINT,
                handle_signal as *const () as libc::sighandler_t,
            ) == libc::SIG_ERR
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(windows)]
fn install_shutdown_handler() -> io::Result<()> {
    if IS_WINDOWS_SERVICE.load(Ordering::Acquire) {
        return Ok(());
    }
    unsafe extern "system" fn handle_console(_: u32) -> windows_sys::Win32::Foundation::BOOL {
        SHUTDOWN.store(true, Ordering::Release);
        1
    }
    let installed = unsafe {
        windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(handle_console), 1)
    };
    if installed == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(windows)]
fn run_as_windows_service() -> io::Result<()> {
    use windows_sys::Win32::System::Services::{StartServiceCtrlDispatcherW, SERVICE_TABLE_ENTRYW};
    let mut service_name: Vec<u16> = "AVICRuntimeHost".encode_utf16().chain(Some(0)).collect();
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: service_name.as_mut_ptr(),
            lpServiceProc: Some(windows_service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: std::ptr::null_mut(),
            lpServiceProc: None,
        },
    ];
    let started = unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) };
    if started == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(windows)]
unsafe extern "system" fn windows_service_main(_: u32, _: *mut windows_sys::core::PWSTR) {
    use windows_sys::Win32::System::Services::{
        RegisterServiceCtrlHandlerExW, SetServiceStatus, SERVICE_START_PENDING, SERVICE_STATUS,
        SERVICE_STOPPED, SERVICE_WIN32_OWN_PROCESS,
    };
    IS_WINDOWS_SERVICE.store(true, Ordering::Release);
    let name: Vec<u16> = "AVICRuntimeHost".encode_utf16().chain(Some(0)).collect();
    let handle = unsafe {
        RegisterServiceCtrlHandlerExW(
            name.as_ptr(),
            Some(windows_service_control),
            std::ptr::null(),
        )
    };
    if handle.is_null() {
        return;
    }
    WINDOWS_SERVICE_HANDLE.store(handle, Ordering::Release);
    let mut status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: SERVICE_START_PENDING,
        dwControlsAccepted: 0,
        dwWin32ExitCode: 0,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 1,
        dwWaitHint: 30_000,
    };
    unsafe { SetServiceStatus(handle, &status) };
    // Keep SCM in START_PENDING until the registry, Supervisor, critical
    // Workers and authenticated IPC listener have all initialized.
    let result = run();
    status.dwCurrentState = SERVICE_STOPPED;
    status.dwControlsAccepted = 0;
    status.dwWin32ExitCode = if result.is_ok() { 0 } else { 1 };
    unsafe { SetServiceStatus(handle, &status) };
}

#[cfg(windows)]
fn mark_windows_service_running() -> io::Result<()> {
    use windows_sys::Win32::System::Services::{
        SetServiceStatus, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP, SERVICE_RUNNING,
        SERVICE_STATUS, SERVICE_WIN32_OWN_PROCESS,
    };
    let handle = WINDOWS_SERVICE_HANDLE.load(Ordering::Acquire);
    if handle.is_null() {
        return Ok(());
    }
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: SERVICE_RUNNING,
        dwControlsAccepted: SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
        dwWin32ExitCode: 0,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: 0,
    };
    if unsafe { SetServiceStatus(handle, &status) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn mark_windows_service_running() -> io::Result<()> {
    Ok(())
}

#[cfg(windows)]
unsafe extern "system" fn windows_service_control(
    control: u32,
    _: u32,
    _: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
) -> u32 {
    use windows_sys::Win32::System::Services::{
        SetServiceStatus, SERVICE_STATUS, SERVICE_STOP_PENDING, SERVICE_WIN32_OWN_PROCESS,
    };
    match control {
        1 | 5 => {
            SHUTDOWN.store(true, Ordering::Release);
            let handle = WINDOWS_SERVICE_HANDLE.load(Ordering::Acquire);
            if !handle.is_null() {
                let status = SERVICE_STATUS {
                    dwServiceType: SERVICE_WIN32_OWN_PROCESS,
                    dwCurrentState: SERVICE_STOP_PENDING,
                    dwControlsAccepted: 0,
                    dwWin32ExitCode: 0,
                    dwServiceSpecificExitCode: 0,
                    dwCheckPoint: 1,
                    dwWaitHint: 15_000,
                };
                unsafe { SetServiceStatus(handle, &status) };
            }
            0
        }
        _ => 0,
    }
}
