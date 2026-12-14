//! Installing Soloist: the executable is taken out of the archive Spotify
//! publishes and put in place in one step.

use std::io::Read;
use std::path::Path;

use crate::{PROGRAM_NAME, SoloistError};

/// Largest executable taken out of an archive, in bytes. Soloist 2.0 is 22 MB.
const MAX_PROGRAM_BYTES: u64 = 128 * 1024 * 1024;
/// Most entries looked at in a tar.gz archive before giving up.
#[cfg(not(windows))]
const MAX_ARCHIVE_ENTRIES: usize = 256;
/// The name the executable is written under until it is complete.
const PARTIAL_NAME: &str = "soloist.part";

/// Puts the Soloist executable held in `archive` into `home`, replacing an
/// older one.
///
/// # Arguments
///
/// * `archive` - the bytes of the release archive from Spotify: a zip file on
///   Windows, a tar.gz file elsewhere.
/// * `home` - the folder Soloist lives in. It is created when missing.
///
/// # Errors
///
/// Fails when the archive cannot be read, holds no executable or one that is
/// too large, or the file cannot be written. An executable already in place
/// stays whole in each case.
pub fn unpack(archive: &[u8], home: &Path) -> Result<(), SoloistError> {
    let program = read_program(archive)?;
    let partial = home.join(PARTIAL_NAME);
    std::fs::create_dir_all(home)
        .and_then(|()| write_program(&partial, &program))
        .and_then(|()| std::fs::rename(&partial, home.join(PROGRAM_NAME)))
        .map_err(SoloistError::Install)
}

/// Reads at most [`MAX_PROGRAM_BYTES`] of an archive entry of `len_bytes`.
fn read_bounded(entry: impl Read, len_bytes: u64) -> Result<Vec<u8>, SoloistError> {
    if len_bytes > MAX_PROGRAM_BYTES {
        return Err(SoloistError::ProgramTooLarge { len_bytes });
    }
    let mut program = Vec::new();
    entry
        .take(MAX_PROGRAM_BYTES)
        .read_to_end(&mut program)
        .map_err(SoloistError::Install)?;
    Ok(program)
}

/// Returns the executable held in the zip `archive`.
#[cfg(windows)]
fn read_program(archive: &[u8]) -> Result<Vec<u8>, SoloistError> {
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(archive)).map_err(SoloistError::Archive)?;
    let entry = archive
        .by_name(PROGRAM_NAME)
        .map_err(SoloistError::Archive)?;
    let len_bytes = entry.size();
    read_bounded(entry, len_bytes)
}

/// Returns the executable held in the tar.gz `archive`: the first regular
/// file named [`PROGRAM_NAME`], wherever it sits in the archive.
#[cfg(not(windows))]
fn read_program(archive: &[u8]) -> Result<Vec<u8>, SoloistError> {
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    let entries = archive.entries().map_err(SoloistError::Archive)?;
    for entry in entries.take(MAX_ARCHIVE_ENTRIES) {
        let entry = entry.map_err(SoloistError::Archive)?;
        let is_program = entry.header().entry_type().is_file()
            && entry
                .path()
                .map_err(SoloistError::Archive)?
                .file_name()
                .is_some_and(|name| name == PROGRAM_NAME);
        if is_program {
            let len_bytes = entry.size();
            return read_bounded(entry, len_bytes);
        }
    }
    Err(SoloistError::MissingProgram)
}

/// Writes `program` to `path` as a file the owner, group and others can run.
#[cfg(unix)]
fn write_program(path: &Path, program: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, program)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

/// Writes `program` to `path`. Windows runs a file by its name.
#[cfg(not(unix))]
fn write_program(path: &Path, program: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, program)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns a zip archive holding one stored file.
    #[cfg(windows)]
    fn archive_with(name: &str, content: &[u8]) -> Vec<u8> {
        use std::io::Write;

        use zip::write::SimpleFileOptions;

        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        writer.start_file(name, options).unwrap();
        writer.write_all(content).unwrap();
        writer.finish().unwrap().into_inner()
    }

    /// Returns a tar.gz archive holding one file.
    #[cfg(not(windows))]
    fn archive_with(name: &str, content: &[u8]) -> Vec<u8> {
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_size(u64::try_from(content.len()).unwrap());
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, name, content).unwrap();
        builder.into_inner().unwrap().finish().unwrap()
    }

    /// Returns a fresh empty folder for one test.
    fn scratch(test: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("blazify-soloist-{test}"));
        if folder.exists() {
            std::fs::remove_dir_all(&folder).unwrap();
        }
        folder
    }

    #[test]
    fn the_executable_is_put_in_place_and_replaces_the_old_one() {
        let home = scratch("unpack");
        unpack(&archive_with(PROGRAM_NAME, b"first"), &home).unwrap();
        unpack(&archive_with(PROGRAM_NAME, b"second"), &home).unwrap();
        assert_eq!(std::fs::read(home.join(PROGRAM_NAME)).unwrap(), b"second");
        assert!(!home.join(PARTIAL_NAME).exists());
    }

    #[test]
    fn an_archive_without_the_executable_changes_nothing() {
        let home = scratch("unpack-missing");
        #[cfg(windows)]
        assert!(matches!(
            unpack(&archive_with("../evil.exe", b"x"), &home),
            Err(SoloistError::Archive(_))
        ));
        #[cfg(not(windows))]
        assert!(matches!(
            unpack(&archive_with("evil", b"x"), &home),
            Err(SoloistError::MissingProgram)
        ));
        assert!(matches!(
            unpack(b"not an archive", &home),
            Err(SoloistError::Archive(_))
        ));
        assert!(!home.exists());
    }

    #[cfg(not(windows))]
    #[test]
    fn an_executable_inside_a_folder_is_found() {
        let home = scratch("unpack-nested");
        unpack(
            &archive_with(&format!("soloist/{PROGRAM_NAME}"), b"nested"),
            &home,
        )
        .unwrap();
        assert_eq!(std::fs::read(home.join(PROGRAM_NAME)).unwrap(), b"nested");
    }

    #[cfg(unix)]
    #[test]
    fn the_installed_executable_can_be_run() {
        use std::os::unix::fs::PermissionsExt;

        let home = scratch("unpack-mode");
        unpack(&archive_with(PROGRAM_NAME, b"x"), &home).unwrap();
        let mode = std::fs::metadata(home.join(PROGRAM_NAME))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
    }
}
