//! Hearing where games may be played ([`yapp_web_game::held`]): our update host says it, and the
//! last word is kept for when it can't be reached. As with updates, asking says nothing about
//! who asks.

use std::path::PathBuf;
use std::time::Duration;

use tokio::sync::watch;
use yapp_web_game::held::Word;

use crate::error::ClientError;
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
        let kept = tokio::fs::read(&file).await.ok();
        let word = kept.and_then(|kept| Word::read(&kept));
        Ok(GamesWord { host, file, word })
    }

    /// What was heard last.
    pub fn word(&self) -> Option<&Word> {
        self.word.as_ref()
    }

    /// Asks for a new word. False if nobody answered: then the last one still counts, for as
    /// long as it does. An answer that is no word takes the last one away.
    pub async fn ask(&mut self) -> bool {
        let said = match self.host.games_word().await {
            Ok(said) => said,
            Err(e) => {
                tracing::warn!(error = %e, "no word about games");
                return false;
            }
        };
        self.word = Word::read(&said);
        let kept = match self.word {
            Some(_) => tokio::fs::write(&self.file, &said).await,
            None => {
                tracing::warn!("what was said about games is no word");
                tokio::fs::remove_file(&self.file).await
            }
        };
        if let Err(e) = kept
            && e.kind() != std::io::ErrorKind::NotFound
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
