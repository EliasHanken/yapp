//! Which computer this is. A name doesn't say: the network may hand a Mac another one, and two
//! computers may have the same. So the helper gives each a number of its own, kept outside any
//! panel's folder.

use std::fs;
use std::path::{Path, PathBuf};

use uuid::Uuid;
use yapp_domain::without_hidden_characters;
use yapp_protocol::making::COMPUTER_CHARS;

use crate::secrets::create_private_dir;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Computer {
    /// For people to read.
    pub name: String,
    /// `None` if it can't be kept, and so nothing is known to come from here.
    pub id: Option<Uuid>,
}

impl Computer {
    pub fn this() -> Computer {
        Computer {
            name: Computer::name_of_this(),
            id: own_folder().and_then(|own| id_in(&own)),
        }
    }

    pub fn name_of_this() -> String {
        let name = whoami::hostname().unwrap_or_default();
        fitting_name(name.strip_suffix(".local").unwrap_or(&name))
    }
}

/// The helper's own folder, outside any panel's. One that stays here: Windows takes the other one
/// along to a work computer.
pub fn own_folder() -> Option<PathBuf> {
    dirs::data_local_dir().map(|data| data.join("yapp-panel"))
}

#[cfg(test)]
impl Computer {
    pub fn somewhere() -> Computer {
        let (name, id) = ("ADA-LAPTOP".to_owned(), Some(Uuid::new_v4()));
        Computer { name, id }
    }
}

/// The number kept in `own`, a new one if there's none.
fn id_in(own: &Path) -> Option<Uuid> {
    let file = own.join("this-computer");
    let kept = || Uuid::parse_str(fs::read_to_string(&file).ok()?.trim()).ok();
    kept().or_else(|| {
        create_private_dir(own).ok()?;
        // All of it or nothing, as another helper may start now.
        let new = own.join(format!("this-computer.{}", std::process::id()));
        fs::write(&new, format!("{}\n", Uuid::new_v4())).ok()?;
        fs::rename(&new, &file).ok()?;
        kept()
    })
}

fn fitting_name(name: &str) -> String {
    let name = without_hidden_characters(name).replace(char::is_control, "");
    let name: String = name.trim().chars().take(COMPUTER_CHARS).collect();
    match name.trim_end() {
        "" => "A computer".to_owned(),
        name => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_has_one_number_until_its_folder_is_lost() {
        let data = tempfile::tempdir().unwrap();
        let own = data.path().join("yapp-panel");
        let id = id_in(&own);
        assert!(id.is_some());
        assert_eq!(id_in(&own), id);
        fs::write(own.join("this-computer"), "").unwrap();
        let next = id_in(&own);
        assert!(next.is_some() && next != id);
        fs::remove_dir_all(&own).unwrap();
        fs::write(&own, "in its way").unwrap();
        assert_eq!(id_in(&own), None);
    }

    #[test]
    fn a_computers_name_fits_and_is_never_empty() {
        assert_eq!(fitting_name("ADA-LAPTOP"), "ADA-LAPTOP");
        assert_eq!(
            fitting_name(&"é".repeat(60)).chars().count(),
            COMPUTER_CHARS
        );
        assert_eq!(fitting_name(" a\u{7}\u{200b}b "), "ab");
        assert_eq!(fitting_name("\n"), "A computer");
    }
}
