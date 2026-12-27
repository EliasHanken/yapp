//! The SDK's patch that sends a sound in stereo (third_party/README.md): what it makes of an
//! answer. That it's heard so: `call/share_sound_tests.rs`.

use livekit::webrtc::native::stereo::asks_for_stereo;

const ANSWER: &str = "v=0\r\n\
    a=group:BUNDLE 0 1 2\r\n\
    m=audio 9 UDP/TLS/RTP/SAVPF 111 63\r\n\
    a=mid:0\r\n\
    a=rtpmap:111 opus/48000/2\r\n\
    a=fmtp:111 minptime=10;useinbandfec=1\r\n\
    a=rtpmap:63 red/48000/2\r\n\
    a=fmtp:63 111/111\r\n\
    m=audio 9 UDP/TLS/RTP/SAVPF 111\r\n\
    a=mid:1\r\n\
    a=rtpmap:111 opus/48000/2\r\n\
    a=fmtp:111 minptime=10;stereo=0;useinbandfec=1\r\n\
    m=video 9 UDP/TLS/RTP/SAVPF 96\r\n\
    a=mid:2\r\n\
    a=rtpmap:96 H264/90000\r\n";

fn asks(mids: &[&str]) -> Option<String> {
    let mids: Vec<String> = mids.iter().map(|mid| (*mid).to_owned()).collect();
    asks_for_stereo(ANSWER, &mids)
}

#[test]
fn only_the_section_of_the_sound_asks_for_stereo() {
    let asks = asks(&["1"]).unwrap();
    let changed = ANSWER.replace(
        "minptime=10;stereo=0;useinbandfec=1",
        "minptime=10;useinbandfec=1;stereo=1",
    );
    assert_eq!(asks, changed, "and the microphone's stays as it was");
}

#[test]
fn an_answer_without_such_a_section_stays_as_it_came() {
    assert_eq!(asks(&[]), None);
    assert_eq!(asks(&["2"]), None, "a picture");
    assert_eq!(asks(&["7"]), None);
    let once = asks(&["0"]).unwrap();
    assert_eq!(
        asks_for_stereo(&once, &["0".to_owned()]),
        None,
        "it asks already"
    );
    assert_eq!(asks_for_stereo("", &["0".to_owned()]), None);
}

#[test]
fn one_that_says_nothing_of_opus_yet_does_then() {
    let bare = "v=0\nm=audio 9 X 111\na=mid:0\na=rtpmap:111 OPUS/48000/2\n";
    let asks = asks_for_stereo(bare, &["0".to_owned()]).unwrap();
    assert_eq!(asks, format!("{bare}a=fmtp:111 stereo=1\n"));
}
