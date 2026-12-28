//! The crash recovery copy on disk: one slot in the config directory, holding
//! the open project and where it came from, written and deleted by the
//! `"storage"` thread (`writer`). The copy is never a project file and never
//! written over one. See `archive/410-crash-recovery.md`.

use std::error::Error;
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use log::{info, warn};
use serde::{Deserialize, Serialize};

use crate::core::paths::{RECOVERY_FILE_NAME, RECOVERY_LOCK_FILE_NAME, config_dir};

use super::dto::{ProjectData, ProjectSnapshot};
use super::format::{FormatHeader, ProjectLoadError, parse_checked};
use super::staged::StagedProject;
use super::storage::{
    ProjectOrigin, UNTITLED, first_free_name, project_exists, project_name_from_input,
    rename_no_replace, replace_file,
};

/// The copy, on disk.
#[derive(Serialize, Deserialize)]
pub(crate) struct RecoveryCopy {
    /// Where the project came from; `None` for one never saved.
    origin: Option<ProjectOrigin>,
    /// The project.
    project: ProjectData,
}

impl RecoveryCopy {
    /// A copy of `project` from `origin`, for tests that need one without a
    /// disk.
    #[cfg(test)]
    pub(crate) fn new(origin: Option<ProjectOrigin>, project: ProjectData) -> Self {
        RecoveryCopy { origin, project }
    }

    /// The project's name, `None` for one never saved: what the launch dialog
    /// asks about.
    pub(crate) fn name(&self) -> Option<&str> {
        self.origin.as_ref().map(|origin| origin.name.as_str())
    }

    /// The project to restore, through the usual staged load. It keeps its
    /// name and folder while its file is there, and comes back untitled if
    /// the file has gone (`archive/410-crash-recovery.md` decision 10).
    pub(crate) fn into_staged(self) -> StagedProject {
        self.staged_with(|origin| project_exists(origin.folder.as_deref(), &origin.name))
    }

    /// [`into_staged`](Self::into_staged), with `exists` saying whether a
    /// project's file is on disk.
    fn staged_with(self, exists: impl FnOnce(&ProjectOrigin) -> bool) -> StagedProject {
        let (title, recovered) = match self.name() {
            Some(name) => (name.to_owned(), format!("Restored {name}")),
            None => (
                UNTITLED.to_owned(),
                "Restored your unsaved new project".to_owned(),
            ),
        };
        StagedProject {
            data: self.project,
            title,
            file: self
                .origin
                .filter(exists)
                .map(|origin| (origin.folder, origin.name)),
            recovered: Some(recovered),
        }
    }
}

/// The copy's path.
pub(crate) fn recovery_path() -> PathBuf {
    config_dir().join(RECOVERY_FILE_NAME)
}

/// What a copy says of itself, read before the copy is: its project's format
/// (`archive/620-stable-project-file.md` decision 5).
#[derive(Deserialize)]
struct CopyHeader {
    /// The project's.
    project: FormatHeader,
}

/// Why a copy wasn't offered: what the `RECOVERY` notice says
/// (`archive/410-crash-recovery.md` decision 15, `archive/620-stable-project-file.md`
/// decision 12).
#[derive(Debug)]
pub(crate) enum RecoveryReadError {
    /// A newer Stev wrote it, `saved_by` when the copy says, and it was
    /// kept as `name` beside where it was (`archive/620-stable-project-file.md`
    /// decision 6).
    Kept {
        /// The name it is kept under.
        name: String,
        /// The version of Stev that wrote it.
        saved_by: Option<String>,
    },
    /// It won't load, and stays for the next clean quit to delete.
    Failed(Box<dyn Error>),
    /// A newer Stev wrote it, but it couldn't be moved aside: it is still
    /// `recovery.json`, which this Stev writes over at its first unsaved
    /// change, so the user is told to move it now.
    NotKept {
        /// The version of Stev that wrote it.
        saved_by: Option<String>,
        /// Why the move failed.
        error: io::Error,
    },
}

impl fmt::Display for RecoveryReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecoveryReadError::Kept { name, saved_by } => {
                let (from, open) = match saved_by {
                    Some(version) => (
                        format!("Stev {version}"),
                        format!("Stev {version} or later"),
                    ),
                    None => ("a newer Stev".to_owned(), "that Stev".to_owned()),
                };
                write!(
                    f,
                    "Unsaved changes from {from} kept in {name}. To get them back, rename it to \
                     {RECOVERY_FILE_NAME} and open {open}."
                )
            }
            RecoveryReadError::Failed(error) => {
                write!(f, "Could not restore your unsaved changes: {error}")
            }
            RecoveryReadError::NotKept { saved_by, error } => {
                let from = saved_by
                    .as_deref()
                    .map_or_else(|| "a newer Stev".to_owned(), |v| format!("Stev {v}"));
                write!(
                    f,
                    "Unsaved changes from {from} are in {RECOVERY_FILE_NAME}, which couldn't be \
                     kept aside ({error}). Quit now and move it, or your next change replaces it."
                )
            }
        }
    }
}

