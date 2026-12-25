//! What is a voice message's file and what isn't, against files built by hand.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use support::{CONTINUED, FIRST, FRAME, LAST, PRE_SKIP, Page, file, head, packet, pages, tags};
use yapp_ogg_opus::{Error, MAX_PACKET_BYTES, Recording, Writer, check};

const MINUTE: Duration = Duration::from_secs(60);

/// What both readers say of `bytes`, which must be the same.
fn read(bytes: &[u8]) -> Result<Duration, Error> {
    let checked = check(bytes, MINUTE);
    let whole = Recording::read(bytes, MINUTE).map(|r| r.length());
    assert_eq!(checked, whole);
    checked
}

fn refused(pages: &[Page], why: Error, what: &str) {
    assert_eq!(read(&file(pages)), Err(why), "{what}");
}

fn samples(n: u64) -> Duration {
    Duration::from_nanos(n * 1_000_000_000 / 48_000)
}

#[test]
fn a_recordings_length_is_what_its_packets_play() {
    let good = file(&pages(&[50, 50, 7], 100));
    let expected = 107 * FRAME - 100 - u64::from(PRE_SKIP);
    assert_eq!(read(&good), Ok(samples(expected)));

    let whole = Recording::read(&good, MINUTE).unwrap();
    assert_eq!(whole.samples(), expected);
    assert_eq!(whole.pre_skip(), PRE_SKIP);
    let sent: Vec<Vec<u8>> = [50, 50, 7]
        .iter()
        .flat_map(|n| (0..*n).map(|i| packet(60 + i)))
        .collect();
    let got: Vec<&[u8]> = whole.packets().collect();
    assert_eq!(got, sent);
    for (i, packet) in got.into_iter().enumerate() {
        assert_eq!(whole.packet(i), Some((packet, FRAME as usize)));
    }
    assert_eq!(whole.packet(107), None);
}

#[test]
fn what_is_written_reads_back_the_same() {
    // Sizes around where a packet needs another segment, and one that fills a page.
    let sizes = [
        1,
        2,
        254,
        255,
        256,
        509,
        510,
        511,
        1275,
        MAX_PACKET_BYTES,
        3,
    ];
    let sent: Vec<Vec<u8>> = (0..20).flat_map(|_| sizes.map(packet)).collect();
    let mut w = Writer::new(PRE_SKIP);
    for p in &sent {
        w.push(p).unwrap();
    }
    let recorded = sent.len() as u64 * FRAME - u64::from(PRE_SKIP) - 959;
    let bytes = w.finish(recorded).unwrap();
    assert_eq!(read(&bytes), Ok(samples(recorded)));
    let whole = Recording::read(&bytes, MINUTE).unwrap();
    assert_eq!(whole.packets().collect::<Vec<_>>(), sent);
}

#[test]
fn a_written_file_is_byte_for_byte_what_the_format_says() {
    let mut w = Writer::new(PRE_SKIP);
    for n in 0..107 {
        w.push(&packet(60 + n % 50)).unwrap();
    }
    let bytes = w.finish(107 * FRAME - 100 - u64::from(PRE_SKIP)).unwrap();
    let mut by_hand = pages(&[50, 50, 7], 100);
    by_hand[1] = Page::new(0, 1, 0, &[tags("YAPP", &[])]);
    for page in &mut by_hand {
        page.stream = 1;
    }
    assert!(bytes == file(&by_hand), "{} bytes", bytes.len());
}

#[test]
fn the_container_costs_a_voice_message_about_two_per_cent() {
    let mut w = Writer::new(PRE_SKIP);
    let audio: usize = (0..3000)
        .map(|_| {
            w.push(&packet(80)).unwrap();
            80
        })
        .sum();
    let bytes = w.finish(3000 * FRAME - 400).unwrap();
    assert!(
        bytes.len() < audio * 1025 / 1000,
        "{} for {audio}",
        bytes.len()
    );
}

