//! Hearing where games may be played ([`yapp_web_game::held`]): our update host says it, and the
//! last word is kept for when it can't be reached. As with updates, asking says nothing about
//! who asks.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::watch;
use yapp_web_game::held::Word;

use crate::error::ClientError;
use crate::session::save_file;
use crate::updater::{UpdateCheck, UpdateCheckConfig};

/// How often a word is asked for: what's turned off reaches every app that runs within this.
const EVERY: Duration = Duration::from_secs(3 * 60 * 60);
/// And after a time nobody answered.
const SOON: Duration = Duration::from_secs(10 * 60);

/// The word about games, kept in a file.
pub struct GamesWord {
    host: UpdateCheck,
    file: PathBuf,
    word: Option<Word>,
}

impl GamesWord {
    pub async fn open(host: UpdateCheckConfig, file: PathBuf) -> Result<GamesWord, ClientError> {
        let host = UpdateCheck::new(host)?;
        let word = GamesWord::kept(&file);
        Ok(GamesWord { host, file, word })
    }

    /// The word in `file`, for before anybody is asked. It's one small file, so it's read at once.
    pub fn kept(file: &Path) -> Option<Word> {
        Word::read(&std::fs::read(file).ok()?)
    }

    /// What was heard last.
    pub fn word(&self) -> Option<&Word> {
        self.word.as_ref()
    }

    /// Asks for a new word. False if nobody answered: then the last one still counts, for as
    /// long as it does. Of an answer that is no word only what's turned off outlives.
    pub async fn ask(&mut self) -> bool {
        let said = match self.host.games_word().await {
            Ok(said) => said,
            Err(e) => {
                tracing::warn!(error = %e, "no word about games");
                return false;
            }
        };
        self.word = Word::read(&said).or_else(|| {
            tracing::warn!("what was said about games is no word");
            self.word.take().map(Word::only_off)
        });
        if let Some(word) = &self.word
            && let Err(e) = keep(self.file.clone(), word).await
        {
            tracing::warn!(error = %e, "the word about games isn't kept");
        }
        true
    }

    /// Asks for as long as anybody listens, and says after each time what counts, also if it's
    /// the same: a word grows old by itself.
    pub async fn follow(mut self, say: watch::Sender<Option<Word>>) {
        say.send_replace(self.word.clone());
        loop {
            let wait = match self.ask().await {
                true => EVERY,
                false => SOON,
            };
            if say.send(self.word.clone()).is_err() {
                return;
            }
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = say.closed() => return,
            }
        }
    }
}

/// Whole or not at all: half a word would be none.
async fn keep(file: PathBuf, word: &Word) -> Result<(), String> {
    let text = serde_json::to_vec(word).map_err(|e| e.to_string())?;
    let kept = tokio::task::spawn_blocking(move || save_file(&file, &text)).await;
    kept.map_err(|e| e.to_string())?.map_err(|e| e.to_string())
}
