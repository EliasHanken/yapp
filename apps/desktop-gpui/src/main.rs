//! The YAPP desktop app, on GPUI (ADR-0008).
//!
//! `YAPP_FIXTURE=<cache>` opens a fixture with no network (benchmarks); otherwise the
//! saved session is restored, or the sign-in screen shown. `--bench-scroll`,
//! `--bench-switch` and `--bench-thread` run the benchmarks in docs/benchmarks/README.md
//! and write `YAPP_BENCH_OUT`.
// Same as yapp-tauri: no console window for Windows release builds (UX, launch parity).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(test)]
mod a11y_tree;
mod activity;
mod app_card;
mod app_commands;
mod app_components;
mod app_links;
mod app_nodes;
mod app_scopes;
mod app_widgets;
mod appearance;
mod attachments;
mod avatar;
mod bench;
mod blocking;
mod bridge;
mod call_controls;
mod call_details;
mod calls;
mod camera;
mod camera_choice;
mod camera_dialog;
mod camera_pane;
mod camera_view;
mod catch_up;
mod catching_up;
mod channel_editor;
mod channel_gone;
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
mod connection;
mod crash;
mod crash_offer;
mod crash_sheet;
mod custom_emoji;
mod details;
#[cfg(debug_assertions)]
mod dev_camera;
#[cfg(debug_assertions)]
mod dev_screen;
mod dm_requests;
mod draft_gif;
mod drafts;
mod dropdown;
mod edit_gif;
mod editing;
mod effects_picker;
mod emoji_picker;
mod errors;
mod escape;
mod first_moves;
mod flags;
mod form;
mod forum_view;
mod forward;
mod friends;
mod gallery;
mod gif_images;
mod gif_library;
mod gif_play;
mod gif_shelf;
mod icons;
mod id_set;
mod idle;
mod image_viewer;
mod image_zoom;
mod in_browser;
mod invite_offer;
mod keeping_out;
mod leaving;
mod lifecycle;
mod link_card;
mod links;
mod list_scroll;
mod lit_faces;
mod live_call;
mod local_time;
mod member_roles;
mod mention_pills;
mod mentions;
mod message_actions;
mod message_body;
mod message_list;
mod message_panel;
mod message_row;
mod mic_test;
mod motion;
mod moved;
mod muting;
mod new_direct;
mod new_item;
mod notifications;
mod offline_banner;
mod one_at_a_time;
mod paged;
mod palette;
mod passkey_added;
mod peace;
mod people;
mod person_menu;
mod person_roles;
mod person_volume;
mod pins;
mod poll_card;
mod popover;
mod profile_card;
mod profile_editor;
mod push_to_talk;
mod quick_capture;
mod quitting;
mod reactions;
mod recovery_sheet;
mod reminders;
mod remote;
mod replies;
mod reply_place;
mod report_sheet;
mod reporting;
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
mod settings;
mod share;
mod share_picker;
mod share_video;
mod shell;
#[cfg(test)]
mod shell_fixture;
mod sign_in;
mod small_moves;
mod sounds;
mod stage;
mod status;
mod status_editor;
mod status_sentence;
mod sticker_shelves;
mod sticker_suggestions;
mod suggestions;
mod tabbing;
#[cfg(unix)]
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
mod toasting;
mod tone;
mod trying_out;
mod typing;
mod ui;
mod ui_font;
mod undo_send;
mod unread;
mod unsent;
mod updates;
mod user_card;
mod views;
mod voice;
mod voice_host;
mod voice_message;
mod watch_and_talk;
mod watching;
mod welcome;
mod welcome_page;
mod whats_new;
mod workspace_apps;
mod workspace_menu;

use gpui::{App, AppContext as _, KeyBinding, WindowBounds, WindowOptions, px, size};

use yapp_media_livekit::capture::still::platform_stills;
use yapp_single_instance::Start;

use crate::app_links::Arrival;
use crate::root::Root;
use crate::shell::{
    AttachFiles, BackToActivity, CloseTopmost, CopyMessage, NextChannel, NextUnread, OpenSettings,
    PrevChannel, PrevUnread, Quit, SwitchWorkspace, ThreadOnLast, ToggleActions, ToggleInspector,
    ToggleSearch, UndoToast,
};
use crate::voice_message::RecordVoiceMessage;

fn main() {
    // Warnings and errors to stderr; `RUST_LOG=yapp_gpui=info` adds startup and window
    // visibility changes. Nothing logged carries a token.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .init();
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
    if let bridge::Source::Live { config } = &source {
        whats_new::at_launch(&config.data_dir);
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
    let handle = rt.handle().clone();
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
        bind_keys(cx);
        text_input::bind_keys(cx);
        form::bind_keys(cx);
        dropdown::bind_keys(cx);
        confirm::bind_keys(cx);
        paged::bind_keys(cx);
        settings::bind_keys(cx);
        running::bind_keys(cx);
        ui::menu::bind_keys(cx);
        call_controls::bind_keys(cx);
        message_row::bind_keys(cx);
        tabbing::bind_keys(cx);
        channel_sections::bind_keys(cx);
        terminal_screen::bind_keys(cx);
        quick_capture::bind_keys(cx);
        install_quick_capture(cx);
        activity::bind_keys(cx);
        quitting::listen(cx);
        catch_up::bind_keys(cx);
        match bridge::data_dir() {
            Ok(dir) => updates::start(&handle, &dir, cx),
            Err(e) => log::warn!("updates are off: {e}"),
        }
        if let Err(e) = lifecycle::display_found(cx) {
            lifecycle::no_window(&e);
        }
        screen_lock::watch(cx);
        #[cfg(unix)]
        if let bridge::Source::Live { config } = &source {
            terminal_door::open(config.data_dir.clone(), cx);
        }
        terminal_start::install(cx);
        let (display_id, bounds) = lifecycle::placement(size(px(1200.0), px(800.0)), cx);
        let opening = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(NARROWEST_WINDOW), px(400.0))),
                display_id,
                focus: true,
                ..Default::default()
            },
            move |window, cx| {
                lifecycle::manage(window, cx);
                cx.new(|cx| Root::new(handle, source, bench, link_rx, window, cx))
            },
        );
        cx.spawn(async move |_| {
            if let Err(e) = opening.await {
                lifecycle::no_window(&format!("{e:#}"));
            }
        })
        .detach();
        cx.activate(true);
    });
    drop(rt);
}

