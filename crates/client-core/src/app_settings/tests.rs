use std::collections::BTreeSet;
use std::path::PathBuf;

use time::OffsetDateTime;
use url::Url;
use yapp_domain::{ChannelId, Tone, UserId};
use yapp_protocol::http::UserDto;

use super::*;
use crate::call::{
    AudioDevice, AudioDeviceId, AudioDeviceLists, BlurStrength, CameraEffect, CameraQuality,
    CameraSettings, ChatPlace, ChosenCamera, DeviceConnection, EffectSettings, NoiseSuppression,
    PersonVolume, PictureId, PlaysOn,
};
use crate::client::{ClientConfig, ClientHandle, session_storage};
use crate::emoji::SkinTone;
use crate::known_servers::KnownServers;
use crate::session::SavedSession;
use crate::{
    Appearance, Corner, InputSensitivity, NotificationPrefs, PopOutPrefs, QuickCapturePrefs,
    SayMessages, SoundPrefs, StayPrefs, UndoSend, VoiceInput, VoiceSpeed,
};

// Nobody listens there.
const A: &str = "http://127.0.0.1:9";
const B: &str = "http://127.0.0.1:19";

/// One computer, with an account on each of some servers.
struct Computer {
    dir: tempfile::TempDir,
    ida: UserId,
}

impl Computer {
    fn new() -> Computer {
        Computer {
            dir: tempfile::tempdir().unwrap(),
            ida: UserId::new(),
        }
    }

    fn file(&self) -> PathBuf {
        self.dir.path().join(FILE)
    }

    fn text(&self) -> String {
        std::fs::read_to_string(self.file()).unwrap()
    }

    /// YAPP starts: this is its settings, for each client it opens.
    fn starts(&self) -> AppSettings {
        AppSettings::in_dir(self.dir.path())
    }

    /// Open `server`, as it does then. Without settings for the app it's an older YAPP.
    async fn opens(&self, server: &str, app: Option<&AppSettings>) -> ClientHandle {
        let server: Url = server.parse().unwrap();
        let config = ClientConfig {
            app_settings: app.cloned(),
            ..ClientConfig::new(server.clone(), self.dir.path().into())
        };
        let saved = SavedSession {
            token: "token".into(),
            user: UserDto {
                id: self.ida,
                username: "ida".into(),
                display_name: "Ida".into(),
                avatar: None,
                bot: false,
            },
            expires_at: OffsetDateTime::now_utc() + time::Duration::days(1),
            recovery_codes_unsaved: false,
        };
        session_storage(&config).save(&saved).unwrap();
        ClientHandle::restore(config).await.unwrap().unwrap()
    }

    /// The same, and it's the server used last from now on.
    async fn uses(&self, server: &str, app: Option<&AppSettings>) -> ClientHandle {
        let known = KnownServers::in_dir(self.dir.path());
        known.used(&server.parse().unwrap()).unwrap();
        self.opens(server, app).await
    }

    /// In an older YAPP you turned your camera on at `server`, from the preview and with this
    /// `effect`.
    async fn went_on_camera(&self, server: &str, effect: CameraEffect) {
        let client = self.uses(server, None).await;
        client.set_camera_effect(effect);
        client.change_camera_settings(|settings| settings.previewed = true);
        let cache = &client.shared.cache;
        cache.queue_no_pref("video.went_on_with").unwrap();
        // Written in order, so the queued ones are in as well.
        cache.set_pref("after", "it").await.unwrap();
        client.shutdown().await;
    }

    /// An older YAPP was used at `server`, with this look.
    async fn was_used(&self, server: &str, look: Appearance) {
        let client = self.uses(server, None).await;
        client.set_appearance(look).await.unwrap();
        client.shutdown().await;
    }
}

fn device(id: &str, name: &str) -> AudioDevice {
    AudioDevice {
        id: AudioDeviceId::new(id),
        name: name.into(),
        is_default: false,
        connection: DeviceConnection::default(),
        plays_on: PlaysOn::NotKnown,
    }
}

