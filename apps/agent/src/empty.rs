//! An empty folder that only its person can write to, for as long as something needs it. A program
//! can take settings from the folder it's started in and from those above, so we don't start one in
//! a folder that others can write in, such as the system's own for files that don't stay.

use std::path::{Path, PathBuf};

use anyhow::Result;
use panel_helper::secrets::create_private_dir;
use uuid::Uuid;

#[derive(Debug)]
pub struct Empty(PathBuf);

impl Empty {
    /// Beside the agents' own folders in `agents`, where no agent can write.
    pub fn new(agents: &Path) -> Result<Empty> {
        create_private_dir(agents)?;
        let path = agents.join(format!(".empty-{}", Uuid::new_v4().simple()));
        create_private_dir(&path)?;
        Ok(Empty(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Empty {
    fn drop(&mut self) {
        // It may have been moved to where it's kept.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_new_private_and_gone_after() {
        let dir = tempfile::tempdir().unwrap();
        let agents = dir.path().join("agents");
        let (one, two) = (Empty::new(&agents).unwrap(), Empty::new(&agents).unwrap());
        assert_ne!(one.path(), two.path());
        assert_eq!(std::fs::read_dir(one.path()).unwrap().count(), 0);
        #[cfg(unix)]
        for folder in [one.path(), &agents] {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = folder.metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        std::fs::write(one.path().join("left"), "").unwrap();
        let path = one.path().to_owned();
        drop(one);
        assert!(!path.exists() && two.path().exists());
    }
}
