//! Durable, exclusive Supervisor ownership and monotonic process epoch.
use fs2::FileExt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

/// Holds the OS file lock for the full lifetime of the Supervisor.
pub struct SupervisorEpochLock {
    _lock_file: File,
    epoch: u32,
}


impl Drop for SupervisorEpochLock {
    fn drop(&mut self) {
        // Release ownership explicitly after WorkerSupervisor has stopped and
        // reaped its children. Do not rely solely on descriptor-close timing
        // for the next process to acquire the durable state-directory lock.
        let _ = self._lock_file.unlock();
    }
}

impl SupervisorEpochLock {
    pub fn acquire(state_dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(state_dir)?;
        #[cfg(unix)]
        fs::set_permissions(state_dir, fs::Permissions::from_mode(0o700))?;

        let lock_path = state_dir.join("supervisor.lock");
        let lock_file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(lock_path)?;
        #[cfg(unix)]
        fs::set_permissions(
            state_dir.join("supervisor.lock"),
            fs::Permissions::from_mode(0o600),
        )?;

        lock_file.try_lock_exclusive().map_err(|error| {
            if error.kind() == io::ErrorKind::WouldBlock {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "another AVIC Supervisor already owns this state directory",
                )
            } else {
                error
            }
        })?;

        let epoch_path = state_dir.join("supervisor-epoch.log");
        let mut epoch_file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(epoch_path.clone())?;
        #[cfg(unix)]
        fs::set_permissions(epoch_path, fs::Permissions::from_mode(0o600))?;

        let mut journal = String::new();
        epoch_file.seek(SeekFrom::Start(0))?;
        epoch_file.read_to_string(&mut journal)?;
        if !journal.is_empty() && !journal.ends_with('\n') {
            writeln!(epoch_file)?;
        }
        let previous = journal
            .lines()
            .filter_map(|line| line.strip_prefix("epoch="))
            .filter_map(|value| value.parse::<u32>().ok())
            .max()
            .unwrap_or(0);
        let epoch = previous
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Supervisor epoch exhausted"))?;
        writeln!(epoch_file, "epoch={epoch}")?;
        epoch_file.sync_all()?;

        Ok(Self {
            _lock_file: lock_file,
            epoch,
        })
    }

    pub fn epoch(&self) -> u32 {
        self.epoch
    }
}