/// Everything there is for the whole app, changed from how it is at first.
async fn change_all_of_the_app(client: &ClientHandle) {
    let (mic, ears) = (device("mic-1", "Desk mic"), device("ears-1", "Headphones"));
    let lists = AudioDeviceLists {
        inputs: vec![mic.clone()],
        outputs: vec![ears.clone()],
    };
    client.shared.calls.set_device_lists(lists);
    client.set_input_device(Some(&mic.id)).await.unwrap();
    client.set_output_device(Some(&ears.id)).await.unwrap();
    client.set_appearance(Appearance::Dark).await.unwrap();
    client
        .set_voice_input(VoiceInput::PushToTalk)
        .await
        .unwrap();
    let sensitivity = InputSensitivity {
        automatic: false,
        threshold_db: -30,
    };
    client.set_input_sensitivity(sensitivity).await.unwrap();
    client.set_noise_suppression(NoiseSuppression::Off);
    client.set_even_voices(false);
    client.set_quieter_shares(false);
    client.set_voice_places(true);
    client.change_camera_settings(|settings| {
        *settings = CameraSettings {
            camera: Some(ChosenCamera {
                id: "cam-1".into(),
                name: "Desk camera".into(),
            }),
            quality: CameraQuality::DataSaver,
            mirror: false,
            show_others: false,
            preview_first: true,
            previewed: true,
        }
    });
    client.set_camera_effect(CameraEffect::Blur(BlurStrength::LIGHT));
    client.change_effect_settings(|settings| {
        *settings = EffectSettings {
            better_light: true,
            keep_in_middle: true,
            ..*settings
        }
    });
    client.set_push_to_talk_key(Some("f13")).await.unwrap();
    client.set_aside_key(Some("f14")).await.unwrap();
    client.set_ask_key(Some("f15")).await.unwrap();
    let capture = QuickCapturePrefs {
        asked: true,
        shortcut: true,
        keys: Some("ctrl-f16".into()),
        offered: true,
    };
    client.set_quick_capture_prefs(&capture).await.unwrap();
    let sounds = SoundPrefs {
        on: false,
        volume: 10,
        calls: false,
        people: false,
        yours: false,
        messages: false,
    };
    client.set_sound_prefs(sounds).await.unwrap();
    let notifications = NotificationPrefs {
        on: false,
        previews: false,
        calls: false,
        say_messages: SayMessages::Never,
    };
    client.set_notification_prefs(notifications).await.unwrap();
    let stay = StayPrefs {
        on: false,
        said: true,
    };
    client.set_stay_prefs(stay).await.unwrap();
    client.set_undo_send(UndoSend::Seconds10).await.unwrap();
    client.set_leaves_when_alone(false).await.unwrap();
    client.set_keeps_call_in_view(false);
    client.keep_stage_share(0.25);
    client.keep_chat_place(ChatPlace::Beside);
    client.set_pop_out_prefs(&PopOutPrefs {
        corner: Corner::TopLeft,
        width: 400,
        share_width: 800,
        display: Some("Desk display".into()),
    });
    client.choose_speech_language("nb-NO").await.unwrap();
    client.set_voice_speed(VoiceSpeed::Double).unwrap();
    client.set_skin_tone(SkinTone::Dark).await.unwrap();
    client.set_short_emoji(false).await.unwrap();
    client.keep_games_out(true);
    client.let_games_inside(false);
    client.keep_docs_tree_hidden(true).unwrap();
}

/// Some of what's the account's: with people and channels in it, and a few that could be
/// taken for the app's.
async fn change_some_of_the_accounts(client: &ClientHandle, room: ChannelId, mo: UserId) {
    client.set_room_bell(room, true).unwrap();
    client.keep_pinned_conversations(&[room]).unwrap();
    client.set_person_volume(mo, PersonVolume::new(40));
    client.set_asked_last(mo).await.unwrap();
    client
        .change_soundboard_prefs(|prefs| {
            prefs.volume = 20;
            prefs.muted.insert(mo);
        })
        .unwrap();
    client.set_hides_app_in_shares(false);
    client.hide_your_share(true);
    client.hide_your_terminal(true);
    client.set_own_tone(Some(Tone::Focus)).await.unwrap();
    client.pretend_previewed();
    // Written in order, so the queued ones are in as well.
    client.shared.cache.set_pref("after", "it").await.unwrap();
}

