// YAPP patch: a sound sent in stereo to a side that didn't ask for it.

//! Opus carries one channel unless the receiving side asks for two (`stereo=1` in its
//! answer). LiveKit's server asks for that only of a track announced as stereo, and its SDK
//! (0.13) can't announce one. The server passes packets on as they are, and every app offers
//! to receive two, so it's enough that the sender takes the answer as asking for them.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The tracks sent in stereo, by id, and how many ask for each.
static ASKED: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());

fn asked() -> MutexGuard<'static, BTreeMap<String, usize>> {
    ASKED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// While this lives, a sound is sent in stereo wherever its connection is negotiated: see
/// [`crate::audio_track::RtcAudioTrack::send_in_stereo`].
#[derive(Debug)]
pub struct InStereo {
    track: String,
}

impl InStereo {
    pub(crate) fn new(track: String) -> Self {
        *asked().entry(track.clone()).or_default() += 1;
        InStereo { track }
    }
}

impl Drop for InStereo {
    fn drop(&mut self) {
        let mut asked = asked();
        if let Some(times) = asked.get_mut(&self.track) {
            *times -= 1;
            if *times == 0 {
                asked.remove(&self.track);
            }
        }
    }
}

pub(crate) fn any() -> bool {
    !asked().is_empty()
}

pub(crate) fn wants(track: &str) -> bool {
    asked().contains_key(track)
}

/// `answer` with its sections `mids` asking for Opus in stereo; `None` if that changes
/// nothing.
pub fn asks_for_stereo(answer: &str, mids: &[String]) -> Option<String> {
    let (session, media) = match answer.find("\nm=") {
        Some(at) => answer.split_at(at + 1),
        None => return None,
    };
    let mut changed = false;
    let mut out = String::with_capacity(answer.len() + 16);
    out.push_str(session);
    let mut rest = media;
    while !rest.is_empty() {
        let end = rest.find("\nm=").map_or(rest.len(), |at| at + 1);
        let (section, after) = rest.split_at(end);
        rest = after;
        match section_in_stereo(section, mids) {
            Some(section) => {
                changed = true;
                out.push_str(&section);
            }
            None => out.push_str(section),
        }
    }
    changed.then_some(out)
}

fn section_in_stereo(section: &str, mids: &[String]) -> Option<String> {
    let value = |line: &'_ str, name: &str| line.trim_end().strip_prefix(name).map(str::to_owned);
    let mid = section.lines().find_map(|line| value(line, "a=mid:"))?;
    if !mids.contains(&mid) {
        return None;
    }
    let opus = section.lines().find_map(|line| {
        let map = value(line, "a=rtpmap:")?;
        let (payload, codec) = map.split_once(' ')?;
        codec.to_ascii_lowercase().starts_with("opus/").then(|| payload.to_owned())
    })?;
    let fmtp = format!("a=fmtp:{opus} ");
    let mut found = false;
    let mut out = String::with_capacity(section.len() + 16);
    for line in section.split_inclusive('\n') {
        let said = line.trim_end();
        let Some(params) = said.strip_prefix(&fmtp) else {
            out.push_str(line);
            continue;
        };
        found = true;
        let mut params: Vec<&str> =
            params.split(';').map(str::trim).filter(|p| !p.starts_with("stereo=")).collect();
        params.push("stereo=1");
        out.push_str(&fmtp);
        out.push_str(&params.join(";"));
        out.push_str(&line[said.len()..]);
    }
    if !found {
        let eol = if section.contains("\r\n") { "\r\n" } else { "\n" };
        out.push_str(&format!("{fmtp}stereo=1{eol}"));
    }
    (out != section).then_some(out)
}