/// The narrowest the window gets: the sidebar, and a message box you can write in.
pub(crate) const NARROWEST_WINDOW: f32 = 560.0;

/// Quick capture gets this system's shortcut, and sees the real screen, or in a debug build what `YAPP_TEST_SCREEN` asks
/// for. Only here: nothing a test runs can reach the screen or take a key.
fn install_quick_capture(cx: &mut App) {
    #[cfg(debug_assertions)]
    let stills = {
        match dev_screen::mode(std::env::var(dev_screen::VAR).ok().as_deref()) {
            Ok(Some(test)) => Some(test.stills()),
            Ok(None) => platform_stills(),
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
    #[cfg(not(target_os = "macos"))]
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
    let bridge::Source::Live { config } = source else {
        // A fixture (benchmarks) has no data folder to share.
        return None;
    };
    if !HANDS_OVER {
        return None;
    }
    let handed = app_links::to_hand_over(std::env::args());
    let folder = bridge::instance_folder(config);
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

fn bind_keys(cx: &mut App) {
    let shell = Some("Shell");
    let mut keys = vec![
        KeyBinding::new("cmd-k", ToggleSearch, shell),
        KeyBinding::new("ctrl-k", ToggleSearch, shell),
        KeyBinding::new("cmd-j", ToggleActions, shell),
        KeyBinding::new("ctrl-j", ToggleActions, shell),
        KeyBinding::new("cmd-u", AttachFiles, shell),
        KeyBinding::new("ctrl-u", AttachFiles, shell),
        KeyBinding::new("cmd-shift-t", ThreadOnLast, shell),
        KeyBinding::new("ctrl-shift-t", ThreadOnLast, shell),
        KeyBinding::new("cmd-shift-r", RecordVoiceMessage, shell),
        KeyBinding::new("ctrl-shift-r", RecordVoiceMessage, shell),
        KeyBinding::new("alt-up", PrevChannel, shell),
        KeyBinding::new("alt-down", NextChannel, shell),
        KeyBinding::new("alt-shift-up", PrevUnread, shell),
        KeyBinding::new("alt-shift-down", NextUnread, shell),
        KeyBinding::new("cmd-,", OpenSettings, shell),
        KeyBinding::new("ctrl-,", OpenSettings, shell),
        KeyBinding::new("cmd-i", ToggleInspector, shell),
        KeyBinding::new("ctrl-i", ToggleInspector, shell),
        KeyBinding::new(
            catching_up::MARK_READ_KEYS,
            catching_up::MarkOpenRead,
            shell,
        ),
        KeyBinding::new("cmd-[", BackToActivity, shell),
        KeyBinding::new("ctrl-[", BackToActivity, shell),
        KeyBinding::new("cmd-shift-f", watch_and_talk::ToggleOnlyPicture, shell),
        KeyBinding::new("ctrl-shift-f", watch_and_talk::ToggleOnlyPicture, shell),
        KeyBinding::new("cmd-z", UndoToast, shell),
        KeyBinding::new("ctrl-z", UndoToast, shell),
        KeyBinding::new("cmd-c", CopyMessage, Some("MessageList")),
        KeyBinding::new("ctrl-c", CopyMessage, Some("MessageList")),
        KeyBinding::new("up", search::SelectPrev, Some("Search")),
        KeyBinding::new("down", search::SelectNext, Some("Search")),
        KeyBinding::new("up", search::SelectPrev, Some("Forward")),
        KeyBinding::new("down", search::SelectNext, Some("Forward")),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("escape", CloseTopmost, shell),
    ];
    const WORKSPACE_KEYS: [(&str, &str); 9] = [
        ("cmd-1", "ctrl-1"),
        ("cmd-2", "ctrl-2"),
        ("cmd-3", "ctrl-3"),
        ("cmd-4", "ctrl-4"),
        ("cmd-5", "ctrl-5"),
        ("cmd-6", "ctrl-6"),
        ("cmd-7", "ctrl-7"),
        ("cmd-8", "ctrl-8"),
        ("cmd-9", "ctrl-9"),
    ];
    for (index, (mac, other)) in WORKSPACE_KEYS.into_iter().enumerate() {
        keys.push(KeyBinding::new(mac, SwitchWorkspace { index }, shell));
        keys.push(KeyBinding::new(other, SwitchWorkspace { index }, shell));
    }
    keys.extend(composer_palette::bindings());
    cx.bind_keys(keys);
}