/// The whole file, word for word. **If this fails because you added a setting or a field:** may
/// it be the same for every server and account on this computer, and does it tell of no server,
/// no person and no channel? Only then is it the app's, and belongs here.
#[tokio::test]
async fn nothing_else_gets_into_the_file() {
    let computer = Computer::new();
    let client = computer.uses(A, Some(&computer.starts())).await;
    let (room, mo) = (ChannelId::new(), UserId::new());
    change_some_of_the_accounts(&client, room, mo).await;
    assert!(!computer.file().exists(), "none of it is the app's");
    change_all_of_the_app(&client).await;
    change_some_of_the_accounts(&client, room, mo).await;
    client.shutdown().await;

    let text = computer.text();
    let file: serde_json::Value = serde_json::from_str(&text).unwrap();
    let expected = serde_json::json!({ "settings": {
        "appearance": r#""dark""#,
        "docs.tree_hidden": "true",
        "emoji.short": "off",
        "emoji.skin_tone": "dark",
        "games.own_window": "true",
        "games.try_inside": "false",
        "notifications": r#"{"on":false,"previews":false,"calls":false,"say_messages":"never"}"#,
        "pop_out": r#"{"corner":"top_left","width":400,"share_width":800,"display":"Desk display"}"#,
        "quick_capture": r#"{"asked":true,"shortcut":true,"keys":"ctrl-f16","offered":true}"#,
        "sounds": r#"{"on":false,"volume":10,"calls":false,"people":false,"yours":false,"messages":false}"#,
        "stage.chat_place": "beside",
        "stage.share_of_window": "0.25",
        "stay": r#"{"on":false,"said":true}"#,
        "undo_send": "10",
        "video.camera_effect": "light_blur",
        "video.camera_settings": r#"{"camera":{"id":"cam-1","name":"Desk camera"},"quality":"data_saver","mirror":false,"show_others":false,"preview_first":true,"previewed":true}"#,
        "video.effect_settings": r#"{"blur":15,"better_light":true,"keep_in_middle":true}"#,
        "voice.aside_key": "f14",
        "voice.ask_key": "f15",
        "voice.ask_language": "nb-NO",
        "voice.even_voices": "off",
        "voice.input": "push_to_talk",
        "voice.input_device": r#"{"id":"mic-1","name":"Desk mic"}"#,
        "voice.input_sensitivity": r#"{"automatic":false,"threshold_db":-30}"#,
        "voice.keep_call_in_view": "off",
        "voice.leave_when_alone": "off",
        "voice.noise_suppression": "off",
        "voice.output_device": r#"{"id":"ears-1","name":"Headphones"}"#,
        "voice.places": "on",
        "voice.push_to_talk_key": "f13",
        "voice.quieter_shares": "off",
        "voice_speed": "2",
    }});
    assert_eq!(file, expected);
    let names = file["settings"].as_object().unwrap().keys();
    let allowed: BTreeSet<_> = FOR_THE_APP.iter().map(|key| key.to_string()).collect();
    assert_eq!(names.cloned().collect::<BTreeSet<_>>(), allowed);
    for theirs in [
        &room.to_string(),
        &mo.to_string(),
        &computer.ida.to_string(),
    ] {
        assert!(!text.contains(theirs.as_str()), "{text}");
    }
    for theirs in ["127.0.0.1", "ida", "token"] {
        assert!(!text.to_lowercase().contains(theirs), "{text}");
    }
}

/// Copying passes the same gate, whatever the account's data has.
#[tokio::test]
async fn copying_takes_only_whats_the_apps() {
    let computer = Computer::new();
    let older = computer.uses(A, None).await;
    let (room, mo) = (ChannelId::new(), UserId::new());
    change_some_of_the_accounts(&older, room, mo).await;
    older.set_undo_send(UndoSend::Off).await.unwrap();
    older.shutdown().await;
    computer
        .uses(A, Some(&computer.starts()))
        .await
        .shutdown()
        .await;
    let file: serde_json::Value = serde_json::from_str(&computer.text()).unwrap();
    let settings = file["settings"].as_object().unwrap();
    assert_eq!(settings.len(), FOR_THE_APP.len());
    let set = settings.iter().filter(|(_, value)| !value.is_null());
    let set: Vec<_> = set
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    assert_eq!(set, [("undo_send", Some("off"))]);
}

