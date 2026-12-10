use serde::Serialize;
use std::fs;
use std::io::{self, Write};
use std::path::Path;

pub fn write_json_atomically<T: Serialize + ?Sized>(
    path: &Path,
    data: &T,
) -> Result<(), AtomicJsonWriteError> {
    let content = serde_json::to_vec_pretty(data)?;
    replace_atomically(path, &content)?
        .directory_sync
        .map_err(AtomicJsonWriteError::DirectorySync)
}

pub(crate) fn write_atomically(path: &Path, content: &[u8]) -> io::Result<()> {
    replace_atomically(path, content)?.directory_sync
}

struct CommittedWrite {
    directory_sync: io::Result<()>,
}

fn replace_atomically(path: &Path, content: &[u8]) -> io::Result<CommittedWrite> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("path has no parent: {}", path.display()),
        )
    })?;
    fs::create_dir_all(parent)?;
    #[cfg(unix)]
    let parent_directory = fs::File::open(parent)?;

    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(content)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;

    // The target is already replaced. Report any durability error separately.
    #[cfg(unix)]
    let directory_sync = parent_directory.sync_all();
    #[cfg(not(unix))]
    let directory_sync = Ok(());

    Ok(CommittedWrite { directory_sync })
}

#[derive(Debug, thiserror::Error)]
pub enum AtomicJsonWriteError {
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("IO error: {0}")]
    Io(#[from] io::Error),

    #[error("File replaced, but syncing its directory failed: {0}")]
    DirectorySync(#[source] io::Error),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::ser::Error as _;

    struct FailingSerialize;

    impl Serialize for FailingSerialize {
        fn serialize<S>(&self, _serializer: S) -> Result<S::Ok, S::Error>
        where
            S: serde::Serializer,
        {
            Err(S::Error::custom("intentional serialization failure"))
        }
    }

    #[test]
    fn atomically_creates_and_replaces_json_without_temp_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested/config.json");

        write_json_atomically(&path, &serde_json::json!({"version": 1})).unwrap();
        write_json_atomically(&path, &serde_json::json!({"version": 2})).unwrap();

        let value: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(value, serde_json::json!({"version": 2}));
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn serialization_failure_preserves_existing_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.json");
        write_json_atomically(&path, &serde_json::json!({"version": 1})).unwrap();
        let original = fs::read(&path).unwrap();

        assert!(matches!(
            write_json_atomically(&path, &FailingSerialize),
            Err(AtomicJsonWriteError::Json(_))
        ));

        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn inaccessible_parent_is_rejected_before_replacing_the_file() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.json");
        fs::write(&path, "original").unwrap();
        let previous_permissions = fs::metadata(directory.path()).unwrap().permissions();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o300)).unwrap();
        let open_denied = fs::File::open(directory.path()).is_err();
        let result = write_json_atomically(&path, &serde_json::json!({"version": 2}));
        fs::set_permissions(directory.path(), previous_permissions).unwrap();

        // A privileged test process can still open the directory.
        if open_denied {
            assert!(matches!(result, Err(AtomicJsonWriteError::Io(_))));
            assert_eq!(fs::read_to_string(path).unwrap(), "original");
        }
    }

    #[test]
    fn failed_persist_preserves_existing_target_and_cleans_up_temp_file() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("config.json");
        fs::create_dir(&target).unwrap();

        assert!(matches!(
            write_json_atomically(&target, &serde_json::json!({"version": 1})),
            Err(AtomicJsonWriteError::Io(_))
        ));

        assert!(target.is_dir());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
