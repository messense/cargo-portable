//! Shared by the library's wrapper setup and the CLI's Meson export.

use std::fs;
use std::io::Write;
use std::path::Path;

use anyhow::Result;

pub(crate) fn write_if_changed(path: &Path, data: &[u8], private: bool) -> Result<()> {
    if fs::read(path).ok().as_deref() != Some(data) {
        let dir = path.parent().unwrap();
        #[cfg(unix)]
        let mut tmp = if !private {
            use std::os::unix::fs::PermissionsExt;
            // Apply the umask only to new exports, as fs::write would.
            match fs::metadata(path) {
                Ok(meta) => {
                    let file = tempfile::NamedTempFile::new_in(dir)?;
                    file.as_file().set_permissions(meta.permissions())?;
                    file
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => tempfile::Builder::new()
                    .permissions(fs::Permissions::from_mode(0o666))
                    .tempfile_in(dir)?,
                Err(e) => return Err(e.into()),
            }
        } else {
            tempfile::NamedTempFile::new_in(dir)?
        };
        #[cfg(not(unix))]
        let mut tmp = {
            let _ = private;
            tempfile::NamedTempFile::new_in(dir)?
        };
        tmp.write_all(data)?;
        // Windows can deny replacement while another process reads the
        // winning writer's file. Accept only an identical completed write.
        if let Err(err) = tmp.persist(path)
            && fs::read(path).ok().as_deref() != Some(data)
        {
            return Err(err.into());
        }
    }
    Ok(())
}
