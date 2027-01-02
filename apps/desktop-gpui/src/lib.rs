//! The YAPP desktop app, on GPUI (ADR-0008).
//!
//! `YAPP_FIXTURE=<cache>` opens a fixture with no network (benchmarks); otherwise the
//! saved session is restored, or the sign-in screen shown. `--bench-scroll`,
//! `--bench-switch` and `--bench-thread` run the benchmarks in docs/benchmarks/README.md
//! and write `YAPP_BENCH_OUT`.

#[cfg(any(test, feature = "drawing-bench"))]
// Without a window only some of it is used.
#[cfg_attr(not(test), allow(dead_code))]
mod a11y_tree;
mod activity;
mod agent_word;
mod agents_here;
mod ahead;
mod ai_field;
mod alone;
mod app_card;
mod app_commands;
mod app_components;
mod app_links;
mod app_nodes;
mod app_scopes;
mod app_widgets;
mod appearance;
mod aside;
mod ask;
#[cfg(test)]
mod at_once_tests;
#[cfg(test)]
mod at_rest;
mod at_work;
mod attachments;
mod avatar;
mod ball;
mod bench;
mod beside_chat;
mod blocking;
mod bridge;
mod call_bar;
mod call_box;
mod call_button;
mod call_controls;
mod call_delay;
mod call_details;
mod call_faces;
mod call_in_view;
mod call_lost;
mod call_menu;
mod call_question;
mod call_refusals;
mod calls;
mod camera;
mod camera_choice;
mod camera_dialog;
mod camera_pane;
mod camera_view;
mod catch_up;
mod catching_up;
mod channel_access;
mod channel_editor;
mod channel_events;
mod channel_gone;
mod channel_header;
mod channel_menu;
mod channel_sections;
mod codes_step;
mod coming_back;
mod command_chip;
mod command_form;
mod command_options;
mod composer;
mod composer_notice;
mod composer_palette;
mod composer_rest;
mod composer_tools;
mod confirm;
mod confirming;
mod connecting;
mod connection;
mod crash;
mod crash_offer;
mod crash_sheet;
mod custom_emoji;
mod details;
#[cfg(debug_assertions)]
mod dev_alone;
#[cfg(debug_assertions)]
mod dev_camera;
#[cfg(debug_assertions)]
mod dev_direct;
#[cfg(debug_assertions)]
mod dev_files;
#[cfg(debug_assertions)]
mod dev_screen;
#[cfg(debug_assertions)]
mod dev_update;
mod dm_requests;
mod docs;
mod double_click;
mod draft_gif;
mod draft_pictures;
mod drafts;
#[cfg(feature = "drawing-bench")]
pub mod drawing_bench;
mod dropdown;
mod edit_gif;
mod edit_lost;
mod editing;
mod effects_picker;
mod emoji_picker;
mod ended_unseen;
#[cfg(test)]
mod equal_ids_tests;
mod errors;
mod escape;
mod file_dialog;
mod file_menu;
mod files_said;
mod first_day;
#[cfg(test)]
mod first_frame_tests;
mod first_moves;
mod flags;
mod form;
mod forum_view;
mod forward;
mod friends;
mod gallery;
mod games;
mod gif_images;
mod gif_library;
mod gif_play;
mod gif_shelf;
mod going_here;
#[cfg(test)]
mod hidden_notes_tests;
mod icons;
mod idle;
mod image_viewer;
mod image_zoom;
mod in_browser;
mod in_pieces;
mod in_sight;
mod invite_offer;
mod job;
mod keeping_out;
mod keys;
mod landing;
mod leaving;
mod lifecycle;
mod link_card;
mod links;
mod list_scroll;
mod listen_together;
mod lit_faces;
mod live_call;
mod local_time;
mod logs;
#[cfg(all(debug_assertions, any(test, feature = "drawing-bench")))]
pub mod look;
#[cfg(test)]
mod marks_go_back_tests;
mod member_roles;
mod mention_pills;
mod mentions;
#[cfg(test)]
mod menu_button_tests;
mod message_actions;
mod message_body;
mod message_card;
mod message_list;
mod message_panel;
mod message_row;
mod mic_test;
mod motion;
mod moved;
mod moving_picture;
mod muting;
mod new_direct;
mod new_item;
mod news_said;
mod notice;
mod notifications;
mod number_link;
mod offline_banner;
mod older_yapp;
mod one_at_a_time;
mod one_sign;
mod only_sound;
mod paged;
mod palette;
mod panel_helper;
mod panels;
mod passkey_added;
mod password_sheet;
mod peace;
mod people;
mod person_menu;
mod person_roles;
mod person_volume;
mod pins;
mod play;
mod poll_card;
mod pop_out;
mod popover;
mod presence_choice;
mod profile_bar;
mod profile_card;
mod profile_editor;
mod push_to_talk;
mod quick_capture;
mod quitting;
mod rail;
#[cfg(test)]
mod reach_tests;
mod reactions;
mod recovery_code_made;
mod recovery_sheet;
mod reminders;
mod remote;
mod replies;
mod reply_place;
mod report_sheet;
mod reporting;
mod restarting;
mod rich_text;
mod role_look;
mod room_row;
mod rooms;
mod root;
mod running;
mod saved;
mod scheduling;
mod screen_lock;
mod search;
mod sections;
mod segmented;
mod selectable_text;
mod selection;
mod selection_bar;
mod send_menu;
mod servers;
mod settings;
mod settings_popup;
mod share;
mod share_picker;
mod share_sound;
mod share_video;
mod share_volume;
mod shell;
#[cfg(test)]
mod shell_fixture;
mod sidebar;
mod sign_in;
mod small_moves;
mod soft_height;
mod soundboard;
mod sounds;
mod stage;
mod startup;
mod status;
mod status_sentence;
mod staying;
mod sticker_shelves;
mod sticker_suggestions;
mod still_sending;
mod suggestions;
mod tabbing;
mod terminal_door;
mod terminal_grid;
mod terminal_screen;
mod terminal_start;
mod terminals;
mod text_input;
mod text_layout;
mod text_model;
mod theme;
mod thread_also;
mod thread_follows;
mod thread_panel;
mod thread_summary;
mod thrown;
mod toasting;
mod tone;
mod try_a_bot;
mod trying_out;
mod typing;
mod ui;
mod ui_font;
mod undo_send;
mod unread;
mod unsent;
mod update_notice;
mod updates;
mod video_message;
mod views;
mod voice;
mod voice_host;
mod voice_message;
mod voice_rooms;
mod wake;
mod watch_and_talk;
mod watchers;
mod watching;
mod welcome;
mod welcome_page;
#[cfg(test)]
mod what_is_explained_tests;
#[cfg(test)]
mod what_is_open_tests;
mod whats_new;
mod workspace_apps;
mod workspace_banner;
mod workspace_icon;
mod workspace_menu;
mod your_place;

