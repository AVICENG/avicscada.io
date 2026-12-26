//! AVIC Engineering Host process entry point.
//!
//! The host starts only after the committed engineering snapshot and durable
//! identity store have been opened and verified. User provisioning is an
//! explicit offline/deployment step; this binary never creates a default user.

use avic_engineering_api::SupervisorStationKey;
use avic_engineering_core::BlockTypeRegistry;
use avic_engineering_host::{
    EngineeringHost, EngineeringHostConfig, PersistentBearerAuthenticator,
};
#[cfg(target_os = "linux")]
use avic_system_runtime::host_control_uds::UdsPeerCredentials;
use std::{
    env,
    error::Error,
    io::{Error as IoError, ErrorKind},
    net::SocketAddr,
    path::PathBuf,
    sync::Arc,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let store_root = required_path("AVIC_ENGINEERING_STORE")?;
    let identity_path = required_path("AVIC_IDENTITY_STORE")?;
    let bind_addr: SocketAddr = env::var("AVIC_ENGINEERING_BIND")
        .unwrap_or_else(|_| "127.0.0.1:8787".to_owned())
        .parse()?;
    let idle_ttl_secs = env::var("AVIC_SESSION_IDLE_TTL_SECS")
        .unwrap_or_else(|_| "3600".to_owned())
        .parse::<u64>()?;

    let installation_id = required_value("AVIC_INSTALLATION_ID")?;
    let station_key = SupervisorStationKey {
        project_id: required_value("AVIC_PROJECT_ID")?,
        application_id: required_value("AVIC_APPLICATION_ID")?,
        station_id: required_value("AVIC_STATION_ID")?,
    };
    #[cfg(target_os = "linux")]
    let runtime_registration = {
        let runtime_socket = required_path("AVIC_RUNTIME_HOST_SOCKET")?;
        let runtime_uid = required_number::<u32>("AVIC_RUNTIME_HOST_UID")?;
        let runtime_gid = required_number::<u32>("AVIC_RUNTIME_HOST_GID")?;
        (
            runtime_socket,
            UdsPeerCredentials {
                uid: runtime_uid,
                gid: runtime_gid,
            },
        )
    };
    #[cfg(windows)]
    let runtime_registration = (
        required_value("AVIC_RUNTIME_HOST_PIPE")?,
        required_value("AVIC_RUNTIME_HOST_SID")?,
    );

    let authenticator = Arc::new(PersistentBearerAuthenticator::open(
        identity_path,
        idle_ttl_secs,
    )?);
    let host = EngineeringHost::open(
        EngineeringHostConfig {
            store_root,
            bind_addr,
        },
        BlockTypeRegistry::default(),
        authenticator,
    )?;
    #[cfg(target_os = "linux")]
    host.register_supervisor_uds_station(
        station_key,
        installation_id,
        runtime_registration.0,
        runtime_registration.1,
    )?;
    #[cfg(windows)]
    host.register_supervisor_named_pipe_station(
        station_key,
        installation_id,
        runtime_registration.0,
        runtime_registration.1,
    )?;

    eprintln!("AVIC Engineering Host listening on {bind_addr}; supervisor_station_registered=true");
    host.serve().await?;
    Ok(())
}

fn required_value(name: &str) -> Result<String, Box<dyn Error>> {
    let value = env::var(name)?;
    if value.trim().is_empty()
        || value.len() > 256
        || value.bytes().any(|byte| byte.is_ascii_control())
    {
        return Err(IoError::new(
            ErrorKind::InvalidInput,
            format!("environment variable {name} is invalid"),
        )
        .into());
    }
    Ok(value)
}

#[cfg(target_os = "linux")]
fn required_number<T>(name: &str) -> Result<T, Box<dyn Error>>
where
    T: std::str::FromStr,
    T::Err: Error + 'static,
{
    let value = required_value(name)?;
    value.parse::<T>().map_err(|error| {
        IoError::new(
            ErrorKind::InvalidInput,
            format!("environment variable {name} must be a valid number: {error}"),
        )
        .into()
    })
}

fn required_path(name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let value = env::var_os(name).ok_or_else(|| {
        IoError::new(
            ErrorKind::NotFound,
            format!("required environment variable {name} is not set"),
        )
    })?;
    if value.is_empty() {
        return Err(IoError::new(
            ErrorKind::InvalidInput,
            format!("environment variable {name} must not be empty"),
        )
        .into());
    }
    Ok(PathBuf::from(value))
}
