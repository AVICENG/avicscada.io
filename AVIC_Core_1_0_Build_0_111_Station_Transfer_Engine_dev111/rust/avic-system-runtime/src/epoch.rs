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
        // Never repair a torn final record: that could turn corruption into
        // an accepted epoch and permit stale-session fencing to roll forward unsafely.
        let previous = parse_epoch_journal(&journal)?;
        let epoch = previous
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Supervisor epoch exhausted"))?;
        writeln!(epoch_file, "epoch={epoch}")?;
        epoch_file.sync_all()?;
        #[cfg(unix)]
        File::open(state_dir)?.sync_all()?;

        Ok(Self {
            _lock_file: lock_file,
            epoch,
        })
    }

    pub fn epoch(&self) -> u32 {
        self.epoch
    }
}

/// Parse the complete append-only epoch journal. Any malformed, empty,
/// duplicate or decreasing record is corruption and must fail closed; silently
/// skipping a record could roll the Supervisor epoch backwards after restart.
fn parse_epoch_journal(journal: &str) -> io::Result<u32> {
    let mut previous = 0u32;
    if journal.is_empty() {
        return Ok(previous);
    }
    if !journal.ends_with('\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Supervisor epoch journal ends with an incomplete record",
        ));
    }
    for line in journal.lines() {
        let value = line.strip_prefix("epoch=").ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Supervisor epoch journal has an invalid record",
            )
        })?;
        let epoch = value.parse::<u32>().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Supervisor epoch journal has a non-numeric epoch",
            )
        })?;
        if epoch == 0 || epoch <= previous {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Supervisor epoch journal is not strictly increasing",
            ));
        }
        previous = epoch;
    }
    Ok(previous)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_journal_accepts_empty_and_strictly_increasing_records() {
        assert_eq!(parse_epoch_journal("").unwrap(), 0);
        assert_eq!(
            parse_epoch_journal("epoch=1\nepoch=2\nepoch=9\n").unwrap(),
            9
        );
    }

    #[test]
    fn epoch_journal_rejects_corruption_instead_of_skipping_records() {
        for journal in [
            "epoch=1\ncorrupt\nepoch=2\n",
            "epoch=1\nepoch=x\n",
            "epoch=2\nepoch=1\n",
            "epoch=1\nepoch=1\n",
            "epoch=0\n",
            "epoch=1",
            "\n",
        ] {
            assert!(
                parse_epoch_journal(journal).is_err(),
                "journal must fail closed: {journal:?}"
            );
        }
    }

    #[test]
    fn supervisor_epoch_increments_across_restarts_and_excludes_second_owner() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let state_dir = std::env::temp_dir().join(format!(
            "avic-supervisor-epoch-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&state_dir).unwrap();

        let first = SupervisorEpochLock::acquire(&state_dir).unwrap();
        assert_eq!(first.epoch(), 1);
        assert!(matches!(
            SupervisorEpochLock::acquire(&state_dir),
            Err(ref error) if error.kind() == io::ErrorKind::WouldBlock
        ));
        drop(first);

        let second = SupervisorEpochLock::acquire(&state_dir).unwrap();
        assert_eq!(second.epoch(), 2);
        drop(second);

        let journal = fs::read_to_string(state_dir.join("supervisor-epoch.log")).unwrap();
        assert_eq!(parse_epoch_journal(&journal).unwrap(), 2);
        fs::remove_dir_all(state_dir).unwrap();
    }

    #[test]
    fn supervisor_refuses_to_start_from_a_torn_epoch_record() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let state_dir = std::env::temp_dir().join(format!(
            "avic-supervisor-epoch-torn-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&state_dir).unwrap();
        fs::write(state_dir.join("supervisor-epoch.log"), b"epoch=7").unwrap();

        let result = SupervisorEpochLock::acquire(&state_dir);
        assert!(matches!(
            result,
            Err(ref error) if error.kind() == io::ErrorKind::InvalidData
        ));
        assert_eq!(
            fs::read(state_dir.join("supervisor-epoch.log")).unwrap(),
            b"epoch=7"
        );
        fs::remove_dir_all(state_dir).unwrap();
    }
}
