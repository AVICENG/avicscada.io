use avic_system_runtime::WorkerSupervisor;
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

#[cfg(windows)]
const SERVICE_NAME: &str = "AVICSupervisor";
const WATCHDOG_TICK: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Service,
    Console,
    Check,
}

#[derive(Debug, PartialEq, Eq)]
struct Cli {
    mode: Option<Mode>,
    state_dir: Option<PathBuf>,
    help: bool,
}

fn parse_cli<I>(args: I) -> Result<Cli, String>
where
    I: IntoIterator<Item = OsString>,
{
    let mut args = args.into_iter();
    let mut mode = None;
    let mut state_dir = None;
    let mut help = false;

    while let Some(argument) = args.next() {
        if argument == OsStr::new("--help") || argument == OsStr::new("-h") {
            help = true;
        } else if argument == OsStr::new("--service") {
            set_mode(&mut mode, Mode::Service)?;
        } else if argument == OsStr::new("--console") {
            set_mode(&mut mode, Mode::Console)?;
        } else if argument == OsStr::new("--check") {
            set_mode(&mut mode, Mode::Check)?;
        } else if argument == OsStr::new("--state-dir") {
            let value = args
                .next()
                .ok_or_else(|| "--state-dir requires a path".to_owned())?;
            let path = PathBuf::from(value);
            if !path.is_absolute() {
                return Err("--state-dir must be an absolute path".to_owned());
            }
            if state_dir.replace(path).is_some() {
                return Err("--state-dir may be specified only once".to_owned());
            }
        } else {
            return Err(format!("unknown argument: {}", argument.to_string_lossy()));
        }
    }

    if !help && mode.is_none() {
        return Err("select one mode: --service, --console or --check".to_owned());
    }
    if !help && state_dir.is_none() {
        return Err("--state-dir is required".to_owned());
    }

    Ok(Cli {
        mode,
        state_dir,
        help,
    })
}

fn set_mode(mode: &mut Option<Mode>, next: Mode) -> Result<(), String> {
    if mode.replace(next).is_some() {
        return Err("only one execution mode may be selected".to_owned());
    }
    Ok(())
}

fn help_text() -> &'static str {
    "AVIC Supervisor\n\
     Usage: avic-supervisor --state-dir ABSOLUTE_PATH --console|--service|--check\n\
     --console   Run in foreground (Linux/systemd and development)\n\
     --service   Run under Windows Service Control Manager\n\
     --check     Validate exclusive state-directory ownership and durable epoch\n\
     --help      Show this help"
}

fn append_log(state_dir: &std::path::Path, message: &str) -> Result<(), String> {
    fs::create_dir_all(state_dir).map_err(|error| format!("create state directory: {error}"))?;
    let log_path = state_dir.join("supervisor.log");
    let timestamp = OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .map_err(|error| format!("format log timestamp: {error}"))?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|error| format!("open Supervisor log: {error}"))?;
    writeln!(file, "{timestamp} {message}")
        .map_err(|error| format!("write Supervisor log: {error}"))?;
    file.flush()
        .map_err(|error| format!("flush Supervisor log: {error}"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&log_path, fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("protect Supervisor log permissions: {error}"))?;
    }
    Ok(())
}

fn open_supervisor(state_dir: &std::path::Path) -> Result<WorkerSupervisor, String> {
    WorkerSupervisor::new_with_state_dir(state_dir)
        .map_err(|error| format!("open exclusive Supervisor state: {error}"))
}

fn run_supervisor_loop(
    mut supervisor: WorkerSupervisor,
    stop: Arc<AtomicBool>,
    state_dir: PathBuf,
) -> Result<(), String> {
    append_log(
        &state_dir,
        &format!(
            "service=started epoch={} watchdog_tick_ms={}",
            supervisor.supervisor_epoch(),
            WATCHDOG_TICK.as_millis()
        ),
    )?;

    while !stop.load(Ordering::Acquire) {
        for event in supervisor.watchdog_tick() {
            let detail = event.detail.as_deref().unwrap_or("-");
            append_log(
                &state_dir,
                &format!(
                    "event=watchdog worker={} action={:?} detail={}",
                    event.worker_id, event.action, detail
                ),
            )?;
        }
        thread::sleep(WATCHDOG_TICK);
    }

    let mut failures = Vec::new();
    for (worker_id, result) in supervisor.stop_all() {
        match result {
            Ok(()) => append_log(
                &state_dir,
                &format!("event=worker_stopped worker={worker_id}"),
            )?,
            Err(error) => failures.push(format!("{worker_id}: {error}")),
        }
    }
    if failures.is_empty() {
        append_log(&state_dir, "service=stopped graceful=true")?;
        Ok(())
    } else {
        let detail = failures.join("; ");
        let _ = append_log(
            &state_dir,
            &format!("service=stopped graceful=false errors={detail}"),
        );
        Err(format!("one or more Workers did not stop cleanly: {detail}"))
    }
}

fn check_state_dir(state_dir: PathBuf) -> Result<(), String> {
    let supervisor = open_supervisor(&state_dir)?;
    append_log(
        &state_dir,
        &format!(
            "check=passed exclusive_owner=true epoch={}",
            supervisor.supervisor_epoch()
        ),
    )?;
    drop(supervisor);
    Ok(())
}