#[test]
fn a_writer_refuses_what_a_reader_would() {
    let mut w = Writer::new(PRE_SKIP);
    assert_eq!(w.push(&[]), Err(Error::Packet));
    assert_eq!(w.push(&packet(MAX_PACKET_BYTES + 1)), Err(Error::Packet));
    assert_eq!(
        Writer::new(PRE_SKIP).finish(1),
        Err(Error::Empty),
        "no packets"
    );

    let of_two = |samples: u64| {
        let mut w = Writer::new(PRE_SKIP);
        w.push(&packet(80)).unwrap();
        w.push(&packet(80)).unwrap();
        w.finish(samples).map(|_| ())
    };
    let all = 2 * FRAME - u64::from(PRE_SKIP);
    assert_eq!(of_two(all), Ok(()));
    assert_eq!(
        of_two(all + 1),
        Err(Error::Length),
        "more than the packets hold"
    );
    assert_eq!(of_two(all - 959), Ok(()));
    assert_eq!(
        of_two(all - 960),
        Err(Error::Length),
        "the last packet is all cut off"
    );
    assert_eq!(of_two(0), Err(Error::Empty));
    assert_eq!(of_two(u64::MAX), Err(Error::Length));
}

#[test]
fn every_truncation_is_refused() {
    let whole = file(&pages(&[3, 2], 0));
    assert!(read(&whole).is_ok());
    for end in 0..whole.len() {
        assert!(read(&whole[..end]).is_err(), "cut at {end}");
    }
}

#[test]
fn every_changed_bit_is_refused() {
    let whole = file(&pages(&[2], 0));
    for bit in 0..whole.len() * 8 {
        let mut bad = whole.clone();
        bad[bit / 8] ^= 1 << (bit % 8);
        assert!(read(&bad).is_err(), "bit {bit}");
    }
}

#[test]
fn a_claimed_length_must_be_the_real_one() {
    let with_end = |position: u64| {
        let mut p = pages(&[3, 2], 0);
        p[3].position = position;
        read(&file(&p))
    };
    assert!(with_end(5 * FRAME).is_ok());
    assert!(
        with_end(4 * FRAME + 1).is_ok(),
        "part of the last packet cut off"
    );
    for lie in [
        0,
        1,
        4 * FRAME,
        5 * FRAME + 1,
        48_000 * 3600,
        u64::MAX,
        1 << 63,
    ] {
        assert_eq!(with_end(lie), Err(Error::Length), "{lie}");
    }
    let mut p = pages(&[3, 2], 0);
    p[2].position += 1;
    refused(&p, Error::Length, "a page in the middle");
}

#[test]
fn longer_than_allowed_is_refused_as_soon_as_it_is_known() {
    let second = Duration::from_secs(1);
    let skip = u64::from(PRE_SKIP);
    let of = |packets: usize, cut: u64| file(&pages(&[packets], cut));
    // 51 packets are 48,960 samples; a second is 48,000 after what's skipped.
    let exact = of(51, 51 * FRAME - 48_000 - skip);
    assert_eq!(check(&exact, second), Ok(second));
    let over = of(51, 51 * FRAME - 48_000 - skip - 1);
    assert_eq!(check(&over, second), Err(Error::TooLong));
    // The rest isn't even read: it is damaged, and that isn't what is said.
    let mut long = file(&pages(&[100, 100], 0));
    let end = long.len() - 1;
    long[end] ^= 1;
    assert_eq!(check(&long, second), Err(Error::TooLong));
    assert!(Recording::read(&long, second).is_err());
}

#[test]
fn a_recording_without_sound_is_refused() {
    let headers_only = {
        let mut p = pages(&[], 0);
        p[1].flags = LAST;
        p
    };
    refused(&headers_only, Error::Empty, "no packets");
    // One packet shorter than what a decoder skips.
    let mut p = pages(&[1], 0);
    p[2] = Page::new(LAST, 2, 120, &[vec![16 << 3]]);
    refused(&p, Error::Empty, "all of it skipped");
}

