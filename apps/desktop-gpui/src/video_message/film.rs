//! What plays: a video's file, got ready once and then opened as often as it's played or
//! jumped in. In tests a made-up one, which every computer can play.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use yapp_media_livekit::videos::{Decoder, Heard, Prepared, Refused};

/// A downloaded video, and what was made of it when it was first played.
pub(super) struct Source {
    file: PathBuf,
    film: Mutex<Option<Arc<Film>>>,
    #[cfg(test)]
    pretend: Option<super::pretend::Film>,
}

pub(super) enum Film {
    Real(Prepared),
    #[cfg(test)]
    Pretend(super::pretend::Film),
}

impl Source {
    pub(super) fn new(file: PathBuf) -> Source {
        Source {
            file,
            film: Mutex::default(),
            #[cfg(test)]
            pretend: super::pretend::Film::wanted(),
        }
    }

    /// Ready to be opened. The first time that reads and writes the whole file, and whoever
    /// asks meanwhile waits for it.
    pub(super) fn film(&self) -> Result<Arc<Film>, Refused> {
        // Set once it's whole: a panic midway leaves nothing half done.
        let mut film = self.film.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(film) = &*film {
            return Ok(film.clone());
        }
        Ok(film.insert(Arc::new(self.prepare()?)).clone())
    }

    fn prepare(&self) -> Result<Film, Refused> {
        #[cfg(test)]
        if let Some(pretend) = self.pretend {
            assert!(self.file.exists(), "it's downloaded first");
            return pretend.prepared().map(Film::Pretend);
        }
        let prepared = match cfg!(target_os = "macos") {
            true => Prepared::new(&self.file),
            false => Prepared::apart(&self.file, super::decoder::program()),
        };
        prepared.map(Film::Real)
    }
}

impl Film {
    pub(super) fn length(&self) -> Duration {
        match self {
            Film::Real(film) => film.about().length,
            #[cfg(test)]
            Film::Pretend(film) => film.length,
        }
    }

    pub(super) fn has_sound(&self) -> bool {
        match self {
            Film::Real(film) => film.about().sound != Heard::None,
            #[cfg(test)]
            Film::Pretend(film) => film.has_sound,
        }
    }

    /// Decodes it `from` this far in, with its sound at `rate` samples a second if that's
    /// wanted.
    pub(super) fn open(
        &self,
        from: Duration,
        rate: Option<u32>,
    ) -> Result<Box<dyn Decoder>, Refused> {
        match self {
            Film::Real(film) => film.open(from, rate),
            #[cfg(test)]
            Film::Pretend(film) => film.open(from, rate),
        }
    }
}