use gpui::{App, AppContext as _, WindowOptions, px, size};

use yapp_media_livekit::capture::still::platform_stills;
use yapp_single_instance::Start;

use crate::app_links::Arrival;
use crate::root::Root;

/// Whether this build may use the microphone, the speakers and what else is the computer's
/// own. Tests and the app without a window (`look.rs`, `drawing_bench.rs`) never do, on
/// whosever machine they run.
pub(crate) const HAS_DEVICES: bool = !cfg!(any(test, feature = "drawing-bench"));

/// The app, from its start to its end.
pub fn run() {
    // Before anything a second YAPP could disturb: the log, crash reports, the one that runs.
    if video_message::decoder::decoded() {
        return;
    }
    // And how your camera's effect goes: a line or two for each time it's on.
    logs::start("warn,yapp_media_livekit::camera::effects=info");
    // First, so a crash anywhere after is reported (beta slice 8).
    let _crash_handler = crash::start();
    yapp_marks::init();
    yapp_marks::mark("process_start");

    let bench = bench::Mode::from_args(std::env::args());
    let source = match bridge::source_from_env() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("yapp-gpui: {e}");
            std::process::exit(2);
        }
    };
    // Before signing in fills the data folder: is this a first install?
    if let bridge::Source::Live { servers } = &source {
        whats_new::at_launch(servers.data_dir());
        video_message::decoder::sweep();
    }
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("yapp-client")
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("yapp-gpui: starting the client runtime failed: {e}");
            std::process::exit(1);
        }
    };
    let handle = crate::job::Jobs::on(rt.handle());
    let primary = single_instance(&rt, &source);

    // `yapp://` invites, from the command line now and from the system or a later start
    // after; the root view asks about each.
    let (links, link_rx) = tokio::sync::mpsc::unbounded_channel();
    for invite in app_links::from_args(std::env::args()) {
        let _ = links.send(Arrival::Invite(invite));
    }
    if let Some(taking) = primary {
        let links = links.clone();
        rt.spawn(async move {
            let mut primary = match taking {
                Taking::Now(primary) => primary,
                Taking::Later(waiting) => waiting.claim().await,
            };
            loop {
                let handed = primary.next().await;
                let arrivals = std::iter::once(Arrival::Show)
                    .chain(app_links::invites(handed).into_iter().map(Arrival::Invite));
                for arrival in arrivals {
                    if links.send(arrival).is_err() {
                        return;
                    }
                }
            }
        });
    }
    let app = gpui_platform::application().with_assets(icons::Assets);
    app.on_reopen(lifecycle::bring_back);
    app.on_open_urls(move |urls| {
        for invite in app_links::invites(urls) {
            let _ = links.send(Arrival::Invite(invite));
        }
    });
    app.run(move |cx: &mut App| {
        // Before any window or notification: Windows toasts need an AppUserModelID.
        cx.set_app_identity(notifications::APP_ID, notifications::APP_NAME);
        flags::register(cx);
        keys::bind_keys(cx);
        install_quick_capture(cx);
        #[cfg(target_os = "macos")]
        pop_out::ports::install(pop_out::mac::ports(), cx);
        // For now only to try it (#851).
        #[cfg(all(windows, debug_assertions))]
        if let Some(ports) = pop_out::windows::ports() {
            pop_out::ports::install(ports, cx);
        }
        quitting::listen(cx);
        quitting::close_the_client(cx);
        match bridge::data_dir() {
            Ok(dir) => {
                updates::start(&handle, &dir, cx);
                cx.set_global(call_question::kept::Kept::in_dir(&dir));
            }
            Err(e) => log::warn!("updates are off: {e}"),
        }
        if let Err(e) = lifecycle::display_found(cx) {
            lifecycle::no_window(&e);
        }
        screen_lock::watch(cx);
        staying::start(cx);
        startup::install(cx);
        if let bridge::Source::Live { servers } = &source {
            terminal_door::open(servers.data_dir().to_owned(), cx);
        }
        terminal_start::install(cx);
        play::install(cx);
        if let bridge::Source::Live { servers } = &source {
            games::install(&handle, servers.data_dir().to_owned(), cx);
            panel_helper::install(servers.data_dir().to_owned(), cx);
        }
        // Started by Windows, it goes straight to its icon, if it can come back from there.
        let shows = !(startup::by_itself(std::env::args()) && staying::begin_away(cx));
        let inside = size(px(1240.0), px(840.0));
        let (display_id, bounds) = lifecycle::placement(inside, cx);
        let opening = cx.open_window(
            WindowOptions {
                show: shows,
                ..lifecycle::window_options(display_id, bounds)
            },
            move |window, cx| {
                lifecycle::manage(window, cx);
                lifecycle::settle(window, inside, cx);
                cx.new(|cx| Root::new(handle, source, bench, link_rx, window, cx))
            },
        );
        cx.spawn(async move |_| {
            if let Err(e) = opening.await {
                lifecycle::no_window(&format!("{e:#}"));
            }
        })
        .detach();
        if shows {
            cx.activate(true);
        }
    });
    #[cfg(windows)]
    quitting::close_what_is_left();
    drop(rt);
}