#[test]
fn packets_that_are_empty_or_not_opus_are_refused() {
    for (bad, what) in [
        (vec![], "empty"),
        (vec![31 << 3 | 3], "no frame count"),
        (vec![31 << 3 | 3, 0], "no frames"),
        (vec![31 << 3 | 3, 63], "longer than 120 ms"),
    ] {
        let mut p = pages(&[1], 0);
        p[2] = Page::new(LAST, 2, 2 * FRAME, &[packet(50), bad]);
        refused(&p, Error::Packet, what);
    }
}

#[test]
fn a_packet_may_go_on_over_pages_up_to_a_limit() {
    // One packet of `full` whole segments and a last one, 200 segments to a page.
    let spread = |full: usize| {
        let bytes = packet(full * 255 + 10);
        let mut segments = vec![255; full];
        segments.push(10);
        let mut pages = pages(&[], 0);
        let (mut from, count) = (0, segments.len().div_ceil(200));
        for (i, part) in segments.chunks(200).enumerate() {
            let size: usize = part.iter().map(|s| usize::from(*s)).sum();
            let last = i + 1 == count;
            pages.push(Page {
                flags: if i > 0 { CONTINUED } else { 0 } | if last { LAST } else { 0 },
                position: if last { FRAME } else { u64::MAX },
                stream: 7,
                number: i as u32 + 2,
                segments: part.to_vec(),
                body: bytes[from..from + size].to_vec(),
            });
            from += size;
        }
        (pages, bytes)
    };
    let (p, bytes) = spread(230);
    assert_eq!(read(&file(&p)), Ok(samples(FRAME - u64::from(PRE_SKIP))));
    let whole = Recording::read(&file(&p), MINUTE).unwrap();
    assert_eq!(whole.packets().collect::<Vec<_>>(), [bytes]);
    refused(&spread(241).0, Error::Packet, "over the limit");
    refused(&spread(5000).0, Error::Packet, "a megabyte in one packet");

    let mut p = spread(230).0;
    p[3].flags = LAST;
    refused(&p, Error::Page, "goes on, but doesn't say so");
    let mut p = spread(230).0;
    p[2].position = 0;
    refused(&p, Error::Length, "a position where no packet ends");
    let mut p = pages(&[1, 1], 0);
    p[3].flags |= CONTINUED;
    refused(&p, Error::Page, "says it goes on, but nothing was open");
    let mut p = spread(230).0;
    p.pop();
    p[2].flags = LAST;
    refused(&p, Error::Truncated, "ends in the middle of a packet");
}

#[test]
fn only_one_stream_from_its_start_to_its_end() {
    let good = pages(&[2, 2], 0);
    let mut chained = good.clone();
    chained.extend(good.clone());
    refused(&chained, Error::SeveralStreams, "two files in one");

    let mut other = good[2].clone();
    other.stream = 8;
    let mut woven = good.clone();
    woven.insert(3, other);
    refused(&woven, Error::SeveralStreams, "another stream between");

    let mut second_start = good.clone();
    second_start[2].flags = FIRST;
    refused(&second_start, Error::SeveralStreams, "starts again");

    let mut trailing = file(&good);
    trailing.push(0);
    assert_eq!(
        read(&trailing),
        Err(Error::SeveralStreams),
        "bytes after the end"
    );

    let mut endless = good.clone();
    endless[3].flags = 0;
    refused(&endless, Error::Truncated, "no end");

    let mut gap = good.clone();
    gap.remove(2);
    refused(&gap, Error::Order, "a page is gone");
    let mut twice = good.clone();
    twice.insert(3, good[2].clone());
    refused(&twice, Error::Order, "a page is there twice");
}

