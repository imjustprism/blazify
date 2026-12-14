//! Installing Soloist: the executable is taken out of the archive Spotify
//! publishes and put in place in one step.

use std::io::{Cursor, Read};
use std::path::Path;

use zip::ZipArchive;

use crate::{PROGRAM_NAME, SoloistError};

/// Largest executable taken out of an archive, in bytes. Soloist 2.0 is 22 MB.
const MAX_PROGRAM_BYTES: u64 = 128 * 1024 * 1024;
/// The name the executable is written under until it is complete.
const PARTIAL_NAME: &str = "soloist.part";

/// Puts the Soloist executable held in `archive` into `home`, replacing an
/// older one.
///
/// # Arguments
///
/// * `archive` - the bytes of the release archive from Spotify.
/// * `home` - the folder Soloist lives in. It is created when missing.
///
/// # Errors
///
/// Fails when the archive is not a zip file, holds no executable or one that
/// is too large, or the file cannot be written. An executable already in
/// place stays whole in each case.
pub fn unpack(archive: &[u8], home: &Path) -> Result<(), SoloistError> {
    let mut archive = ZipArchive::new(Cursor::new(archive)).map_err(SoloistError::Archive)?;
    let entry = archive
        .by_name(PROGRAM_NAME)
        .map_err(SoloistError::Archive)?;
    let len_bytes = entry.size();
    if len_bytes > MAX_PROGRAM_BYTES {
        return Err(SoloistError::ProgramTooLarge { len_bytes });
    }
    let mut program = Vec::new();
    entry
        .take(MAX_PROGRAM_BYTES)
        .read_to_end(&mut program)
        .map_err(SoloistError::Install)?;
    let partial = home.join(PARTIAL_NAME);
    std::fs::create_dir_all(home)
        .and_then(|()| std::fs::write(&partial, &program))
        .and_then(|()| std::fs::rename(&partial, home.join(PROGRAM_NAME)))
        .map_err(SoloistError::Install)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use zip::write::SimpleFileOptions;

    use super::*;

    /// Returns a zip archive holding one stored file.
    fn archive_with(name: &str, content: &[u8]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        writer.start_file(name, options).unwrap();
        writer.write_all(content).unwrap();
        writer.finish().unwrap().into_inner()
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
        assert!(matches!(
            unpack(&archive_with("../evil.exe", b"x"), &home),
            Err(SoloistError::Archive(_))
        ));
        assert!(matches!(
            unpack(b"not a zip", &home),
            Err(SoloistError::Archive(_))
        ));
        assert!(!home.exists());
    }
}
