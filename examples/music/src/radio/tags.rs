//! What plays, as many stations say it between the sound ("ICY"): after every so many bytes
//! comes a length and then `StreamTitle='Ada - Low tide';`.

/// Takes the words out of a station's bytes.
pub struct Tags {
    /// After how much sound words come. Never, for a station without them.
    every: Option<usize>,
    /// How much sound comes until the next.
    left: usize,
    /// How much of the words is still to come, once that's known.
    words_left: Option<usize>,
    words: Vec<u8>,
}

impl Tags {
    pub fn new(every: Option<usize>) -> Tags {
        let every = every.filter(|every| *every > 0);
        Tags {
            every,
            left: every.unwrap_or(0),
            words_left: None,
            words: Vec::new(),
        }
    }

    /// The sound in `bytes`. `said` hears what plays.
    pub fn take(&mut self, mut bytes: &[u8], mut said: impl FnMut(&str)) -> Vec<u8> {
        let Some(every) = self.every else {
            return bytes.to_vec();
        };
        let mut sound = Vec::with_capacity(bytes.len());
        while !bytes.is_empty() {
            if self.left > 0 {
                let (now, later) = bytes.split_at(self.left.min(bytes.len()));
                sound.extend_from_slice(now);
                self.left -= now.len();
                bytes = later;
                continue;
            }
            let left = match self.words_left {
                Some(left) => left,
                None => {
                    let sixteens = usize::from(bytes[0]);
                    bytes = &bytes[1..];
                    sixteens * 16
                }
            };
            let (now, later) = bytes.split_at(left.min(bytes.len()));
            self.words.extend_from_slice(now);
            bytes = later;
            self.words_left = Some(left - now.len());
            if left == now.len() {
                if let Some(title) = title(&self.words) {
                    said(&title);
                }
                self.words.clear();
                self.words_left = None;
                self.left = every;
            }
        }
        sound
    }
}

fn title(words: &[u8]) -> Option<String> {
    let words = String::from_utf8_lossy(words);
    let (_, title) = words.split_once("StreamTitle='")?;
    let (title, _) = title.split_once("';")?;
    crate::words::from_station(title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_come_out_of_the_sound_however_it_is_cut() {
        let mut bytes = b"sound".to_vec();
        bytes.push(0);
        bytes.extend(b"sound");
        let words = b"StreamTitle='It's Ada - Low tide';";
        bytes.push(3);
        bytes.extend(words);
        bytes.extend(vec![0; 48 - words.len()]);
        bytes.extend(b"so");
        for size in 1..bytes.len() {
            let (mut tags, mut heard) = (Tags::new(Some(5)), Vec::new());
            let sound: Vec<u8> = (bytes.chunks(size))
                .flat_map(|part| tags.take(part, |title| heard.push(title.to_owned())))
                .collect();
            assert_eq!(sound, b"soundsoundso", "{size}");
            assert_eq!(heard, ["It's Ada - Low tide"], "{size}");
        }
    }

    #[test]
    fn a_station_without_words_is_all_sound() {
        for every in [None, Some(0)] {
            assert_eq!(Tags::new(every).take(&[1, 2, 3], |_| panic!()), [1, 2, 3]);
        }
    }
}