#[test]
fn only_a_mono_opus_header_without_gain_will_do() {
    let with_head = |head: Vec<u8>| {
        let mut p = pages(&[2], 0);
        p[0] = Page::new(FIRST, 0, 0, &[head]);
        read(&file(&p))
    };
    assert!(with_head(head(1, 0, 0)).is_ok());
    for channels in [0, 2, 6, 255] {
        assert_eq!(
            with_head(head(channels, 0, 0)),
            Err(Error::Channels(channels))
        );
    }
    for (bad, what) in [
        (head(1, i16::MAX, 0), "127 dB louder"),
        (head(1, -1, 0), "quieter"),
        (head(1, 0, 1), "a channel mapping"),
        (head(1, 0, 0)[..18].to_vec(), "cut short"),
        ([head(1, 0, 0), vec![0]].concat(), "something after it"),
    ] {
        assert_eq!(with_head(bad), Err(Error::Header), "{what}");
    }
    let mut version = head(1, 0, 0);
    version[8] = 16;
    assert_eq!(
        with_head(version),
        Err(Error::Header),
        "a later major version"
    );
    assert_eq!(
        with_head(b"\x01vorbis, not Opus".to_vec()),
        Err(Error::NotOpus)
    );

    let mut p = pages(&[2], 0);
    p[0].flags = 0;
    refused(&p, Error::NotOpus, "doesn't start a stream");
    for not_ogg in [&b""[..], b"RIFF", b"\x89PNG\r\n\x1a\n", b"Ogg"] {
        assert_eq!(read(not_ogg), Err(Error::NotOpus));
    }
}