/// The copy at `path`, `None` if there is none. For the app's startup path,
/// holding the lock: a copy there then means a crash. Its project's format is
/// checked as a project file's is, an older one migrated. A copy in a newer
/// format, left by a newer Stev before a crash, is renamed out of the way,
/// never deleted and never onto another file: this Stev would write over it
/// at its first unsaved change (`archive/620-stable-project-file.md` decision 6).
pub(crate) fn read_recovery_copy(path: &Path) -> Result<Option<RecoveryCopy>, RecoveryReadError> {
    let json = match fs::read_to_string(path) {
        Ok(json) => json,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(RecoveryReadError::Failed(e.into())),
    };
    let header: CopyHeader =
        serde_json::from_str(&json).map_err(|e| RecoveryReadError::Failed(e.into()))?;
    match parse_checked(&json, header.project, "/project") {
        Ok(copy) => Ok(Some(copy)),
        Err(ProjectLoadError::Newer { saved_by }) => {
            let name = kept_copy_name(saved_by.as_deref(), |name| {
                path.with_file_name(name).exists()
            });
            match rename_no_replace(path, &path.with_file_name(&name)) {
                Ok(()) => Err(RecoveryReadError::Kept { name, saved_by }),
                Err(error) => {
                    warn!("Could not keep the newer recovery copy as {name}: {error}");
                    Err(RecoveryReadError::NotKept { saved_by, error })
                }
            }
        }
        Err(error) => Err(RecoveryReadError::Failed(error.into())),
    }
}

/// The name a newer copy is kept under: `recovery-<saved_by>.json`, or
/// `recovery-newer.json` without a version that a project name could be, and
/// `_2`, `_3`, … after the stem while `taken` claims it, so an earlier kept
/// copy is never replaced.
fn kept_copy_name(saved_by: Option<&str>, taken: impl Fn(&str) -> bool) -> String {
    let version = saved_by.and_then(project_name_from_input);
    let stem = format!("recovery-{}", version.as_deref().unwrap_or("newer"));
    first_free_name(
        |n| n.map_or_else(|| format!("{stem}.json"), |n| format!("{stem}_{n}.json")),
        taken,
    )
}

/// Writes the copy to `path`, replacing the one there only once it is whole.
pub(super) fn write_copy(
    path: &Path,
    snapshot: ProjectSnapshot,
    origin: Option<ProjectOrigin>,
) -> io::Result<()> {
    let copy = RecoveryCopy {
        origin,
        project: snapshot.encoded(),
    };
    let json = serde_json::to_string(&copy).map_err(io::Error::other)?;
    drop(copy);
    replace_file(path, &json)
}

/// Deletes the copy at `path`; there being none is no failure.
pub(super) fn delete_copy(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Takes the lock on the file at `path`, made if absent; `None` if another
/// process holds it or it can't be taken.
fn lock_at(path: &Path) -> Option<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path);
    let file = match file {
        Ok(file) => file,
        Err(e) => {
            warn!("No crash recovery: could not open its lock: {e}");
            return None;
        }
    };
    match file.try_lock() {
        Ok(()) => Some(file),
        Err(TryLockError::WouldBlock) => {
            info!("No crash recovery: another instance of Stev holds it");
            None
        }
        Err(TryLockError::Error(e)) => {
            warn!("No crash recovery: could not take its lock: {e}");
            None
        }
    }
}

/// The lock that lets this instance keep the recovery copy, or `None` if
/// another instance has it: this one then neither offers nor writes. The
/// system lets go when the process dies, however it dies, so a copy with a
/// free lock means a crash. For the app's startup path alone: a `stev --mcp`
/// taking it could turn recovery off (`archive/410-crash-recovery.md` decision 16).
pub(crate) fn take_recovery_lock() -> Option<File> {
    lock_at(&config_dir().join(RECOVERY_LOCK_FILE_NAME))
}

#[cfg(test)]
mod tests {
    use crate::core::paths::scratch_dir;
    use crate::core::project::format::PROJECT_FORMAT;
    use crate::core::sequencer::test_support::{stub_instrument, test_sequencer};
    use crate::models::track::TrackOutput;

    use super::*;

    /// Writes a project at `tempo_us`, from `origin`, as the copy at `path`.
    fn write(tempo_us: i32, origin: Option<ProjectOrigin>, path: &Path) {
        let mut sequencer = test_sequencer();
        sequencer.set_tempo(tempo_us);
        write_copy(path, ProjectSnapshot::of(&sequencer), origin).unwrap();
    }