#[tokio::test]
async fn whats_there_is_copied_once_from_the_server_used_last() {
    let computer = Computer::new();
    computer.was_used(B, Appearance::Light).await;
    computer.was_used(A, Appearance::Dark).await;

    let app = computer.starts();
    // Another is opened first: nothing is copied from that one, and its own counts.
    let b = computer.opens(B, Some(&app)).await;
    assert_eq!(b.appearance(), Appearance::Light);
    assert!(!computer.file().exists());
    let a = computer.opens(A, Some(&app)).await;
    assert_eq!(a.appearance(), Appearance::Dark);
    assert_eq!(b.appearance(), Appearance::Dark, "they share it now");
    b.set_appearance(Appearance::System).await.unwrap();
    assert_eq!(a.appearance(), Appearance::System);
    a.shutdown().await;
    b.shutdown().await;

    // Never again, whichever was used last.
    computer.was_used(A, Appearance::Dark).await;
    let a = computer.uses(A, Some(&computer.starts())).await;
    assert_eq!(a.appearance(), Appearance::System, "the file counts");
    a.shutdown().await;
}

/// Until 0.0.18.
#[tokio::test]
async fn an_older_yapp_finds_what_was_changed_and_what_was_there() {
    let computer = Computer::new();
    computer.was_used(B, Appearance::Light).await;
    computer.was_used(A, Appearance::Dark).await;
    let app = computer.starts();
    let a = computer.uses(A, Some(&app)).await;
    a.set_undo_send(UndoSend::Off).await.unwrap();
    a.set_noise_suppression(NoiseSuppression::Off);
    a.shutdown().await;

    let a = computer.opens(A, None).await;
    assert_eq!(a.appearance(), Appearance::Dark);
    assert_eq!(a.undo_send(), UndoSend::Off);
    assert_eq!(a.noise_suppression(), NoiseSuppression::Off);
    let b = computer.opens(B, None).await;
    assert_eq!(b.appearance(), Appearance::Light, "not touched");
    assert_eq!(b.undo_send(), UndoSend::default());
    a.shutdown().await;
    b.shutdown().await;
}

/// Somebody hides YAPP, their share and their terminal in one account, and the one used last
/// shows them. Nothing of that changes without a word.
#[tokio::test]
async fn what_hides_something_of_yours_stays_the_accounts() {
    let computer = Computer::new();
    let hides = |client: &ClientHandle| {
        (
            client.hides_app_in_shares(),
            client.your_share_hidden(),
            client.your_terminal_hidden(),
        )
    };
    for (server, hidden) in [(B, true), (A, false)] {
        let older = computer.uses(server, None).await;
        older.set_hides_app_in_shares(hidden);
        older.hide_your_share(hidden);
        older.hide_your_terminal(hidden);
        older
            .set_own_tone(hidden.then_some(Tone::Focus))
            .await
            .unwrap();
        older.shutdown().await;
    }
    let app = computer.starts();
    let a = computer.uses(A, Some(&app)).await;
    let b = computer.opens(B, Some(&app)).await;
    assert_eq!(hides(&a), (false, false, false));
    assert_eq!(hides(&b), (true, true, true));
    assert_eq!((a.own_tone(), b.own_tone()), (None, Some(Tone::Focus)));
    a.shutdown().await;
    b.shutdown().await;
}

/// The file is there from before some settings became the app's.
#[tokio::test]
async fn what_became_the_apps_later_is_copied_from_the_server_used_last() {
    let computer = Computer::new();
    for (server, tone) in [(B, SkinTone::Light), (A, SkinTone::Dark)] {
        let older = computer.uses(server, None).await;
        older.set_skin_tone(tone).await.unwrap();
        older.keep_games_out(server == A);
        older.shutdown().await;
    }
    std::fs::write(
        computer.file(),
        r#"{"settings":{"appearance":"\"light\""}}"#,
    )
    .unwrap();
    let app = computer.starts();
    let a = computer.uses(A, Some(&app)).await;
    let b = computer.opens(B, Some(&app)).await;
    for client in [&a, &b] {
        assert_eq!(client.appearance(), Appearance::Light);
        assert_eq!(client.skin_tone(), SkinTone::Dark);
        assert!(client.games_go_out());
    }
    a.shutdown().await;
    b.shutdown().await;
}

#[tokio::test]
async fn signing_out_leaves_the_apps_settings_and_takes_the_accounts() {
    let computer = Computer::new();
    let app = computer.starts();
    let a = computer.uses(A, Some(&app)).await;
    a.set_push_to_talk_key(Some("f13")).await.unwrap();
    a.hide_your_share(true);
    a.logout().await.unwrap();
    // At once, as somebody else, and after a start.
    let b = computer.uses(B, Some(&app)).await;
    assert_eq!(b.push_to_talk_key().as_deref(), Some("f13"));
    b.logout().await.unwrap();
    let a = computer.uses(A, Some(&computer.starts())).await;
    assert_eq!(a.push_to_talk_key().as_deref(), Some("f13"));
    assert!(!a.your_share_hidden());
    a.shutdown().await;
}