/// The narrowest the window gets: the sidebar over the page, and enough of the page beside it to
/// press on.
pub(crate) const NARROWEST_WINDOW: f32 = 560.0;

/// Quick capture gets this system's shortcut, and sees the real screen, or in a debug build what `YAPP_TEST_SCREEN` asks
/// for. Only here: nothing a test runs can reach the screen or take a key.
fn install_quick_capture(cx: &mut App) {
    #[cfg(debug_assertions)]
    let stills = {
        match dev_screen::mode(std::env::var(dev_screen::VAR).ok().as_deref()) {
            Ok(test) => (test.and_then(dev_screen::Mode::stills)).or_else(platform_stills),
            Err(e) => {
                eprintln!("yapp-gpui: {e}");
                std::process::exit(2);
            }
        }
    };
    #[cfg(not(debug_assertions))]
    let stills = platform_stills();
    #[cfg(target_os = "macos")]
    let (float, cover) = (quick_capture::mac::float, quick_capture::mac::cover);
    #[cfg(windows)]
    let (float, cover) = (quick_capture::windows::float, quick_capture::windows::cover);
    #[cfg(not(any(target_os = "macos", windows)))]
    let (float, cover) = (|_: &gpui::Window| None, |_: &gpui::Window| None);
    if let Some(stills) = stills {
        let keys = yapp_global_keys::platform();
        quick_capture::install(
            quick_capture::Ports {
                stills,
                keys,
                float,
                cover,
            },
            cx,
        );
    }
}

/// Whether a start while YAPP runs hands over to it. Windows and Linux start the app
/// again for each `yapp://` link (or a second click on its icon); macOS sends links to
/// the running app itself, so there each start stays as it was.
const HANDS_OVER: bool = cfg!(not(target_os = "macos"));

/// The first start for this server's folder runs the app and takes later starts'
/// links; a later one hands its links (if any) to it and ends here. If the running one
/// takes nothing within a few seconds, this start runs too and takes over the folder
/// once it's free; if the folder can't be locked at all, it runs on its own as before
/// (a warning says why).
fn single_instance(rt: &tokio::runtime::Runtime, source: &bridge::Source) -> Option<Taking> {
    let bridge::Source::Live { servers } = source else {
        // A fixture (benchmarks) has no data folder to share.
        return None;
    };
    if !HANDS_OVER {
        return None;
    }
    let handed = app_links::to_hand_over(std::env::args());
    let folder = bridge::instance_folder(servers);
    match rt.block_on(yapp_single_instance::start(&folder, &handed)) {
        Ok(Start::First(primary)) => Some(Taking::Now(primary)),
        Ok(Start::HandedOver) => std::process::exit(0),
        Ok(Start::Alone(waiting)) => Some(Taking::Later(waiting)),
        Err(e) => {
            log::warn!("no hand-over between starts of the app: {e}");
            None
        }
    }
}

/// How this start takes later starts' links: now, or once the copy that didn't answer
/// has let go of the folder.
enum Taking {
    Now(yapp_single_instance::Primary),
    Later(yapp_single_instance::Waiting),
}
