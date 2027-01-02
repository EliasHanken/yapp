//! A bot in a room, against a YAPP server and a media server made up here, on a clock that only
//! goes on when everything waits (tokio's paused time): nothing here waits for real, and a slow
//! computer changes nothing.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::FutureExt as _;
use tokio::time::{Instant, sleep};
use yapp_bot::types::ErrorCode;
use yapp_bot::{Error, HearsVoice as _, VoiceNews};
use yapp_domain::{ChannelId, UserId};
use yapp_protocol::bot_voice::{PlaceEnded, PlaceResponse, SpeakPass};

use crate::media::{LineNews, Loss};
use crate::server::Server;
use crate::sound::{FRAME, FRAME_TIME, Fill, Frame, Samples, Source, pipe};
use crate::testing::{Ears, Next};
use crate::voice::{JoinError, Voice};
use crate::{Done, Over, Room, State};

const PASS: &str = "the-pass-7f3a";
const SECOND: Duration = Duration::from_secs(1);
const TOLD: Duration = Duration::from_millis(1);

/// A YAPP server that takes the bot in, unless told otherwise.
#[derive(Clone, Default)]
struct Made {
    is: Arc<Mutex<Is>>,
}

#[derive(Default)]
struct Is {
    /// What was asked, in order.
    asked: Vec<String>,
    /// What to answer to the next ones that enter; after these, they come in.
    answers: VecDeque<Error>,
    has_place: bool,
    /// How long it takes to answer.
    takes: Duration,
    /// So many goodbyes don't reach it.
    unheard: usize,
}

impl Made {
    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.is.lock().unwrap().asked)
    }

    fn refuses(&self, errors: impl IntoIterator<Item = Error>) {
        self.is.lock().unwrap().answers.extend(errors);
    }
}

fn refusal(status: u16, code: ErrorCode) -> Error {
    let message = "no".into();
    Error::Api {
        status,
        code,
        message,
        retry_after: None,
    }
}

#[async_trait]
impl Server for Made {
    async fn enter(
        &self,
        _: ChannelId,
        playing: Option<&str>,
        new_pass: bool,
    ) -> yapp_bot::Result<PlaceResponse> {
        let takes = {
            let mut is = self.is.lock().unwrap();
            let how = if new_pass { "enter" } else { "say" };
            is.asked.push(format!("{how} {}", playing.unwrap_or("-")));
            is.takes
        };
        sleep(takes).await;
        let mut is = self.is.lock().unwrap();
        if let Some(e) = is.answers.pop_front() {
            return Err(e);
        }
        let came = !std::mem::replace(&mut is.has_place, true);
        Ok(PlaceResponse {
            since: time::OffsetDateTime::UNIX_EPOCH,
            pass: (came || new_pass).then(|| SpeakPass {
                url: "wss://media.example.org".into(),
                token: PASS.into(),
            }),
        })
    }

    async fn leave(&self, _: ChannelId) -> yapp_bot::Result<()> {
        let mut is = self.is.lock().unwrap();
        is.asked.push("leave".into());
        if is.unheard > 0 {
            is.unheard -= 1;
            return Err(refusal(503, ErrorCode::Internal));
        }
        is.has_place = false;
        Ok(())
    }

    async fn who_is_in(&self, _: ChannelId, all: &[UserId]) -> yapp_bot::Result<Vec<UserId>> {
        Ok(all[..1].to_vec())
    }
}

struct Trial {
    server: Made,
    ears: Ears,
    voice: Voice,
    channel: ChannelId,
}

impl Trial {
    fn new() -> Trial {
        let (server, ears) = (Made::default(), Ears::default());
        let voice = Voice::with(Arc::new(server.clone()), Arc::new(ears.clone()));
        Trial {
            server,
            ears,
            voice,
            channel: ChannelId::new(),
        }
    }

    /// In the room, with somebody who listens.
    async fn joined() -> (Trial, Room) {
        let trial = Trial::new();
        let room = trial.voice.join(trial.channel).await.unwrap();
        trial.says(true, true);
        sleep(TOLD).await;
        assert_eq!(trial.server.asked(), ["enter -"]);
        (trial, room)
    }