#[cfg(unix)]
fn run_console(state_dir: PathBuf) -> Result<(), String> {
    let stop = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&stop))
        .map_err(|error| format!("register SIGTERM handler: {error}"))?;
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&stop))
        .map_err(|error| format!("register SIGINT handler: {error}"))?;
    let supervisor = open_supervisor(&state_dir)?;
    run_supervisor_loop(supervisor, stop, state_dir)
}

#[cfg(windows)]
windows_service::define_windows_service!(ffi_service_main, windows_service_main);

#[cfg(windows)]
fn windows_service_main(_service_arguments: Vec<OsString>) {
    if let Err(error) = run_windows_service() {
        if let Ok(cli) = parse_cli(std::env::args_os().skip(1)) {
            if let Some(state_dir) = cli.state_dir {
                let _ = append_log(&state_dir, &format!("service=fatal error={error}"));
            }
        }
    }
}

#[cfg(windows)]
fn windows_service_status(
    state: windows_service::service::ServiceState,
    controls: windows_service::service::ServiceControlAccept,
    exit_code: u32,
    checkpoint: u32,
    wait_hint: Duration,
) -> windows_service::service::ServiceStatus {
    use windows_service::service::{ServiceExitCode, ServiceStatus, ServiceType};
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: controls,
        exit_code: ServiceExitCode::Win32(exit_code),
        checkpoint,
        wait_hint,
        process_id: None,
    }
}

#[cfg(windows)]
fn run_windows_service() -> Result<(), String> {
    use windows_service::service::{ServiceControl, ServiceControlAccept, ServiceState};
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::service_dispatcher;

    let cli = parse_cli(std::env::args_os().skip(1))?;
    let state_dir = cli
        .state_dir
        .ok_or_else(|| "Windows service requires --state-dir".to_owned())?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_handler = Arc::clone(&stop);
    let status_handle = service_control_handler::register(SERVICE_NAME, move |control| {
        match control {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                stop_handler.store(true, Ordering::Release);
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        }
    })
    .map_err(|error| format!("register Windows service control handler: {error}"))?;

    status_handle
        .set_service_status(windows_service_status(
            ServiceState::StartPending,
            ServiceControlAccept::empty(),
            0,
            1,
            Duration::from_secs(15),
        ))
        .map_err(|error| format!("report Windows service StartPending: {error}"))?;

    let supervisor = match open_supervisor(&state_dir) {
        Ok(supervisor) => supervisor,
        Err(error) => {
            let _ = status_handle.set_service_status(windows_service_status(
                ServiceState::Stopped,
                ServiceControlAccept::empty(),
                1,
                0,
                Duration::default(),
            ));
            let _ = append_log(&state_dir, &format!("service=start_failed error={error}"));
            return Err(error);
        }
    };

    status_handle
        .set_service_status(windows_service_status(
            ServiceState::Running,
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
            0,
            0,
            Duration::default(),
        ))
        .map_err(|error| format!("report Windows service Running: {error}"))?;

    let result = run_supervisor_loop(supervisor, stop, state_dir);
    let exit_code = if result.is_ok() { 0 } else { 1 };
    status_handle
        .set_service_status(windows_service_status(
            ServiceState::Stopped,
            ServiceControlAccept::empty(),
            exit_code,
            0,
            Duration::default(),
        ))
        .map_err(|error| format!("report Windows service Stopped: {error}"))?;
    result
}

fn main() {
    if let Err(error) = run() {
        eprintln!("AVIC Supervisor: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let cli = parse_cli(std::env::args_os().skip(1))?;
    if cli.help {
        println!("{}", help_text());
        return Ok(());
    }
    let state_dir = cli
        .state_dir
        .ok_or_else(|| "--state-dir is required".to_owned())?;

    match cli.mode {
        Some(Mode::Check) => check_state_dir(state_dir),
        Some(Mode::Console) => {
            #[cfg(unix)]
            {
                run_console(state_dir)
            }
            #[cfg(windows)]
            {
                Err("--console mode is not available on Windows; use --service or --check".to_owned())
            }
        }
        Some(Mode::Service) => {
            #[cfg(windows)]
            {
                windows_service::service_dispatcher::start(SERVICE_NAME, ffi_service_main)
                    .map_err(|error| format!("start Windows Service Control Dispatcher: {error}"))
            }
            #[cfg(unix)]
            {
                Err("--service mode is Windows-only; use --console or --check".to_owned())
            }
        }
        None => Err("execution mode is required".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_requires_absolute_state_directory_and_one_mode() {
        let relative = parse_cli([
            OsString::from("--console"),
            OsString::from("--state-dir"),
            OsString::from("relative/path"),
        ]);
        assert!(relative.unwrap_err().contains("absolute path"));

        let multiple = parse_cli([
            OsString::from("--console"),
            OsString::from("--check"),
            OsString::from("--state-dir"),
            std::env::temp_dir().into_os_string(),
        ]);
        assert!(multiple.unwrap_err().contains("only one execution mode"));
    }

    #[test]
    fn cli_accepts_check_mode_and_help() {
        let state_dir = std::env::temp_dir().join("avic-supervisor-cli-test");
        let parsed = parse_cli([
            OsString::from("--check"),
            OsString::from("--state-dir"),
            state_dir.clone().into_os_string(),
        ])
        .unwrap();
        assert_eq!(parsed.mode, Some(Mode::Check));
        assert_eq!(parsed.state_dir, Some(state_dir));

        let help = parse_cli([OsString::from("--help")]).unwrap();
        assert!(help.help);
    }
}
