//! A message's files in a few words, wherever they stand in for the message: a notice, a
//! quote, a list, a screen reader's row.

use yapp_protocol::http::AttachmentDto;

/// The longest file name said, in characters: the ending of a longer one stays.
const NAME_CHARS: usize = 60;

/// Endings of the common kinds of video, for one that doesn't play here: the server says
/// nothing of it, and here it's only a word.
const VIDEO: [&str; 6] = ["mp4", "mov", "m4v", "webm", "mkv", "avi"];

/// "Photo", "Voice message, 0:12", "Video, 0:24", "Video" or the file's name; "3 photos" or "3 files" for
/// several. `None` without any.
pub(crate) fn files_said(files: &[AttachmentDto]) -> Option<String> {
    let all = |is: fn(&AttachmentDto) -> bool| files.iter().all(is);
    Some(match files {
        [] => return None,
        [one] => match one {
            AttachmentDto {
                voice: Some(voice), ..
            } => crate::voice_message::said(*voice),
            AttachmentDto {
                video: Some(video), ..
            } => crate::video_message::said(*video),
            _ if one.sticker => "Sticker".into(),
            _ if is_photo(one) => "Photo".into(),
            _ if is_video(one) => "Video".into(),
            _ => name_said(&one.name),
        },
        many if all(is_photo) => format!("{} photos", many.len()),
        many if all(is_video) => format!("{} videos", many.len()),
        many => format!("{} files", many.len()),
    })
}

fn is_photo(file: &AttachmentDto) -> bool {
    file.image.is_some() || file.content_type.starts_with("image/")
}

fn is_video(file: &AttachmentDto) -> bool {
    let ending = file.name.rsplit_once('.').map(|(_, end)| end);
    file.video.is_some()
        || file.content_type.starts_with("video/")
        || ending.is_some_and(|end| VIDEO.iter().any(|v| end.eq_ignore_ascii_case(v)))
}

/// A file's name as plain words on one line. It's what someone else called it.
fn name_said(name: &str) -> String {
    let name = crate::invite_offer::plain_line(name);
    let chars: Vec<char> = name.chars().collect();
    match chars.len() {
        0 => "File".into(),
        n if n <= NAME_CHARS => name,
        n => {
            let half = NAME_CHARS / 2;
            let (start, end) = (&chars[..half], &chars[n - half + 1..]);
            start.iter().chain(&['…']).chain(end).collect()
        }
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use yapp_domain::AttachmentId;
    use yapp_protocol::http::{AttachmentDto, ImageInfo};

    /// A file the server won't preview, called `name`.
    pub(crate) fn file(name: &str) -> AttachmentDto {
        AttachmentDto {
            id: AttachmentId::new(),
            name: name.into(),
            size: 1000,
            content_type: "application/octet-stream".into(),
            image: None,
            sticker: false,
            voice: None,
            video: None,
        }
    }

    pub(crate) fn photo() -> AttachmentDto {
        AttachmentDto {
            content_type: "image/jpeg".into(),
            image: Some(ImageInfo {
                width: 400,
                height: 300,
            }),
            ..file("IMG_0412.jpg")
        }
    }
}

#[cfg(test)]
mod tests {
    use yapp_protocol::voice_messages::{VoiceDto, Waveform};

    use super::testing::{file, photo};
    use super::*;

    fn said(files: &[AttachmentDto]) -> String {
        files_said(files).expect("words")
    }

    #[test]
    fn one_is_said_by_what_it_is() {
        assert_eq!(files_said(&[]), None);
        assert_eq!(said(&[photo()]), "Photo");
        assert_eq!(said(&[file("holiday.MP4")]), "Video");
        assert_eq!(said(&[file("budget 2027.xlsx")]), "budget 2027.xlsx");
        let sticker = AttachmentDto {
            sticker: true,
            ..photo()
        };
        assert_eq!(said(&[sticker]), "Sticker");
        let voice = AttachmentDto {
            voice: Some(VoiceDto {
                duration_ms: 12_400,
                waveform: Waveform::new([3; Waveform::PARTS]),
            }),
            ..file("voice.ogg")
        };
        assert_eq!(said(&[voice]), "Voice message, 0:12");
    }

    #[test]
    fn several_are_counted_by_what_they_all_are() {
        assert_eq!(said(&[photo(), photo(), photo()]), "3 photos");
        assert_eq!(said(&[file("a.mov"), file("b.webm")]), "2 videos");
        assert_eq!(said(&[photo(), file("a.mov")]), "2 files");
        assert_eq!(said(&[file("a.txt"), file("b.txt")]), "2 files");
    }

    /// A name is what someone else wrote: one plain line, its ending in sight.
    #[test]
    fn a_name_cant_fool_or_flood_anyone() {
        assert_eq!(said(&[file("in\u{202E}voice\n.pdf")]), "invoice .pdf");
        assert_eq!(said(&[file("\u{200B}")]), "File");
        let long = said(&[file(&format!("{}.exe", "å".repeat(300)))]);
        assert_eq!(long.chars().count(), NAME_CHARS);
        assert!(long.contains('…') && long.ends_with(".exe"), "{long}");
    }
}