#[tokio::test]
async fn a_damaged_file_is_made_again_from_the_accounts_data() {
    for damaged in ["", "{", "\0\0\0\0", r#"{"settings":{"appearance":"\"li"#] {
        let computer = Computer::new();
        computer.was_used(A, Appearance::Dark).await;
        std::fs::write(computer.file(), damaged).unwrap();
        let a = computer.uses(A, Some(&computer.starts())).await;
        assert_eq!(a.appearance(), Appearance::Dark, "{damaged:?}");
        assert!(computer.text().contains("dark"), "{damaged:?}");
        // Damaged or gone while it runs: it's whole again with the next change.
        for gone in [false, true] {
            match gone {
                true => std::fs::remove_file(computer.file()).unwrap(),
                false => std::fs::write(computer.file(), damaged).unwrap(),
            }
            a.set_undo_send(UndoSend::Off).await.unwrap();
            let text = computer.text();
            assert!(text.contains("dark") && text.contains(r#""off""#), "{text}");
        }
        a.shutdown().await;
    }
}

/// A newer YAPP keeps it another way, or it can't be read: it stays as it is, and the
/// account's data has everything.
#[tokio::test]
async fn a_file_that_cant_be_read_is_left_alone_and_settings_still_work() {
    let another_way = r#"{"version":2,"settings":[["appearance","light"]]}"#;
    for a_folder in [false, true] {
        let computer = Computer::new();
        computer.was_used(A, Appearance::Dark).await;
        match a_folder {
            true => std::fs::create_dir(computer.file()).unwrap(),
            false => std::fs::write(computer.file(), another_way).unwrap(),
        }
        let a = computer.uses(A, Some(&computer.starts())).await;
        assert_eq!(a.appearance(), Appearance::Dark);
        a.set_appearance(Appearance::System).await.unwrap();
        assert_eq!(a.appearance(), Appearance::System);
        a.shutdown().await;
        let a = computer.uses(A, Some(&computer.starts())).await;
        assert_eq!(a.appearance(), Appearance::System, "after a start too");
        a.shutdown().await;
        match a_folder {
            true => assert!(computer.file().is_dir()),
            false => assert_eq!(computer.text(), another_way),
        }
    }
}

#[tokio::test]
async fn what_a_newer_yapp_added_stays_and_whats_missing_is_copied() {
    let computer = Computer::new();
    let older = computer.uses(A, None).await;
    older.set_appearance(Appearance::Dark).await.unwrap();
    older.set_undo_send(UndoSend::Off).await.unwrap();
    older.shutdown().await;
    // `undo_send` wasn't the app's yet.
    let file = r#"{"settings":{"appearance":null,"scent":"roses"},"more":[1]}"#;
    std::fs::write(computer.file(), file).unwrap();
    let a = computer.uses(A, Some(&computer.starts())).await;
    assert_eq!(a.appearance(), Appearance::System, "known to be unset");
    assert_eq!(a.undo_send(), UndoSend::Off);
    a.shutdown().await;
    let file: serde_json::Value = serde_json::from_str(&computer.text()).unwrap();
    assert_eq!(file["settings"]["scent"], "roses");
    assert_eq!(file["more"], serde_json::json!([1]));
}

/// Somebody has blur in one account and nothing in the one used last. Nothing is behind them in
/// both then, which the first hasn't seen.
#[tokio::test]
async fn nobodys_room_shows_by_surprise() {
    let computer = Computer::new();
    let blur = CameraEffect::Blur(BlurStrength::LIGHT);
    computer.went_on_camera(B, blur).await;
    computer.went_on_camera(A, CameraEffect::None).await;

    let app = computer.starts();
    let a = computer.uses(A, Some(&app)).await;
    assert!(!a.camera_previews_first(), "as it was");
    let b = computer.opens(B, Some(&app)).await;
    assert_eq!(b.camera_effect(), CameraEffect::None);
    assert!(b.camera_previews_first());
    // Once seen, it's as it was there too, also after a start.
    b.pretend_previewed();
    a.shutdown().await;
    b.shutdown().await;
    let b = computer.uses(B, Some(&computer.starts())).await;
    assert!(!b.camera_previews_first());

    // And later: changed in one, and then on camera in the other.
    b.set_camera_effect(blur);
    b.shutdown().await;
    let app = computer.starts();
    let a = computer.uses(A, Some(&app)).await;
    assert_eq!(a.camera_effect(), blur);
    assert!(a.camera_previews_first());
    a.shutdown().await;
}

#[tokio::test]
async fn with_the_same_behind_you_in_both_accounts_nobody_is_asked_again() {
    let computer = Computer::new();
    for server in [B, A] {
        computer.went_on_camera(server, CameraEffect::None).await;
    }
    let app = computer.starts();
    let a = computer.uses(A, Some(&app)).await;
    let b = computer.opens(B, Some(&app)).await;
    assert!(!a.camera_previews_first());
    assert!(!b.camera_previews_first());
    a.change_camera_settings(|settings| settings.preview_first = true);
    assert!(a.camera_previews_first(), "as you chose");
    a.shutdown().await;
    b.shutdown().await;
}

/// The app's settings say that there was a preview. That was the other account's.
#[tokio::test]
async fn an_account_that_never_had_its_preview_has_it_first() {
    let computer = Computer::new();
    computer.went_on_camera(A, CameraEffect::default()).await;
    let app = computer.starts();
    let a = computer.uses(A, Some(&app)).await;
    for _start in 0..2 {
        let b = computer.opens(B, Some(&app)).await;
        assert!(b.camera_previews_first());
        // Writes all of them, also where an older YAPP finds them.
        b.change_camera_settings(|settings| settings.mirror = !settings.mirror);
        b.shutdown().await;
    }
    a.shutdown().await;
}

/// The picture is the account's. For the others it's strong blur, and never the bare room
/// that was chosen before.
#[tokio::test]
async fn your_own_picture_behind_you_stays_the_accounts() {
    let computer = Computer::new();
    let picture = CameraEffect::YourPicture(PictureId::new());
    let a = computer.uses(A, Some(&computer.starts())).await;
    a.set_camera_effect(CameraEffect::None);
    a.set_camera_effect(picture);
    a.shutdown().await;
    assert!(!computer.text().contains(OWN_PICTURE));

    let app = computer.starts();
    let a = computer.uses(A, Some(&app)).await;
    assert_eq!(a.camera_effect(), picture);
    let b = computer.opens(B, Some(&app)).await;
    assert_eq!(b.camera_effect(), CameraEffect::default());
    a.set_camera_effect(CameraEffect::None);
    a.shutdown().await;
    b.shutdown().await;
    let a = computer.uses(A, Some(&computer.starts())).await;
    assert_eq!(a.camera_effect(), CameraEffect::None);
    a.shutdown().await;
}

/// Something stands in the way for a while.
#[tokio::test]
async fn what_couldnt_be_saved_is_tried_again() {
    let computer = Computer::new();
    let a = computer.uses(A, Some(&computer.starts())).await;
    a.set_undo_send(UndoSend::Off).await.unwrap();
    std::fs::remove_file(computer.file()).unwrap();
    std::fs::create_dir(computer.file()).unwrap();
    a.set_appearance(Appearance::Dark).await.unwrap();
    assert_eq!(a.appearance(), Appearance::Dark);
    std::fs::remove_dir(computer.file()).unwrap();
    a.shutdown().await;
    let b = computer.uses(B, Some(&computer.starts())).await;
    assert_eq!(
        (b.appearance(), b.undo_send()),
        (Appearance::Dark, UndoSend::Off)
    );
    b.shutdown().await;
}

/// For this user only, with nothing left lying about, and the last of many changes counts.
#[tokio::test]
async fn a_dragged_slider_ends_where_it_was_let_go() {
    let computer = Computer::new();
    let a = computer.uses(A, Some(&computer.starts())).await;
    for strength in BlurStrength::LIGHT.get()..=BlurStrength::MOST.get() {
        a.set_camera_effect(CameraEffect::Blur(BlurStrength::new(strength)));
    }
    a.shutdown().await;
    let a = computer.uses(A, Some(&computer.starts())).await;
    assert_eq!(a.camera_effect(), CameraEffect::Blur(BlurStrength::MOST));
    a.shutdown().await;
    let files = std::fs::read_dir(computer.dir.path()).unwrap();
    let files: BTreeSet<_> = files.map(|file| file.unwrap().file_name()).collect();
    assert_eq!(
        files,
        ["instances", "servers.json", FILE].map(Into::into).into()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(computer.file()).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o600);
    }
}