#[test]
fn comments_with_lying_lengths_are_refused() {
    let with_tags = |tags: Vec<u8>| {
        let mut p = pages(&[2], 0);
        p[1] = Page::new(0, 1, 0, &[tags]);
        read(&file(&p))
    };
    assert!(with_tags(tags("another app", &["TITLE=hello", ""])).is_ok());
    let mut vendor = tags("abc", &[]);
    vendor[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut count = tags("abc", &["a=b"]);
    count[15..19].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut comment = tags("abc", &["a=b"]);
    comment[19..23].copy_from_slice(&4_u32.to_le_bytes());
    for (bad, what) in [
        (vendor, "vendor"),
        (count, "count"),
        (comment, "comment"),
        (b"OpusTags".to_vec(), "nothing in it"),
        (b"NotTagsAtAll".to_vec(), "not comments"),
    ] {
        assert_eq!(with_tags(bad), Err(Error::Header), "{what}");
    }
    let mut p = pages(&[2], 0);
    p[1] = Page::new(0, 1, 0, &[tags("a", &[]), packet(50)]);
    refused(&p, Error::Header, "sound on the comments' page");
}

/// Files that would be slow if anything were done again for each page or packet: a few
/// megabytes of the smallest pages and packets.
#[test]
fn many_tiny_pages_and_packets_are_read_in_one_go() {
    let tiny = vec![16 << 3];
    let day = Duration::from_secs(86_400);
    let count = 100_000;
    let mut p = pages(&[], 0);
    p.extend((1..=count).map(|n| {
        let flags = if n == count { LAST } else { 0 };
        Page::new(flags, n as u32 + 1, n * 120, std::slice::from_ref(&tiny))
    }));
    let bytes = file(&p);
    assert_eq!(
        check(&bytes, day),
        Ok(samples(count * 120 - u64::from(PRE_SKIP)))
    );
    assert_eq!(check(&bytes, MINUTE), Err(Error::TooLong));
    assert_eq!(
        Recording::read(&bytes, day).unwrap().packets().count(),
        count as usize
    );
}

/// What a file made by another program reads as.
fn elsewhere(pages: &[Page]) -> Result<u64, Error> {
    Recording::read_from_elsewhere(&file(pages), MINUTE).map(|r| r.samples())
}

#[test]
fn a_file_from_elsewhere_may_be_stereo_and_loose_about_what_we_dont_need() {
    let good = pages(&[2, 2], 100);
    let length = 4 * FRAME - 100 - u64::from(PRE_SKIP);
    assert_eq!(elsewhere(&good), Ok(length), "what ours reads, it reads");

    let mut stereo = good.clone();
    stereo[0] = Page::new(FIRST, 0, 0, &[head(2, 300, 0)]);
    assert_eq!(elsewhere(&stereo), Ok(length), "two channels and a gain");

    // A cover picture among the comments, over several pages.
    let cover = "a picture".repeat(20_000);
    let comments = tags("someone's program", &[&cover]);
    let mut covered = vec![good[0].clone()];
    let whole = Page::new(0, 1, 0, &[comments]);
    let mut body = whole.body.as_slice();
    for (i, segments) in whole.segments.chunks(255).enumerate() {
        let (here, rest) = body.split_at(segments.iter().map(|s| usize::from(*s)).sum());
        body = rest;
        covered.push(Page {
            flags: if i == 0 { 0 } else { CONTINUED },
            number: 1 + i as u32,
            segments: segments.to_vec(),
            body: here.to_vec(),
            ..whole.clone()
        });
    }
    for page in &good[2..] {
        let number = covered.len() as u32;
        covered.push(Page {
            number,
            ..page.clone()
        });
    }
    assert_eq!(elsewhere(&covered), Ok(length), "a cover picture");

    // Cut out of something longer, so it counts from there; and it never says it's over.
    let mut cut = good.clone();
    cut[2].position += 1_000_000;
    cut[3].position += 1_000_000;
    cut[3].flags = 0;
    let all = 4 * FRAME - u64::from(PRE_SKIP);
    assert_eq!(elsewhere(&cut), Ok(all));
}

#[test]
fn a_file_from_elsewhere_is_still_one_stream_of_opus_that_isnt_too_long() {
    let good = pages(&[2, 2], 0);
    let with_head = |head: Vec<u8>| {
        let mut p = good.clone();
        p[0] = Page::new(FIRST, 0, 0, &[head]);
        elsewhere(&p)
    };
    for channels in [0, 3, 255] {
        assert_eq!(
            with_head(head(channels, 0, 0)),
            Err(Error::Channels(channels))
        );
    }
    let surround = [head(6, 0, 1), vec![4, 2, 0, 4, 1, 2, 3, 5]].concat();
    assert_eq!(with_head(surround), Err(Error::Channels(6)));
    assert_eq!(with_head(head(2, 0, 1)), Err(Error::Header), "a mapping");
    assert_eq!(with_head(b"\x01vorbis".to_vec()), Err(Error::NotOpus));
    assert_eq!(elsewhere(&good[..2]), Err(Error::Empty), "only headers");
    let chained = [good.clone(), good.clone()].concat();
    assert_eq!(elsewhere(&chained), Err(Error::SeveralStreams));
    let mut gap = good.clone();
    gap.remove(2);
    assert_eq!(elsewhere(&gap), Err(Error::Order));
    assert_eq!(elsewhere(&pages(&[50; 62], 0)), Err(Error::TooLong));
}

#[test]
fn packets_of_any_codec_come_out_whole_and_in_order() {
    let packets = [vec![1; 30], vec![2; 700], vec![3; 255], vec![]];
    let given = |bytes: &[u8]| {
        let mut given = Vec::new();
        yapp_ogg_opus::packets::<Error>(bytes, |packet| {
            given.push(packet.to_vec());
            Ok(())
        })
        .map(|position| (position, given))
    };
    let pages = [
        Page::new(FIRST, 0, 0, &packets[..1]),
        Page::new(0, 1, 5, &packets[1..3]),
        Page::new(LAST, 2, 9, &packets[3..]),
    ];
    let good = file(&pages);
    assert_eq!(given(&good), Ok((9, packets.to_vec())));
    // As with any file from elsewhere, nothing needs to say that it ends.
    assert_eq!(given(&file(&pages[..2])).unwrap().0, 5);

    assert_eq!(given(&[]), Err(Error::Truncated));
    assert_eq!(given(&good[..good.len() - 1]), Err(Error::Truncated));
    assert_eq!(given(&file(&pages[1..])), Err(Error::Page));
    let missing = [pages[0].clone(), pages[2].clone()];
    assert_eq!(given(&file(&missing)), Err(Error::Order));
    let twice = [pages.clone(), pages].concat();
    assert_eq!(given(&file(&twice)), Err(Error::SeveralStreams));
    let stopped = yapp_ogg_opus::packets(&good, |_| Err(Error::TooLong));
    assert_eq!(stopped, Err(Error::TooLong));
}