    /// The copy at `path`, as a launch reads it.
    fn read_copy(path: &Path) -> RecoveryCopy {
        read_recovery_copy(path).unwrap().unwrap()
    }

    /// The copy reads back as the project it was, with where it came from.
    #[test]
    fn a_copy_holds_the_project_and_its_origin() {
        let dir = scratch_dir("recovery-a_copy_holds_the_project_and_its_origin");
        let path = dir.join(RECOVERY_FILE_NAME);
        let origin = ProjectOrigin::new(Some("Songs"), "Song");
        write(400_000, Some(origin.clone()), &path);
        let copy = read_copy(&path);
        assert_eq!(copy.origin, Some(origin));
        assert_eq!(copy.project.tempo_us, 400_000);
        fs::remove_dir_all(dir).unwrap();
    }

    /// A project never saved has no origin to record.
    #[test]
    fn a_copy_of_a_project_never_saved_has_no_origin() {
        let dir = scratch_dir("recovery-a_copy_of_a_project_never_saved_has_no_origin");
        let path = dir.join(RECOVERY_FILE_NAME);
        write(400_000, None, &path);
        assert_eq!(read_copy(&path).origin, None);
        fs::remove_dir_all(dir).unwrap();
    }

    /// The blobs reach the copy encoded as a save encodes them.
    #[test]
    fn a_copy_encodes_the_plugin_state_as_a_save_does() {
        let dir = scratch_dir("recovery-a_copy_encodes_the_plugin_state_as_a_save_does");
        let path = dir.join(RECOVERY_FILE_NAME);
        let mut sequencer = test_sequencer();
        sequencer.tracks_mut()[1].set_output(stub_instrument(vec![1, 2, 3]));
        write_copy(&path, ProjectSnapshot::of(&sequencer), None).unwrap();
        let restored = read_copy(&path).project;
        restored.apply_to_sequencer(&mut sequencer);
        let TrackOutput::Instrument(instrument) = sequencer.tracks()[1].output() else {
            panic!("track 1 lost its plugin");
        };
        assert_eq!(*instrument.state, [1, 2, 3]);
        fs::remove_dir_all(dir).unwrap();
    }