    fn says(&self, anyone: bool, listened: bool) {
        self.voice.heard(VoiceNews::Room {
            channel: self.channel,
            allowed: true,
            anyone,
            listened,
            everyone: true,
        });
    }

    fn ends(&self, why: PlaceEnded) {
        let channel = self.channel;
        self.voice.heard(VoiceNews::Ended { channel, why });
    }

    /// The first sample of each frame that was sent, and what was sent is forgotten.
    fn heard(&self) -> Vec<i16> {
        let frames = std::mem::take(&mut self.ears.lock().frames);
        frames.iter().map(|(_, frame)| frame[0]).collect()
    }
}

/// Frame n is full of n.
struct Counts(i16);

impl Source for Counts {
    fn fill(&mut self, frame: &mut Frame) -> Fill {
        self.0 += 1;
        frame.fill(self.0);
        Fill::Full
    }
}

fn is_in(state: State) -> bool {
    matches!(state, State::In { .. })
}

/// `heard` goes up one by one, but for frames made soft where the sound was cut: those are 0 or
/// less than their number.
fn nothing_is_missing(heard: &[i16]) {
    for (i, &frame) in heard.iter().enumerate() {
        let number = i as i16 + 1;
        assert!(
            frame == number || frame == 0,
            "frame {number} is {frame}: {heard:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_minute_of_sound_goes_out_in_a_minute_evenly() {
    let (trial, room) = Trial::joined().await;
    let start = Instant::now();
    let minute = Samples::stereo(vec![1; FRAME * 6000]);
    assert_eq!(room.play(minute).await, Done::Played);
    let took = start.elapsed();
    let ahead = Duration::from_millis(50);
    let minute = Duration::from_secs(60);
    assert!(
        took <= minute && took >= minute - ahead - FRAME_TIME,
        "{took:?}"
    );
    let frames = &trial.ears.lock().frames;
    assert_eq!(frames.len(), 6000);
    for (n, (at, _)) in frames.iter().enumerate() {
        let due = (FRAME_TIME * n as u32).saturating_sub(ahead);
        let off = (*at - start).abs_diff(due);
        // Tokio's clock goes by milliseconds.
        assert!(off <= 2 * TOLD, "frame {n} is {off:?} off");
    }
}

#[tokio::test(start_paused = true)]
async fn one_sound_follows_the_other_without_a_gap() {
    let (trial, room) = Trial::joined().await;
    for n in 1..=3 {
        room.play(Samples::stereo(vec![n; FRAME * 20])).await;
    }
    let frames = &trial.ears.lock().frames;
    assert_eq!(frames.len(), 60);
    // Past what's sent ahead at the start, one each 10 ms.
    for two in frames[10..].windows(2) {
        assert!((two[1].0 - two[0].0).abs_diff(FRAME_TIME) <= 2 * TOLD);
    }
}

#[tokio::test(start_paused = true)]
async fn a_pause_sends_nothing_and_the_sound_goes_on_where_it_was() {
    let (trial, room) = Trial::joined().await;
    room.play(Counts(0));
    sleep(SECOND).await;
    room.pause();
    sleep(TOLD).await;
    let sent = trial.ears.lock().frames.len();
    let at = room.position();
    assert!(room.is_paused());
    sleep(60 * SECOND).await;
    assert_eq!(trial.ears.lock().frames.len(), sent);
    assert_eq!(room.position(), at);
    room.resume();
    sleep(SECOND).await;
    nothing_is_missing(&trial.heard());
    assert!(room.position() > at + SECOND / 2);
}

#[tokio::test(start_paused = true)]
async fn it_waits_while_nobody_listens() {
    let trial = Trial::new();
    trial.says(true, false);
    let room = trial.voice.join(trial.channel).await.unwrap();
    room.play(Counts(0));
    sleep(SECOND).await;
    assert_eq!(room.state(), State::In { listened: false });
    assert!(trial.heard().is_empty());
    trial.says(true, true);
    sleep(SECOND).await;
    trial.says(true, false);
    sleep(SECOND).await;
    trial.says(true, true);
    sleep(SECOND).await;
    let heard = trial.heard();
    assert!((190..=215).contains(&heard.len()), "{}", heard.len());
    nothing_is_missing(&heard);
}

#[tokio::test(start_paused = true)]
async fn a_writer_is_held_to_the_speed_of_the_sound() {
    let (_trial, room) = Trial::joined().await;
    let (mut to, sound) = pipe(Duration::from_millis(200));
    let playing = room.play(sound);
    let start = Instant::now();
    for _ in 0..1000 {
        to.write(&[3; FRAME]).await.unwrap();
    }
    let took = start.elapsed();
    let held = Duration::from_millis(300);
    assert!(
        took <= 10 * SECOND && took >= 10 * SECOND - held,
        "{took:?}"
    );
    drop(to);
    assert_eq!(playing.await, Done::Played);
}

#[tokio::test(start_paused = true)]
async fn a_sound_that_runs_dry_is_silence_until_there_is_more() {
    let (trial, room) = Trial::joined().await;
    let (mut to, sound) = pipe(Duration::from_millis(200));
    room.play(sound);
    to.write(&[3; FRAME * 20]).await.unwrap();
    sleep(SECOND).await;
    let heard = trial.heard();
    assert_eq!(
        heard.iter().filter(|&&s| s == 0).count(),
        heard.len() - 20,
        "it begins with the sound itself"
    );
    assert!(
        heard.len() >= 95,
        "silence is sent on time, too: {}",
        heard.len()
    );
    to.write(&[4; FRAME * 20]).await.unwrap();
    sleep(SECOND).await;
    // The first after the silence comes softly.
    assert_eq!(trial.heard().iter().filter(|&&s| s == 4).count(), 19);
    room.stop();
    sleep(TOLD).await;
    assert!(
        to.write(&[5; FRAME]).await.is_err(),
        "whoever writes learns that it's over"
    );
}

#[tokio::test(start_paused = true)]
async fn it_comes_back_after_a_lost_connection_and_goes_on_with_the_song() {
    let (trial, room) = Trial::joined().await;
    room.playing("Paper lanterns");
    room.play(Counts(0));
    sleep(5 * SECOND).await;
    assert_eq!(trial.server.asked(), ["say Paper lanterns"]);
    for loss in [Loss::Broken, Loss::TakenOut] {
        trial.ears.tell(LineNews::Lost(loss));
        sleep(TOLD).await;
        assert_eq!(room.state(), State::Away);
        assert!(is_in(room.until(is_in).await));
        assert_eq!(trial.server.asked(), ["enter Paper lanterns"]);
        sleep(SECOND).await;
    }
    nothing_is_missing(&trial.heard());
    let ears = trial.ears.lock();
    assert_eq!((ears.connected, ears.most), (3, 1), "never two at once");
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_comes_back_by_itself_is_kept_and_one_that_doesnt_isnt() {
    let (trial, room) = Trial::joined().await;
    room.play(Counts(0));
    sleep(SECOND).await;
    trial.ears.tell(LineNews::Down);
    sleep(TOLD).await;
    let sent = trial.ears.lock().frames.len();
    sleep(10 * SECOND).await;
    assert_eq!(trial.ears.lock().frames.len(), sent, "nothing goes nowhere");
    trial.ears.tell(LineNews::Up);
    sleep(SECOND).await;
    nothing_is_missing(&trial.heard());
    assert_eq!((trial.ears.connected(), trial.server.asked().len()), (1, 0));
    trial.ears.tell(LineNews::Down);
    sleep(20 * SECOND).await;
    let ears = trial.ears.lock();
    assert_eq!((ears.connected, ears.most), (2, 1));
}

#[tokio::test(start_paused = true)]
async fn it_keeps_trying_whichever_step_fails() {
    let (trial, room) = Trial::joined().await;
    trial.server.refuses([
        Error::Network("nobody answers".into()),
        refusal(503, ErrorCode::Unavailable),
        refusal(429, ErrorCode::RateLimited),
    ]);
    trial.ears.lock().next = vec![Next::Fails("refused".into()), Next::Hangs];
    trial.ears.lose();
    sleep(TOLD).await;
    assert!(is_in(room.until(is_in).await));
    assert_eq!(trial.server.asked(), ["enter -"; 6]);
    assert_eq!(trial.ears.connected(), 2);
}

#[tokio::test(start_paused = true)]
async fn sent_out_or_no_longer_allowed_is_for_good() {
    for (why, over) in [
        (PlaceEnded::SentOut, Over::SentOut),
        (PlaceEnded::NotAllowed, Over::NotAllowed),
    ] {
        let (trial, room) = Trial::joined().await;
        let playing = room.play(Counts(0));
        // The media server is first to say it, as may well be.
        trial.ears.tell(LineNews::Lost(Loss::TakenOut));
        sleep(TOLD).await;
        trial.ends(why);
        assert_eq!(room.ended().await, over);
        assert_eq!(playing.await, Done::Over);
        assert_eq!(room.play(Counts(0)).await, Done::Over);
        sleep(600 * SECOND).await;
        assert_eq!(trial.server.asked(), [""; 0], "it doesn't even ask");
        assert!(trial.voice.room(trial.channel).is_none());
        assert_eq!(trial.ears.lock().open, 0);
    }
}

#[tokio::test(start_paused = true)]
async fn it_stops_when_the_server_says_no_as_it_comes_back() {
    let (trial, room) = Trial::joined().await;
    trial.server.refuses([refusal(403, ErrorCode::Forbidden)]);
    trial.ears.lose();
    assert_eq!(room.ended().await, Over::NotAllowed);
    assert_eq!(trial.server.asked(), ["enter -"]);
}

#[tokio::test(start_paused = true)]
async fn the_same_bot_from_elsewhere_isnt_fought() {
    let (trial, room) = Trial::joined().await;
    trial.ears.tell(LineNews::Lost(Loss::Replaced));
    assert_eq!(room.ended().await, Over::Replaced);
    assert_eq!(
        trial.server.asked(),
        [""; 0],
        "the place is the other's now"
    );
}

#[tokio::test(start_paused = true)]
async fn an_empty_room_holds_the_song_until_somebody_comes() {
    let (trial, room) = Trial::joined().await;
    room.play(Counts(0));
    sleep(SECOND).await;
    trial
        .server
        .refuses((0..3).map(|_| refusal(409, ErrorCode::RoomEmpty)));
    trial.ends(PlaceEnded::Empty);
    sleep(150 * SECOND).await;
    assert_eq!(room.state(), State::NobodyThere);
    assert!(trial.server.asked().len() <= 3, "a look each minute");
    trial.server.is.lock().unwrap().answers.clear();
    trial.says(true, true);
    assert!(is_in(room.until(is_in).await));
    sleep(SECOND).await;
    nothing_is_missing(&trial.heard());
}

/// Servers on 0.0.15 have one code for every reason why a bot can't play now.
#[tokio::test(start_paused = true)]
async fn an_older_servers_conflict_is_an_empty_room_to_come_back_to() {
    let (trial, room) = Trial::joined().await;
    (trial.server).refuses((0..2).map(|_| refusal(409, ErrorCode::Conflict)));
    trial.ends(PlaceEnded::Empty);
    sleep(90 * SECOND).await;
    assert_eq!(room.state(), State::NobodyThere);
    trial.server.is.lock().unwrap().answers.clear();
    trial.says(true, true);
    assert!(is_in(room.until(is_in).await));
}

#[tokio::test(start_paused = true)]
async fn a_room_that_stays_empty_is_given_up() {
    let (trial, room) = Trial::joined().await;
    room.play(Samples::stereo(vec![1; 960]));
    trial.says(false, false);
    trial.ends(PlaceEnded::Empty);
    // Each look into the empty room is refused.
    trial
        .server
        .refuses((0..100).map(|_| refusal(409, ErrorCode::RoomEmpty)));
    let from = Instant::now();
    let over = tokio::time::timeout(60 * 60 * SECOND, room.ended()).await;
    assert!(over.is_ok(), "it waits for ever");
    assert!(
        (299..400).contains(&from.elapsed().as_secs()),
        "{:?}",
        from.elapsed()
    );
    trial.says(true, true);
    sleep(120 * SECOND).await;
    assert!(trial.voice.room(trial.channel).is_none(), "and stays away");
}

#[tokio::test(start_paused = true)]
async fn a_bot_may_wait_for_somebody_for_ever() {
    let trial = Trial::new();
    let voice = trial.voice.clone().waits_for_somebody(Duration::MAX);
    let room = voice.join(trial.channel).await.unwrap();
    trial.says(false, false);
    trial.ends(PlaceEnded::Empty);
    // Each look into the empty room is refused.
    trial
        .server
        .refuses((0..10_000).map(|_| refusal(409, ErrorCode::RoomEmpty)));
    sleep(24 * 3600 * SECOND).await;
    assert_eq!(room.state(), State::NobodyThere);
    let left = tokio::time::timeout(60 * SECOND, voice.leave_all()).await;
    assert!(left.is_ok(), "it can still leave");
    assert_eq!(room.state(), State::Over(Over::Left));
}

#[tokio::test(start_paused = true)]
async fn two_calls_to_enter_at_once_are_one_place() {
    let trial = Trial::new();
    trial.server.is.lock().unwrap().takes = SECOND;
    let (one, two) = tokio::join!(
        trial.voice.join(trial.channel),
        trial.voice.join(trial.channel)
    );
    let (one, two) = (one.unwrap(), two.unwrap());
    assert!(Arc::ptr_eq(&one.shared, &two.shared));
    assert_eq!(trial.server.asked(), ["enter -"]);
    assert_eq!(trial.ears.connected(), 1);
}

#[tokio::test(start_paused = true)]
async fn if_the_first_of_two_cant_enter_the_second_tries_itself() {
    let trial = Trial::new();
    trial.server.refuses([refusal(409, ErrorCode::RoomEmpty)]);
    let (one, two) = tokio::join!(
        trial.voice.join(trial.channel),
        trial.voice.join(trial.channel)
    );
    assert!(matches!(one, Err(JoinError::NobodyThere)), "{one:?}");
    assert!(two.is_ok());
}

#[tokio::test(start_paused = true)]
async fn sent_out_while_entering_is_out() {
    // While the YAPP server answers, and while the media server does.
    for media in [false, true] {
        let trial = Trial::new();
        match media {
            true => trial.ears.lock().next = vec![Next::Hangs],
            false => trial.server.is.lock().unwrap().takes = 2 * SECOND,
        }
        let sent_out = async {
            sleep(SECOND).await;
            trial.ends(PlaceEnded::SentOut);
        };
        let (joined, ()) = tokio::join!(trial.voice.join(trial.channel), sent_out);
        assert!(
            matches!(joined, Err(JoinError::NotAllowed(_))),
            "{joined:?}"
        );
        sleep(600 * SECOND).await;
        assert_eq!(trial.server.asked(), ["enter -"]);
        assert_eq!(trial.ears.connected(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn why_it_cant_enter_is_told_and_no_place_is_left_behind() {
    let trial = Trial::new();
    trial.server.refuses([
        refusal(403, ErrorCode::Forbidden),
        refusal(409, ErrorCode::RoomEmpty),
        refusal(409, ErrorCode::BotsFull),
        refusal(409, ErrorCode::TooManyRooms),
        Error::Network("nobody answers".into()),
    ]);
    let join = || trial.voice.join(trial.channel);
    assert!(matches!(join().await, Err(JoinError::NotAllowed(_))));
    assert!(matches!(join().await, Err(JoinError::NobodyThere)));
    assert!(matches!(join().await, Err(JoinError::Full)));
    assert!(matches!(join().await, Err(JoinError::TooManyRooms)));
    assert_eq!(trial.server.asked(), ["enter -"; 4]);
    assert!(matches!(join().await, Err(JoinError::Server(_))));
    // It may have been heard after all.
    assert_eq!(trial.server.asked(), ["enter -", "leave"]);
    trial.ears.lock().next = vec![Next::Hangs];
    assert!(matches!(join().await, Err(JoinError::Media(_))));
    assert_eq!(trial.server.asked(), ["enter -", "leave"]);
    assert!(join().await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn giving_up_on_entering_leaves_again() {
    let trial = Trial::new();
    trial.server.is.lock().unwrap().takes = 2 * SECOND;
    let given_up = tokio::time::timeout(SECOND, trial.voice.join(trial.channel)).await;
    assert!(given_up.is_err());
    sleep(5 * SECOND).await;
    // The goodbye never overtakes the hello.
    assert_eq!(trial.server.asked(), ["enter -", "leave"]);
    assert_eq!(trial.ears.connected(), 0);
}

#[tokio::test(start_paused = true)]
async fn leaving_ends_softly_and_entering_again_waits_for_it() {
    let (trial, room) = Trial::joined().await;
    let playing = room.play(Samples::stereo(vec![1000; FRAME * 500]));
    sleep(SECOND).await;
    let (_, again) = tokio::join!(room.leave(), trial.voice.join(trial.channel));
    assert_eq!(playing.await, Done::Over);
    assert_eq!(trial.server.asked(), ["leave", "enter -"]);
    let last = trial.ears.lock().frames.last().unwrap().1;
    assert!(last[0] == 1000 && last[FRAME - 1] < 10, "no click");
    assert!(is_in(again.unwrap().state()));
    assert_eq!(trial.ears.lock().most, 1);
}

#[tokio::test(start_paused = true)]
async fn a_goodbye_nobody_heard_is_said_until_somebody_does() {
    let (trial, room) = Trial::joined().await;
    trial.server.is.lock().unwrap().unheard = 12;
    let from = Instant::now();
    trial.voice.leave_all().await;
    assert!(from.elapsed() < 5 * SECOND, "whoever leaves doesn't wait");
    assert_eq!(room.state(), State::Over(Over::Left));
    drop((room, trial.voice));
    sleep(3600 * SECOND).await;
    assert_eq!(trial.server.asked(), ["leave"; 13]);
    assert!(!trial.server.is.lock().unwrap().has_place);
}

#[tokio::test(start_paused = true)]
async fn a_late_goodbye_doesnt_end_a_new_place() {
    let (trial, room) = Trial::joined().await;
    trial.server.is.lock().unwrap().unheard = 1000;
    room.leave().await;
    sleep(300 * SECOND).await;
    let from = Instant::now();
    let again = trial.voice.join(trial.channel).await.unwrap();
    assert!(from.elapsed() < SECOND, "nor keep it waiting");
    trial.server.asked();
    sleep(300 * SECOND).await;
    assert_eq!(trial.server.asked(), Vec::<String>::new());
    assert!(is_in(again.state()));
}

#[tokio::test(start_paused = true)]
async fn when_every_handle_is_gone_the_bot_leaves() {
    let (trial, room) = Trial::joined().await;
    let Trial { server, voice, .. } = trial;
    drop(voice);
    sleep(SECOND).await;
    assert_eq!(server.asked(), [""; 0], "there's still a room");
    drop(room);
    sleep(SECOND).await;
    assert_eq!(server.asked(), ["leave"]);
}

#[tokio::test(start_paused = true)]
async fn of_many_titles_in_a_row_the_last_is_told_and_the_sound_doesnt_wait() {
    let (trial, room) = Trial::joined().await;
    room.play(Counts(0));
    trial.server.is.lock().unwrap().takes = 9 * SECOND;
    for n in 0..100 {
        room.playing(&format!("Song {n}"));
        sleep(SECOND / 10).await;
    }
    let sent = trial.heard().len();
    assert!(sent >= 990, "{sent} frames in ten seconds");
    sleep(30 * SECOND).await;
    let asked = trial.server.asked();
    assert!(asked.len() <= 3, "{asked:?}");
    assert_eq!(asked.last().unwrap(), "say Song 99");
}

#[tokio::test(start_paused = true)]
async fn words_the_server_wont_have_are_no_reason_to_go() {
    let (trial, room) = Trial::joined().await;
    let refused = || refusal(400, ErrorCode::Filtered);
    trial.server.refuses([refused()]);
    room.playing("Rude");
    sleep(10 * SECOND).await;
    assert_eq!(trial.server.asked(), ["say Rude"]);
    trial.server.refuses([refused()]);
    trial.ears.lose();
    sleep(5 * SECOND).await;
    assert_eq!(trial.server.asked(), ["enter Rude", "enter -"]);
    assert!(is_in(room.state()));
}

#[tokio::test(start_paused = true)]
async fn telling_a_title_finds_out_that_the_place_was_gone() {
    let (trial, room) = Trial::joined().await;
    trial.server.is.lock().unwrap().has_place = false;
    room.playing("Next");
    sleep(10 * SECOND).await;
    assert_eq!(trial.server.asked(), ["say Next", "enter Next"]);
    assert_eq!((trial.ears.connected(), trial.ears.lock().most), (2, 1));
}

#[tokio::test(start_paused = true)]
async fn a_notice_enters_plays_and_leaves() {
    let trial = Trial::new();
    trial.says(true, false);
    let gong = Samples::stereo(vec![7; FRAME * 10]);
    let listens = async {
        sleep(SECOND).await;
        trial.says(true, true);
    };
    let notice = trial.voice.notice(trial.channel, "Dinner", gong.clone());
    let (played, ()) = tokio::join!(notice, listens);
    assert!(played.unwrap());
    assert_eq!(trial.server.asked(), ["enter Dinner", "leave"]);
    assert_eq!(trial.heard().iter().filter(|&&s| s == 7).count(), 10);

    trial.says(true, false);
    let unheard = trial
        .voice
        .notice(trial.channel, "Dinner", gong.clone())
        .await;
    assert!(!unheard.unwrap());
    assert_eq!(trial.server.asked(), ["enter Dinner", "leave"]);
    assert!(trial.heard().is_empty());

    trial.says(true, true);
    let room = trial.voice.join(trial.channel).await.unwrap();
    room.play(Counts(0));
    let busy = trial.voice.notice(trial.channel, "Dinner", gong).await;
    assert!(!busy.unwrap() && is_in(room.state()), "the music goes on");
}

#[tokio::test(start_paused = true)]
async fn leaving_every_room_waits_for_all() {
    let trial = Trial::new();
    for channel in [ChannelId::new(), ChannelId::new()] {
        trial.voice.join(channel).await.unwrap();
    }
    trial.server.asked();
    trial.voice.leave_all().await;
    assert_eq!(trial.server.asked(), ["leave", "leave"]);
    assert_eq!(trial.ears.lock().open, 0);
}

#[tokio::test(start_paused = true)]
async fn the_pass_is_in_no_error_and_no_debug() {
    let trial = Trial::new();
    let why = format!("refused: Bearer {PASS}");
    trial.ears.lock().next = vec![Next::Fails(why)];
    let e = trial.voice.join(trial.channel).await.unwrap_err();
    let room = trial.voice.join(trial.channel).await.unwrap();
    let playing = room.play(Counts(0));
    let printed = format!(
        "{e} {e:?} {room:?} {:?} {playing:?} {:?}",
        trial.voice,
        room.state()
    );
    assert!(!printed.contains(PASS), "{printed}");
    assert!(printed.contains("<redacted>"), "{printed}");
    assert!(playing.now_or_never().is_none());
}
