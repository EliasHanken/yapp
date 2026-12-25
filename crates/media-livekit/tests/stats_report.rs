//! Call stats that can't be read are an error, not a crash (third_party/README.md, #41).
//! libwebrtc hands its stats over as JSON in a callback from C++, where a panic aborts the
//! whole app.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use livekit::webrtc::RtcErrorType;
use livekit::webrtc::peer_connection_factory::{PeerConnectionFactory, RtcConfiguration};
use livekit::webrtc::stats::{RtcStats, parse_report};

#[track_caller]
fn is_an_error(json: &str) {
    let error = parse_report(json).expect_err("not a report we can read");
    assert!(matches!(error.error_type, RtcErrorType::Internal));
    assert!(error.message.contains("stats"), "{}", error.message);
}

#[test]
fn a_stats_type_we_do_not_know_is_an_error() {
    is_an_error(r#"[{"type":"hologram","id":"H1","timestamp":1}]"#);
}

/// libwebrtc prints doubles with `%.16g`, which writes these as no JSON number.
#[test]
fn a_number_that_is_not_finite_is_an_error() {
    for number in ["nan", "-nan", "inf", "-inf"] {
        is_an_error(&format!(
            r#"[{{"type":"candidate-pair","id":"CP1","timestamp":1,"currentRoundTripTime":{number}}}]"#
        ));
    }
}

#[test]
fn a_report_cut_short_is_an_error() {
    is_an_error(r#"[{"type":"peer-connection","id":"P""#);
}

#[test]
fn no_stats_is_an_empty_report() {
    assert!(parse_report("").unwrap().is_empty());
}

/// By the names libwebrtc gives them, which aren't the ones their fields would have.
#[test]
fn how_long_a_picture_froze_and_paused_is_read() {
    let stats = parse_report(
        r#"[{"type":"inbound-rtp","id":"IT1","timestamp":1,"kind":"video",
            "freezeCount":2,"totalFreezesDuration":1.5,"pauseCount":1,"totalPausesDuration":6.0}]"#,
    )
    .unwrap();
    let [RtcStats::InboundRtp(video)] = &stats[..] else {
        panic!("{stats:?}");
    };
    assert_eq!(video.inbound.total_freeze_duration, 1.5);
    assert_eq!(video.inbound.total_pause_duration, 6.0);
}

#[tokio::test]
async fn a_real_connections_stats_are_read() {
    let connection = PeerConnectionFactory::default()
        .create_peer_connection(RtcConfiguration::default())
        .unwrap();
    let stats = connection.get_stats().await.unwrap();
    assert!(
        stats
            .iter()
            .any(|s| matches!(s, RtcStats::PeerConnection(_))),
        "{stats:?}"
    );
    connection.close();
}