    /// No copy is no crash, and no failure.
    #[test]
    fn a_launch_with_no_copy_reads_none() {
        let dir = scratch_dir("recovery-a_launch_with_no_copy_reads_none");
        let copy = read_recovery_copy(&dir.join(RECOVERY_FILE_NAME)).unwrap();
        assert!(copy.is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    /// A copy that won't load is an error to report, not a copy to offer.
    #[test]
    fn a_broken_copy_is_an_error() {
        let dir = scratch_dir("recovery-a_broken_copy_is_an_error");
        let path = dir.join(RECOVERY_FILE_NAME);
        fs::write(&path, "{\"origin\":").unwrap();
        assert!(read_recovery_copy(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    /// A copy whose project is a format newer than this Stev reads.
    fn newer_copy(saved_by: &str) -> String {
        let newer = PROJECT_FORMAT + 1;
        format!(r#"{{"origin":null,"project":{{"format":{newer},"saved_by":"{saved_by}"}}}}"#)
    }

    /// A newer copy is kept under its version, unchanged, and the notice
    /// says where; nothing is left for this Stev to write over.
    #[test]
    fn a_newer_copy_is_moved_aside() {
        let dir = scratch_dir("recovery-a_newer_copy_is_moved_aside");
        let path = dir.join(RECOVERY_FILE_NAME);
        let json = newer_copy("9.0.0");
        fs::write(&path, &json).unwrap();
        let error = read_recovery_copy(&path).err().unwrap();
        assert_eq!(
            error.to_string(),
            "Unsaved changes from Stev 9.0.0 kept in recovery-9.0.0.json. \
             To get them back, rename it to recovery.json and open Stev 9.0.0 or later."
        );
        assert!(!path.exists());
        assert_eq!(
            fs::read_to_string(dir.join("recovery-9.0.0.json")).unwrap(),
            json
        );
        fs::remove_dir_all(dir).unwrap();
    }

    /// A second newer copy from the same version is kept beside the first,
    /// never over it.
    #[test]
    fn a_kept_copy_is_never_replaced() {
        let dir = scratch_dir("recovery-a_kept_copy_is_never_replaced");
        let path = dir.join(RECOVERY_FILE_NAME);
        let first = newer_copy("9.0.0");
        fs::write(&path, &first).unwrap();
        read_recovery_copy(&path).err().unwrap();
        let second = first.replace("null", r#"{"folder":null,"name":"Song"}"#);
        fs::write(&path, &second).unwrap();
        let error = read_recovery_copy(&path).err().unwrap();
        assert!(
            error.to_string().contains("kept in recovery-9.0.0_2.json"),
            "{error}"
        );
        assert_eq!(
            fs::read_to_string(dir.join("recovery-9.0.0.json")).unwrap(),
            first
        );
        assert_eq!(
            fs::read_to_string(dir.join("recovery-9.0.0_2.json")).unwrap(),
            second
        );
        fs::remove_dir_all(dir).unwrap();
    }

    /// A copy whose `saved_by` isn't a string is still a newer copy, kept
    /// as `recovery-newer.json`: a newer Stev may write it otherwise.
    #[test]
    fn a_copy_with_an_unreadable_version_is_still_kept() {
        let dir = scratch_dir("recovery-a_copy_with_an_unreadable_version_is_still_kept");
        let path = dir.join(RECOVERY_FILE_NAME);
        let newer = PROJECT_FORMAT + 1;
        let json = format!(
            r#"{{"origin":null,"project":{{"format":{newer},"saved_by":{{"version":"9.0.0"}}}}}}"#
        );
        fs::write(&path, &json).unwrap();
        let error = read_recovery_copy(&path).err().unwrap();
        assert!(
            error
                .to_string()
                .starts_with("Unsaved changes from a newer Stev kept in recovery-newer.json."),
            "{error}"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    /// A newer copy that couldn't be moved aside says where it still is and
    /// what to do, before this Stev writes over it.
    #[test]
    fn a_copy_not_kept_says_to_move_it() {
        let error = RecoveryReadError::NotKept {
            saved_by: Some("9.0.0".to_owned()),
            error: io::Error::other("denied"),
        };
        assert_eq!(
            error.to_string(),
            "Unsaved changes from Stev 9.0.0 are in recovery.json, which couldn't be kept aside \
             (denied). Quit now and move it, or your next change replaces it."
        );
    }

    /// A version that isn't safe in a file name keeps the copy as
    /// `recovery-newer.json`.
    #[test]
    fn a_copy_with_an_odd_version_is_kept_as_newer() {
        let free = |_: &str| false;
        assert_eq!(kept_copy_name(Some("0.21.0"), free), "recovery-0.21.0.json");
        assert_eq!(kept_copy_name(Some("../x"), free), "recovery-newer.json");
        assert_eq!(kept_copy_name(Some(""), free), "recovery-newer.json");
        assert_eq!(kept_copy_name(None, free), "recovery-newer.json");
    }

    /// A copy that fails for any other reason stays where it is, for the
    /// next clean quit to delete.
    #[test]
    fn a_broken_copy_stays_put() {
        let dir = scratch_dir("recovery-a_broken_copy_stays_put");
        let path = dir.join(RECOVERY_FILE_NAME);
        fs::write(&path, "{\"origin\":").unwrap();
        let message = read_recovery_copy(&path).err().unwrap().to_string();
        assert!(message.starts_with("Could not restore your unsaved changes: "));
        assert!(path.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    /// A copy `name`d, or of a project never saved.
    fn copy(name: Option<&str>) -> RecoveryCopy {
        let origin = name.map(|name| ProjectOrigin::new(Some("Songs"), name));
        RecoveryCopy::new(origin, ProjectData::default())
    }

    /// With its file there, the project keeps its name and folder.
    #[test]
    fn a_restored_project_keeps_its_name() {
        let staged = copy(Some("Song")).staged_with(|_| true);
        assert_eq!(staged.title, "Song");
        assert_eq!(
            staged.file,
            Some((Some("Songs".to_owned()), "Song".to_owned()))
        );
        assert_eq!(staged.recovered.as_deref(), Some("Restored Song"));
    }

    /// With its file gone it comes back untitled, the footer still naming it.
    #[test]
    fn a_restored_project_whose_file_has_gone_is_untitled() {
        let staged = copy(Some("Song")).staged_with(|_| false);
        assert_eq!(staged.file, None);
        assert_eq!(staged.recovered.as_deref(), Some("Restored Song"));
    }

    /// A project never saved comes back untitled, and has no file to look for.
    #[test]
    fn a_restored_new_project_is_untitled() {
        let staged = copy(None).staged_with(|_| panic!("looked for a file"));
        assert_eq!(staged.title, UNTITLED);
        assert_eq!(staged.file, None);
        assert_eq!(
            staged.recovered.as_deref(),
            Some("Restored your unsaved new project")
        );
    }

    /// Only one holder at a time, and the lock goes with its holder.
    #[test]
    fn the_lock_has_one_holder() {
        let dir = scratch_dir("recovery-the_lock_has_one_holder");
        let path = dir.join(RECOVERY_LOCK_FILE_NAME);
        let held = lock_at(&path);
        assert!(held.is_some());
        assert!(lock_at(&path).is_none());
        drop(held);
        assert!(lock_at(&path).is_some());
        fs::remove_dir_all(dir).unwrap();
    }
}
