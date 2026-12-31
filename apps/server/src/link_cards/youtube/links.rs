//! Links to videos on YouTube in a message's text. Only a checked id comes out of here, and
//! where to start, in seconds: every request and address is built from those, so nothing
//! someone writes ever picks where this server calls (T89).

/// Where a video's page is; its id follows.
const PAGE: &str = "https://www.youtube.com/watch?v=";
const SITES: [&str; 3] = [
    "https://www.youtube.com/",
    "https://youtube.com/",
    "https://m.youtube.com/",
];
/// YouTube's short address; the id follows at once.
const SHORT: &str = "https://youtu.be/";
/// How long every id is.
const ID: usize = 11;

/// A video, by the checked parts of a link to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::link_cards) struct Video {
    /// Eleven letters, digits, `_` and `-`.
    pub(super) id: String,
    /// The second it starts at: this link's own, not the video's.
    start: Option<u32>,
}

impl Video {
    /// The video `address` leads to, if it's one's page. A playlist, a channel or a search
    /// is only a link.
    pub(in crate::link_cards) fn at(address: &str) -> Option<Video> {
        let address = address.split_once('#').map_or(address, |(page, _)| page);
        let (page, query) = address.split_once('?').unwrap_or((address, ""));
        let value = |name: &str| {
            let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
            pairs.find(|(n, _)| *n == name).map(|(_, value)| value)
        };
        let id = match page.strip_prefix(SHORT) {
            Some(id) => id,
            None => match SITES.iter().find_map(|site| page.strip_prefix(site))? {
                "watch" => value("v")?,
                page => (page.strip_prefix("shorts/")).or_else(|| page.strip_prefix("live/"))?,
            },
        };
        let start = value("t").or_else(|| value("start")).and_then(seconds);
        Video::of(id).map(|video| Video { start, ..video })
    }

    /// The video with this id, from its beginning; none if it can't be one.
    pub(super) fn of(id: &str) -> Option<Video> {
        let known = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
        (id.len() == ID && id.bytes().all(known)).then(|| Video {
            id: id.to_owned(),
            start: None,
        })
    }

    /// Whether both are the same video, wherever each starts.
    pub(in crate::link_cards) fn is(&self, other: &Video) -> bool {
        self.id == other.id
    }

    /// Its page: an address with nothing in it but the checked parts.
    pub(super) fn page(&self) -> String {
        let start = self.start.map_or(String::new(), |s| format!("&t={s}s"));
        format!("{PAGE}{}{start}", self.id)
    }
}

/// `90` or `90s`. Any other way to write a time starts at the beginning.
fn seconds(text: &str) -> Option<u32> {
    let digits = text.strip_suffix('s').unwrap_or(text);
    let plain = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    plain
        .then(|| digits.parse().ok())
        .flatten()
        .filter(|s| *s > 0)
}

/// Whether `text` could hold a link to a video at all: cheap, for every message.
pub(in crate::link_cards) fn may_hold_videos(text: &str) -> bool {
    text.contains(SHORT) || SITES.iter().any(|site| text.contains(site))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "dQw-_9WgXcQ";

    fn page(address: &str) -> Option<String> {
        Video::at(address).map(|v| v.page().strip_prefix(PAGE).unwrap().to_owned())
    }

    #[test]
    fn every_way_to_link_to_a_video_leads_to_its_one_page() {
        for address in [
            "https://www.youtube.com/watch?v=dQw-_9WgXcQ",
            "https://youtube.com/watch?v=dQw-_9WgXcQ&list=PL1&index=2",
            "https://m.youtube.com/watch?app=desktop&v=dQw-_9WgXcQ",
            "https://www.youtube.com/shorts/dQw-_9WgXcQ",
            "https://www.youtube.com/live/dQw-_9WgXcQ?si=who_shared_it",
            "https://youtu.be/dQw-_9WgXcQ?si=who_shared_it",
            "https://youtu.be/dQw-_9WgXcQ#comments",
        ] {
            assert_eq!(page(address).as_deref(), Some(ID), "{address}");
        }
    }

    #[test]
    fn a_start_is_kept_only_in_plain_seconds() {
        for (query, start) in [
            ("t=90", "&t=90s"),
            ("si=x&t=90s", "&t=90s"),
            ("start=7", "&t=7s"),
            ("t=0", ""),
            ("t=1m30s", ""),
            ("t=-5", ""),
            ("t=s", ""),
            ("t=99999999999", ""),
            ("t=9%26x=1", ""),
        ] {
            let shown = page(&format!("https://youtu.be/{ID}?{query}"));
            assert_eq!(shown, Some(format!("{ID}{start}")), "{query}");
        }
        let at = |start| Video::at(&format!("https://youtu.be/{ID}?t={start}")).unwrap();
        assert!(at(1).is(&at(2)));
        assert_ne!(at(1), at(2));
    }

    /// Nothing but a video's own page, spelled as YouTube does, is ever asked about.
    #[test]
    fn everything_else_is_only_a_link() {
        for address in [
            "http://www.youtube.com/watch?v=dQw-_9WgXcQ",
            "https://www.youtube.com.evil.example/watch?v=dQw-_9WgXcQ",
            "https://www.youtube.com@evil.example/watch?v=dQw-_9WgXcQ",
            "https://evil.example/https://youtu.be/dQw-_9WgXcQ",
            "https://www.youtube.com:8443/watch?v=dQw-_9WgXcQ",
            "https://youtu.be:443/dQw-_9WgXcQ",
            "https://YOUTU.BE/dQw-_9WgXcQ",
            "https://notyoutube.com/watch?v=dQw-_9WgXcQ",
            "https://music.youtube.com/watch?v=dQw-_9WgXcQ",
            "https://www.youtube.com/watch",
            "https://www.youtube.com/watch?v=",
            "https://www.youtube.com/watch?v=dQw-_9WgXc",
            "https://www.youtube.com/watch?v=dQw-_9WgXcQQ",
            "https://www.youtube.com/watch?v=dQw-_9WgXc%51",
            "https://www.youtube.com/watch?v=../../../aa",
            "https://www.youtube.com/watch?v=dQw-_9WgXé",
            "https://www.youtube.com/watch?vv=dQw-_9WgXcQ",
            "https://www.youtube.com/watch/dQw-_9WgXcQ",
            "https://www.youtube.com/playlist?list=PLdQw-_9WgX",
            "https://www.youtube.com/@dQw-_9WgXc",
            "https://www.youtube.com/embed/dQw-_9WgXcQ",
            "https://www.youtube.com/redirect?q=https://youtu.be/dQw-_9WgXcQ",
            "https://www.youtube.com/shorts/dQw-_9WgXcQ/x",
            "https://youtu.be/dQw-_9WgXcQ/../../x",
            "https://youtu.be/",
        ] {
            assert_eq!(page(address), None, "{address}");
        }
    }
}
