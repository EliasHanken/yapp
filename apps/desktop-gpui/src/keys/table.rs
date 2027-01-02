//! The table itself, in the order the Shortcuts page shows it. A key someone is shown has a
//! name of its own here, for whoever shows it; the others are only listed.

use super::{Key, Place, Sheet};
use crate::docs::text_editor as page_text;
use crate::panels::lines;
use crate::running::look;
use crate::running::roles::keys as roles;
use crate::shell::{self, CloseTopmost};
use crate::ui::way_back::GoBack;
use crate::ui::{day_grid, grid, menu, scroll_keys, tabs, toolbar};
use crate::{
    activity, call_controls, catch_up, catching_up, channel_events, channel_sections,
    composer_palette, confirm, dm_requests, docs, dropdown, emoji_picker, form, gif_shelf,
    image_viewer, listen_together, message_row, paged, panels, quick_capture, rail, search,
    settings, sidebar, sign_in, soundboard, tabbing, terminal_screen, text_input, voice_message,
    watch_and_talk, your_place,
};

/// Every key there is, by group.
pub const TABLE: &[(Place, &[Key])] = &[
    (Place::Anywhere, ANYWHERE),
    (Place::Channels, CHANNELS),
    (Place::Message, ON_A_MESSAGE),
    (Place::Writing, WRITING),
    (Place::Call, IN_A_CALL),
    (Place::Reading, READING),
    (Place::Lists, LISTS),
    (Place::Usual, USUAL_IN_TEXT),
    (Place::Usual, USUAL_IN_LISTS),
];

/// The window, whatever has the keys in it.
pub const SHELL: &str = "Shell";
/// The window while a game inside YAPP has your keys: Escape stays YAPP's, and what goes with
/// ⌘, or with Ctrl on Windows and Linux. Push-to-talk is heard before any of these.
pub const GAME_HAS_THEM: &str = "Shell InGame";
/// Those that are the game's then.
const SHELL_WITHOUT_GAME: &str = "Shell && !InGame";
const TEXT: &str = "TextInput";
/// Not in a box of one line: what's around that one (a search, a list) has ↑ and ↓.
const MULTILINE: &str = "TextInput && multiline";
/// With text selected: only then do these format, so with nothing selected ⌘K stays the
/// search and ⌘I the details.
const SELECTED: &str = "TextInput && formatting && selected";
/// A box with formatting, selection or not: Code also starts a block.
const FORMATTED: &str = "TextInput && formatting";

/// The GIFs' grid only: other grids have keys of their own.
const ON_A_GIF: &str = "Gifs > Grid";

/// Going back. On a Norwegian keyboard `[` needs ⌥ or AltGr, so that key alone is never
/// ours: macOS moves ⌘[ to a key you can press (⌘Ø there), and Windows and Linux have Alt+←.
/// macOS doesn't: ⌥← is for moving by a word.
const GOES_BACK: &[&str] = if cfg!(target_os = "macos") {
    &["mod-["]
} else {
    &["alt-left", "mod-["]
};

/// Redo, as each system has it: ⇧⌘Z on macOS, Ctrl+Y on Windows. Linux has both.
const REDOES: &[&str] = if cfg!(target_os = "macos") {
    &["mod-shift-z"]
} else if cfg!(target_os = "windows") {
    &["mod-y", "mod-shift-z"]
} else {
    &["mod-shift-z", "mod-y"]
};

/// Quick capture's until you pick others, from any app: on macOS beside the system's own
/// screenshots, ⇧⌘3 to 5. The system binds it (`quick_capture/shortcut.rs`), not we.
pub const CAPTURE_UNTIL_PICKED: &str = if cfg!(target_os = "macos") {
    "cmd-shift-2"
} else {
    "ctrl-shift-2"
};

// Anywhere.

pub const SEARCH: Key = Key::new(&["mod-k"], "Find anything, do anything", SHELL, || {
    Box::new(shell::ToggleSearch)
});
pub const ASK_AI: Key = Key::new(
    &["mod-j"],
    "Ask an agent, or back to the chat",
    SHELL,
    || Box::new(shell::ToggleAi),
);
/// A for "agents". It asks first: next to it is S, for your screen.
pub const STOP_AGENTS: Key = Key::new(&["mod-shift-a"], "Stop all your agents", SHELL, || {
    Box::new(shell::StopAgents)
});
pub const ACTIONS: Key = Key::new(
    &["mod-shift-j"],
    "Actions for what you write",
    SHELL,
    || Box::new(shell::ToggleActions),
);
pub const SETTINGS: Key = Key::new(&["mod-,"], "Settings", SHELL, || {
    Box::new(shell::OpenSettings)
});
pub const DETAILS: Key = Key::new(&["mod-i"], "Show or hide details", SHELL, || {
    Box::new(shell::ToggleInspector)
});
/// In a small window, where it can't be beside the page, it goes over it and away again.
pub const SIDEBAR: Key = Key::new(&["mod-shift-b"], "Show or hide the sidebar", SHELL, || {
    Box::new(sidebar::ToggleSidebar)
});
pub const UNDO: Key = Key::new(&["mod-z"], "Undo what you just did", SHELL, || {
    Box::new(shell::UndoToast)
});
/// Out of an open submenu or menu first, then out of a request or to For you.
pub const BACK: Key = Key::new(GOES_BACK, "Back to where you came from", SHELL, || {
    Box::new(GoBack)
});
pub const BACK_IN_PAGES: Key = Key::new(
    GOES_BACK,
    "Back to the page before, in Settings",
    paged::KEY_CONTEXT,
    || Box::new(GoBack),
);
/// The sign-in window has no shell around it.
pub const BACK_SIGNING_IN: Key = Key::new(
    GOES_BACK,
    "Back to the password, signing in",
    sign_in::KEY_CONTEXT,
    || Box::new(GoBack),
);

/// Before the workspaces' numbers, as Home is over their icons.
pub const YOUR_PLACE: Key = Key::new(&["mod-0"], "Home", SHELL, || {
    Box::new(your_place::OpenYourPlace)
});
/// Its nth key opens the nth workspace.
pub const WORKSPACE: Key = Key::each(
    &[
        "mod-1", "mod-2", "mod-3", "mod-4", "mod-5", "mod-6", "mod-7", "mod-8", "mod-9",
    ],
    "Workspace 1 to 9",
    SHELL,
    |index| Box::new(shell::SwitchWorkspace { index }),
);

pub const FIND_SETTING: Key = Key::new(
    &["mod-f"],
    "Find a page or a setting, in Settings",
    paged::KEY_CONTEXT,
    || Box::new(paged::FindOnPages),
);

const ANYWHERE: &[Key] = &[
    SEARCH,
    ASK_AI,
    STOP_AGENTS,
    ACTIONS,
    SETTINGS,
    BACK,
    BACK_IN_PAGES,
    BACK_SIGNING_IN,
    SIDEBAR,
    DETAILS,
    UNDO,
    Key::new(
        &["mod-s"],
        "Save your changes, in Settings",
        paged::KEY_CONTEXT,
        || Box::new(paged::SaveChanges),
    ),
    FIND_SETTING,
    YOUR_PLACE,
    WORKSPACE,
    Key::anywhere(&["cmd-q"], "Quit YAPP", || Box::new(shell::Quit)),
];

// Channels.

pub const MARK_READ: Key = Key::new(
    &["shift-escape"],
    "Mark this channel as read",
    SHELL,
    || Box::new(catching_up::MarkOpenRead),
)
.on_sheet(Sheet::Channels, 4);

const fn on_arranged(
    keys: &'static [&'static str],
    does: &'static str,
    action: super::Does,
) -> Key {
    Key::new(keys, does, channel_sections::ARRANGED, action).goes_on()
}

pub const NEXT_TAB: Key = Key::new(
    &["ctrl-pagedown"],
    "The next tab, in a channel with panels",
    SHELL,
    || Box::new(panels::NextTab),
)
.goes_on();
pub const PREVIOUS_TAB: Key = Key::new(
    &["ctrl-pageup"],
    "The tab before, in a channel with panels",
    SHELL,
    || Box::new(panels::PreviousTab),
)
.goes_on();

pub const MOVE_UP: Key = on_arranged(&["mod-shift-up"], "Move the channel or section up", || {
    Box::new(channel_sections::MoveUp)
});
pub const MOVE_DOWN: Key = on_arranged(
    &["mod-shift-down"],
    "Move the channel or section down",
    || Box::new(channel_sections::MoveDown),
);

/// The same key as for the details, of what has the keys.
pub const WHATS_THERE: Key = Key::new(
    &["mod-i"],
    "What's going on in a community, on its icon",
    rail::ICON_CONTEXT,
    || Box::new(rail::WhatsThere),
);

const CHANNELS: &[Key] = &[
    Key::new(&["alt-up"], "Channel above", SHELL, || {
        Box::new(shell::PrevChannel)
    })
    .goes_on(),
    Key::new(&["alt-down"], "Channel below", SHELL, || {
        Box::new(shell::NextChannel)
    })
    .goes_on()
    .on_sheet(Sheet::Channels, 2),
    Key::new(&["alt-shift-up"], "Unread channel above", SHELL, || {
        Box::new(shell::PrevUnread)
    })
    .goes_on(),
    Key::new(&["alt-shift-down"], "Unread channel below", SHELL, || {
        Box::new(shell::NextUnread)
    })
    .goes_on()
    .on_sheet(Sheet::Channels, 1),
    MARK_READ,
    Key::new(
        &["ctrl-tab"],
        "The last place you were, and back",
        SHELL,
        || Box::new(shell::LastPlace),
    )
    .on_sheet(Sheet::Channels, 3),
    NEXT_TAB,
    PREVIOUS_TAB,
    MOVE_UP,
    MOVE_DOWN,
    WHATS_THERE,
];

// On a message.

const fn on_message(keys: &'static [&'static str], does: &'static str, action: super::Does) -> Key {
    Key::new(keys, does, message_row::LIST_CONTEXT, action)
}

pub const TO_MESSAGES: Key = Key::new(
    &["shift-tab"],
    "Go to the messages",
    // From a message box only (a command's chip takes ⇧Tab itself); every other box keeps
    // ⇧Tab moving focus back.
    "TextInput && Composer && !reports_start",
    || Box::new(message_row::FocusRows),
)
.goes_on()
.on_sheet(Sheet::Writing, 6);
pub const REACT: Key = on_message(&["e"], "React", || Box::new(message_row::ReactToMessage))
    .on_sheet(Sheet::Messages, 2);
pub const REPLY: Key = on_message(&["r"], "Reply", || Box::new(message_row::ReplyToMessage))
    .on_sheet(Sheet::Messages, 1);
pub const THREAD: Key = on_message(&["t"], "Reply in a thread", || {
    Box::new(message_row::ThreadOnMessage)
})
.on_sheet(Sheet::Messages, 3);
pub const SAVE: Key = on_message(&["s"], "Save for later", || {
    Box::new(message_row::SaveMessage)
})
.on_sheet(Sheet::Messages, 4);
pub const PIN: Key =
    on_message(&["p"], "Pin", || Box::new(message_row::PinMessage)).on_sheet(Sheet::Messages, 5);
pub const DELETE: Key = on_message(&["backspace"], "Delete", || {
    Box::new(message_row::DeleteMessage)
});
pub const EDIT: Key = on_message(&["mod-e"], "Edit", || Box::new(message_row::EditRow));
pub const COPY_MESSAGE: Key = on_message(&["mod-c"], "Copy", || Box::new(shell::CopyMessage));

const ON_A_MESSAGE: &[Key] = &[
    TO_MESSAGES,
    REPLY,
    REACT,
    on_message(&["."], "Your last reaction again", || {
        Box::new(message_row::ReactAgain)
    })
    .on_sheet(Sheet::Messages, 6),
    THREAD,
    on_message(
        &["enter"],
        "The likeliest: try again, its thread or its picture",
        || Box::new(message_row::OpenRow),
    )
    .on_sheet(Sheet::Messages, 7),
    SAVE,
    PIN,
    EDIT,
    COPY_MESSAGE,
    DELETE,
    on_message(&["space"], "Play a voice message or video", || {
        Box::new(message_row::PlayRow)
    }),
    on_message(&["m"], "More", || Box::new(message_row::RowMore)).on_sheet(Sheet::Messages, 8),
    on_message(&["a"], "The author's menu", || {
        Box::new(message_row::RowAuthor)
    }),
    on_message(&["escape"], "Back to writing", || {
        Box::new(message_row::LeaveRows)
    }),
];

// While you write.

/// In a code block too, where it's a new line: held down, ⇧Enter goes on.
pub const SEND: Key = Key::new(&["enter"], "Send", TEXT, || Box::new(text_input::Enter));
pub const NEW_LINE: Key = Key::new(&["shift-enter"], "New line", MULTILINE, || {
    Box::new(text_input::Newline)
})
.goes_on();
pub const SEND_NOW: Key = Key::new(&["mod-enter"], "Send now, no waiting", MULTILINE, || {
    Box::new(text_input::SendNow)
});
/// In a box with something in it, ↑ is a line up.
pub const EDIT_LAST: Key = Key::new(
    &["up"],
    "Edit your last message, in an empty box",
    MULTILINE,
    || Box::new(text_input::Up),
)
.goes_on()
.on_sheet(Sheet::Writing, 4);
pub const ATTACH: Key = Key::new(&["mod-u"], "Attach a file", SHELL, || {
    Box::new(shell::AttachFiles)
})
.on_sheet(Sheet::Writing, 2);
pub const RECORD: Key = Key::new(&["mod-shift-r"], "Voice message", SHELL, || {
    Box::new(voice_message::RecordVoiceMessage)
})
.on_sheet(Sheet::Writing, 3);
/// While you reply it moves the reply between here and the thread.
pub const THREAD_ON_LAST: Key = Key::new(
    &["mod-shift-t"],
    "Thread on the newest message",
    SHELL,
    || Box::new(shell::ThreadOnLast),
)
.on_sheet(Sheet::Writing, 5);
pub const BOLD: Key = Key::new(&["mod-b"], "Bold, with text selected", SELECTED, || {
    Box::new(text_input::FormatBold)
});
pub const ITALIC: Key = Key::new(&["mod-i"], "Italic, with text selected", SELECTED, || {
    Box::new(text_input::FormatItalic)
});
pub const LINK: Key = Key::new(&["mod-k"], "Link, with text selected", SELECTED, || {
    Box::new(text_input::FormatLink)
});
pub const CODE: Key = Key::new(&["mod-shift-c"], "Code", FORMATTED, || {
    Box::new(text_input::FormatCode)
});

pub const GIFS: Key = Key::new(&["mod-shift-g"], "GIFs", SHELL, || {
    Box::new(shell::OpenGifs)
})
.on_sheet(Sheet::Writing, 1);
pub const SEND_GIF: Key = Key::new(&["mod-enter"], "Send the GIF at once", ON_A_GIF, || {
    Box::new(gif_shelf::SendGif)
});
pub const STAR_GIF: Key = Key::new(
    &["mod-s"],
    "Keep the GIF as a favorite, or not",
    ON_A_GIF,
    || Box::new(gif_shelf::StarGif),
);

const fn picker_kind(
    keys: &'static [&'static str],
    does: &'static str,
    action: super::Does,
) -> Key {
    Key::new(keys, does, emoji_picker::PICKER_CONTEXT, action)
}

const WRITING: &[Key] = &[
    SEND,
    NEW_LINE,
    SEND_NOW,
    EDIT_LAST,
    GIFS,
    SEND_GIF,
    STAR_GIF,
    picker_kind(&["mod-1"], "Emoji and stickers, in the picker", || {
        Box::new(emoji_picker::PickKind { digit: 1 })
    }),
    picker_kind(&["mod-2"], "Emoji, in the picker", || {
        Box::new(emoji_picker::PickKind { digit: 2 })
    }),
    picker_kind(&["mod-3"], "Stickers, in the picker", || {
        Box::new(emoji_picker::PickKind { digit: 3 })
    }),
    picker_kind(&["mod-4"], "GIFs, in the picker", || {
        Box::new(emoji_picker::PickKind { digit: 4 })
    }),
    ATTACH,
    RECORD,
    THREAD_ON_LAST,
    BOLD,
    ITALIC,
    CODE,
    Key::new(&["mod-e"], "Code, with text selected", SELECTED, || {
        Box::new(text_input::FormatCode)
    }),
    LINK,
    Key::new(
        &["ctrl-cmd-space"],
        "The system's emoji, on a Mac",
        TEXT,
        || Box::new(text_input::ShowCharacterPalette),
    ),
];

// In a call.

pub const MUTE: Key = Key::new(&["mod-shift-m"], "Microphone on or off", SHELL, || {
    Box::new(call_controls::ToggleMicrophone)
})
.on_sheet(Sheet::Call, 1);
pub const DEAFEN: Key = Key::new(&["mod-shift-d"], "Sound on or off", SHELL, || {
    Box::new(call_controls::ToggleDeafen)
})
.on_sheet(Sheet::Call, 2);
pub const CAMERA: Key = Key::new(&["mod-shift-e"], "Camera on or off", SHELL, || {
    Box::new(call_controls::ToggleCamera)
})
.on_sheet(Sheet::Call, 3);
pub const SHARE: Key = Key::new(
    &["mod-shift-s"],
    "Share your screen, or stop",
    SHELL,
    || Box::new(call_controls::ToggleShare),
)
.on_sheet(Sheet::Call, 4);
/// O for "other": another window, for those who watch already.
pub const SWITCH_SHARE: Key = Key::new(
    &["mod-shift-o"],
    "Show another screen or window in your share",
    SHELL,
    || Box::new(call_controls::SwitchShare),
);
pub const STOP_EVERYTHING: Key =
    Key::new(&["mod-."], "Stop everything you're sending", SHELL, || {
        Box::new(call_controls::StopEverything)
    })
    .on_sheet(Sheet::Call, 5);
pub const ONLY_PICTURE: Key = Key::new(&["mod-shift-f"], "Only the picture", SHELL, || {
    Box::new(watch_and_talk::ToggleOnlyPicture)
})
.on_sheet(Sheet::Call, 6);
/// P for "Play a sound": S is the screen's.
pub const SOUNDS: Key = Key::new(
    &["mod-shift-p"],
    "Open or close the call's sounds",
    SHELL,
    || Box::new(soundboard::ToggleSounds),
)
.on_sheet(Sheet::Call, 7);
/// It never shares anything.
pub const LISTEN: Key = Key::new(
    &["mod-shift-l"],
    "Listen to the sound someone shares, or stop",
    SHELL,
    || Box::new(listen_together::ToggleListening),
)
.on_sheet(Sheet::Call, 8);

/// A tile popped out of your call, once a click or the search gave it the keyboard
/// (`pop_out/tile.rs`).
pub const TILE_BACK: Key = Key::heard(&["escape"], "A popped-out tile back into the call");
pub const TILE_LARGER: Key = Key::heard(&["+", "="], "A popped-out tile larger");
pub const TILE_SMALLER: Key = Key::heard(&["-"], "A popped-out tile smaller");

// On a tile of your call, while it has the keys (`stage/moving.rs`).
pub const STAGE_NEXT: Key = Key::heard(
    &["left", "right", "up", "down"],
    "To the next tile, on a call's stage",
);
// In the order of `Way::ALL`.
pub const STAGE_MOVE: Key = Key::heard(
    &["shift-left", "shift-right", "shift-up", "shift-down"],
    "Move a tile, on a call's stage",
);
pub const STAGE_BIGGER: Key = Key::heard(&["+", "="], "A tile bigger, on a call's stage");
pub const STAGE_AS_OTHERS: Key = Key::heard(&["-"], "A tile as the others, on a call's stage");
pub const STAGE_HIDE: Key = Key::heard(&["h"], "Hide or show what a tile shares");
pub const STAGE_TIDY: Key = Key::heard(&["0"], "All tiles as at the start");

const IN_A_CALL: &[Key] = &[
    MUTE,
    DEAFEN,
    CAMERA,
    SHARE,
    SWITCH_SHARE,
    STOP_EVERYTHING,
    ONLY_PICTURE,
    SOUNDS,
    LISTEN,
    STAGE_NEXT,
    STAGE_MOVE,
    STAGE_BIGGER,
    STAGE_AS_OTHERS,
    STAGE_HIDE,
    STAGE_TIDY,
    TILE_BACK,
    TILE_LARGER,
    TILE_SMALLER,
    Key::new(
        &["down"],
        "The settings of a button in your call",
        toolbar::KEY_CONTEXT,
        || Box::new(menu::ShowMenu),
    ),
];

// Reading: For you, Events, Catch up, pictures, shared terminals and lines on a panel.

pub const DONE: Key = Key::heard(&["e"], "Done with it, in For you");
pub const JOIN_EVENT: Key = Key::heard(&["j"], "Join an event's voice room, in For you");

pub const CATCH_UP_DONE: Key = Key::heard(&["e"], "Done with it, catching up");
pub const CATCH_UP_REPLY: Key = Key::heard(&["r"], "Reply, catching up");
pub const CATCH_UP_LATER: Key = Key::heard(&["l"], "Later, catching up");
pub const CATCH_UP_MUTE: Key = Key::heard(&["m"], "Mute it, catching up");

pub const VIDEO_SOUND: Key = Key::heard(&["m"], "Sound off or on, in a video");

pub const PICTURE_BEFORE: Key = Key::heard(&["left"], "The picture before");
pub const PICTURE_AFTER: Key = Key::heard(&["right"], "The picture after");
pub const PICTURE_LARGER: Key = Key::heard(&["+", "="], "A picture larger");
pub const PICTURE_SMALLER: Key = Key::heard(&["-"], "A picture smaller");
pub const PICTURE_ACTUAL: Key = Key::heard(&["1"], "A picture at its actual size");
pub const PICTURE_FITTED: Key = Key::heard(&["0"], "A picture fitted to the window");
pub const PICTURE_COPY: Key = Key::new(
    &["mod-c"],
    "Copy the picture you opened",
    image_viewer::KEY_CONTEXT,
    || Box::new(image_viewer::CopyImage),
);

const fn in_terminal(
    keys: &'static [&'static str],
    does: &'static str,
    action: super::Does,
) -> Key {
    Key::new(keys, does, terminal_screen::KEY_CONTEXT, action)
}

const fn in_lines_of(
    keys: &'static [&'static str],
    does: &'static str,
    action: super::Does,
) -> Key {
    Key::new(keys, does, lines::KEY_CONTEXT, action)
}
pub const LAST_LINE: Key = in_lines_of(&["end"], "The last line, in lines on a panel", || {
    read_to(grid::Step::Last)
})
.goes_on();
pub const COPY_LINES: Key = in_lines_of(
    &["mod-c"],
    "Copy what's marked, in lines on a panel",
    || Box::new(lines::Copy),
);

fn read_to(to: grid::Step) -> Box<dyn gpui::Action> {
    Box::new(lines::Go { to, marks: false })
}

fn mark_to(to: grid::Step) -> Box<dyn gpui::Action> {
    Box::new(lines::Go { to, marks: true })
}

const READING: &[Key] = &[
    DONE,
    JOIN_EVENT,
    Key::new(
        &["g"],
        "Going, or not, in Events",
        channel_events::PAGE_CONTEXT,
        || Box::new(channel_events::ToggleGoing),
    ),
    Key::new(
        &["i"],
        "Interested, or not, in Events",
        channel_events::PAGE_CONTEXT,
        || Box::new(channel_events::ToggleInterested),
    ),
    Key::new(
        &["j"],
        "Join its voice room once people gather, in Events",
        channel_events::PAGE_CONTEXT,
        || Box::new(channel_events::JoinVoice),
    ),
    CATCH_UP_DONE,
    CATCH_UP_REPLY,
    CATCH_UP_LATER,
    CATCH_UP_MUTE,
    VIDEO_SOUND,
    Key::new(
        &["space", "pagedown"],
        "Read on, catching up",
        catch_up::CONTEXT,
        || Box::new(catch_up::ReadOn),
    )
    .goes_on(),
    Key::new(
        &["shift-space", "pageup"],
        "Read back, catching up",
        catch_up::CONTEXT,
        || Box::new(catch_up::ReadBack),
    )
    .goes_on(),
    PICTURE_BEFORE,
    PICTURE_AFTER,
    PICTURE_LARGER,
    PICTURE_SMALLER,
    PICTURE_ACTUAL,
    PICTURE_FITTED,
    PICTURE_COPY,
    in_terminal(&["up"], "A line up, in a terminal", || {
        Box::new(terminal_screen::LineUp)
    })
    .goes_on(),
    in_terminal(&["down"], "A line down, in a terminal", || {
        Box::new(terminal_screen::LineDown)
    })
    .goes_on(),
    in_terminal(&["left"], "To the left, in a terminal", || {
        Box::new(terminal_screen::ColumnsLeft)
    })
    .goes_on(),
    in_terminal(&["right"], "To the right, in a terminal", || {
        Box::new(terminal_screen::ColumnsRight)
    })
    .goes_on(),
    in_terminal(&["pageup"], "A page up, in a terminal", || {
        Box::new(terminal_screen::PageUp)
    })
    .goes_on(),
    in_terminal(&["pagedown"], "A page down, in a terminal", || {
        Box::new(terminal_screen::PageDown)
    })
    .goes_on(),
    in_terminal(&["home"], "The start, in a terminal", || {
        Box::new(terminal_screen::ToStart)
    })
    .goes_on(),
    in_terminal(&["end"], "The end, in a terminal", || {
        Box::new(terminal_screen::ToEnd)
    })
    .goes_on(),
    in_lines_of(&["up"], "A line up, in lines on a panel", || {
        read_to(grid::Step::Up)
    })
    .goes_on(),
    in_lines_of(&["down"], "A line down, in lines on a panel", || {
        read_to(grid::Step::Down)
    })
    .goes_on(),
    in_lines_of(&["left"], "To the left, in lines on a panel", || {
        read_to(grid::Step::Left)
    })
    .goes_on(),
    in_lines_of(&["right"], "To the right, in lines on a panel", || {
        read_to(grid::Step::Right)
    })
    .goes_on(),
    in_lines_of(&["pageup"], "A page up, in lines on a panel", || {
        read_to(grid::Step::PageUp)
    })
    .goes_on(),
    in_lines_of(&["pagedown"], "A page down, in lines on a panel", || {
        read_to(grid::Step::PageDown)
    })
    .goes_on(),
    in_lines_of(&["home"], "The first line, in lines on a panel", || {
        read_to(grid::Step::First)
    })
    .goes_on(),
    LAST_LINE,
    in_lines_of(&["shift-up"], "Mark a line up, in lines on a panel", || {
        mark_to(grid::Step::Up)
    })
    .goes_on(),
    in_lines_of(
        &["shift-down"],
        "Mark a line down, in lines on a panel",
        || mark_to(grid::Step::Down),
    )
    .goes_on(),
    in_lines_of(
        &["shift-pageup"],
        "Mark a page up, in lines on a panel",
        || mark_to(grid::Step::PageUp),
    )
    .goes_on(),
    in_lines_of(
        &["shift-pagedown"],
        "Mark a page down, in lines on a panel",
        || mark_to(grid::Step::PageDown),
    )
    .goes_on(),
    in_lines_of(
        &["shift-home"],
        "Mark up to the first line, in lines on a panel",
        || mark_to(grid::Step::First),
    )
    .goes_on(),
    in_lines_of(
        &["shift-end"],
        "Mark down to the last line, in lines on a panel",
        || mark_to(grid::Step::Last),
    )
    .goes_on(),
    in_lines_of(&["mod-a"], "Mark them all, in lines on a panel", || {
        Box::new(lines::All)
    }),
    COPY_LINES,
    in_lines_of(&["escape"], "Back to the panel, in its lines", || {
        Box::new(lines::Leave)
    }),
];

// Lists and menus.

pub const PICK: Key = in_grid(&["enter", "space"], "Pick it", || Box::new(grid::Pick));
pub const CLOSE: Key = Key::new(&["escape"], "Close one thing", SHELL, || {
    Box::new(CloseTopmost)
});

const LISTS: &[Key] = &[
    Key::anywhere(&["shift-f10", "menu"], "The right-click menu", || {
        Box::new(menu::ShowMenu)
    })
    .on_sheet(Sheet::Channels, 5),
    Key::new(&["tab"], "The next thing", SHELL, || {
        Box::new(tabbing::NextControl)
    })
    .goes_on(),
    Key::new(&["shift-tab"], "The thing before", SHELL, || {
        Box::new(tabbing::PreviousControl)
    })
    .goes_on(),
    CLOSE,
    Key::new(
        &["down"],
        "From the search box to what it found, in the picker",
        emoji_picker::PICKER_CONTEXT,
        || Box::new(emoji_picker::IntoGrid),
    )
    .goes_on(),
];

// What any app does.

const fn in_text(keys: &'static [&'static str], does: &'static str, action: super::Does) -> Key {
    Key::new(keys, does, TEXT, action)
}

const fn in_lines(keys: &'static [&'static str], does: &'static str, action: super::Does) -> Key {
    Key::new(keys, does, MULTILINE, action)
}

/// In the text of a page.
const fn in_page(keys: &'static [&'static str], does: &'static str, action: super::Does) -> Key {
    Key::new(keys, does, "TextInput && PageText", action)
}

pub const STRIKE: Key = in_page(&["mod-shift-x"], "Strikethrough", || {
    Box::new(page_text::FormatStrike)
});

/// By word, and to the ends of a page: with ⌥ and ⌘ on a Mac, with Ctrl elsewhere.
const MAC: bool = cfg!(target_os = "macos");
const WORD_LEFT: &[&str] = if MAC { &["alt-left"] } else { &["ctrl-left"] };
const WORD_RIGHT: &[&str] = if MAC { &["alt-right"] } else { &["ctrl-right"] };
const SELECT_WORD_LEFT: &[&str] = match MAC {
    true => &["alt-shift-left"],
    false => &["ctrl-shift-left"],
};
const SELECT_WORD_RIGHT: &[&str] = match MAC {
    true => &["alt-shift-right"],
    false => &["ctrl-shift-right"],
};
const DELETE_WORD_BACK: &[&str] = match MAC {
    true => &["alt-backspace"],
    false => &["ctrl-backspace"],
};
const DELETE_WORD_AHEAD: &[&str] = match MAC {
    true => &["alt-delete"],
    false => &["ctrl-delete"],
};
const TO_START: &[&str] = if MAC { &["cmd-up"] } else { &["ctrl-home"] };
const TO_END: &[&str] = if MAC { &["cmd-down"] } else { &["ctrl-end"] };
const SELECT_TO_START: &[&str] = match MAC {
    true => &["cmd-shift-up"],
    false => &["ctrl-shift-home"],
};
const SELECT_TO_END: &[&str] = match MAC {
    true => &["cmd-shift-down"],
    false => &["ctrl-shift-end"],
};

/// Fills in what's suggested, and goes on through a command's parts.
pub const FILL_IN: Key = Key::new(
    &["tab"],
    "Fill in",
    "TextInput && multiline && takes_tab",
    || Box::new(text_input::Tab),
);
/// Leaves what's being typed in: a command, a reply, a list of suggestions.
pub const LEAVE_TEXT: Key = in_text(&["escape"], "Leave", || Box::new(text_input::Escape));
pub const SELECT_ALL: Key = in_text(&["mod-a"], "Select all", || Box::new(text_input::SelectAll));
pub const CUT: Key = in_text(&["mod-x"], "Cut", || Box::new(text_input::Cut));
pub const PASTE: Key = in_text(&["mod-v"], "Paste", || Box::new(text_input::Paste));
pub const COPY: Key = in_text(&["mod-c"], "Copy", || Box::new(text_input::Copy));

const USUAL_IN_TEXT: &[Key] = &[
    in_text(&["backspace"], "Delete back", || {
        Box::new(text_input::Backspace)
    })
    .goes_on(),
    in_text(&["delete"], "Delete ahead", || Box::new(text_input::Delete)).goes_on(),
    in_text(&["left"], "Left", || Box::new(text_input::Left)).goes_on(),
    in_text(&["right"], "Right", || Box::new(text_input::Right)).goes_on(),
    in_text(&["shift-left"], "Select to the left", || {
        Box::new(text_input::SelectLeft)
    })
    .goes_on(),
    in_text(&["shift-right"], "Select to the right", || {
        Box::new(text_input::SelectRight)
    })
    .goes_on(),
    in_text(&["home"], "The start", || Box::new(text_input::Home)).goes_on(),
    in_text(&["end"], "The end", || Box::new(text_input::End)).goes_on(),
    Key::new(&["mod-z"], "Undo", "TextInput && can_undo", || {
        Box::new(text_input::Undo)
    })
    .goes_on(),
    Key::new(REDOES, "Redo", "TextInput && can_redo", || {
        Box::new(text_input::Redo)
    })
    .goes_on(),
    SELECT_ALL,
    COPY,
    CUT,
    PASTE,
    Key::new(
        &["mod-v"],
        "Paste a picture for the icon, or for the banner in its part",
        look::KEY_CONTEXT,
        || Box::new(look::PastePicture),
    ),
    LEAVE_TEXT,
    in_lines(&["down"], "Down", || Box::new(text_input::Down)).goes_on(),
    in_lines(&["shift-up"], "Select up", || {
        Box::new(text_input::SelectUp)
    })
    .goes_on(),
    in_lines(&["shift-down"], "Select down", || {
        Box::new(text_input::SelectDown)
    })
    .goes_on(),
    STRIKE,
    in_page(WORD_LEFT, "A word left", || Box::new(page_text::WordLeft)).goes_on(),
    in_page(WORD_RIGHT, "A word right", || {
        Box::new(page_text::WordRight)
    })
    .goes_on(),
    in_page(SELECT_WORD_LEFT, "Select a word to the left", || {
        Box::new(page_text::SelectWordLeft)
    })
    .goes_on(),
    in_page(SELECT_WORD_RIGHT, "Select a word to the right", || {
        Box::new(page_text::SelectWordRight)
    })
    .goes_on(),
    in_page(DELETE_WORD_BACK, "Delete a word back", || {
        Box::new(page_text::DeleteWordBack)
    })
    .goes_on(),
    in_page(DELETE_WORD_AHEAD, "Delete a word ahead", || {
        Box::new(page_text::DeleteWordAhead)
    })
    .goes_on(),
    in_page(&["shift-home"], "Select to the start of the row", || {
        Box::new(page_text::SelectToRowStart)
    }),
    in_page(&["shift-end"], "Select to the end of the row", || {
        Box::new(page_text::SelectToRowEnd)
    }),
    in_page(TO_START, "The start of the page", || {
        Box::new(page_text::ToStart)
    }),
    in_page(TO_END, "The end of the page", || Box::new(page_text::ToEnd)),
    in_page(SELECT_TO_START, "Select to the start of the page", || {
        Box::new(page_text::SelectToStart)
    }),
    in_page(SELECT_TO_END, "Select to the end of the page", || {
        Box::new(page_text::SelectToEnd)
    }),
    in_page(&["pageup"], "A screen up", || Box::new(page_text::ScreenUp)).goes_on(),
    in_page(&["pagedown"], "A screen down", || {
        Box::new(page_text::ScreenDown)
    })
    .goes_on(),
    in_page(&["shift-pageup"], "Select a screen up", || {
        Box::new(page_text::SelectScreenUp)
    })
    .goes_on(),
    in_page(&["shift-pagedown"], "Select a screen down", || {
        Box::new(page_text::SelectScreenDown)
    })
    .goes_on(),
    FILL_IN,
    Key::new(&["shift-tab"], "Back", "TextInput && reports_start", || {
        Box::new(text_input::BackTab)
    }),
    Key::new(
        &["mod-c"],
        "Copy the setup key",
        settings::SETUP_KEY_CONTEXT,
        || Box::new(settings::CopySetupKey),
    ),
];

const fn in_grid(keys: &'static [&'static str], does: &'static str, action: super::Does) -> Key {
    Key::new(keys, does, grid::KEY_CONTEXT, action)
}

const fn in_row_button(
    keys: &'static [&'static str],
    does: &'static str,
    action: super::Does,
) -> Key {
    Key::new(keys, does, crate::panels::BUTTON_CONTEXT, action).goes_on()
}

const fn in_tabs(keys: &'static [&'static str], does: &'static str, action: super::Does) -> Key {
    Key::new(keys, does, tabs::KEY_CONTEXT, action).goes_on()
}

const fn in_menu(keys: &'static [&'static str], does: &'static str, action: super::Does) -> Key {
    Key::new(keys, does, menu::KEY_CONTEXT, action)
}

const fn in_dropdown(
    keys: &'static [&'static str],
    does: &'static str,
    action: super::Does,
) -> Key {
    Key::new(keys, does, dropdown::KEY_CONTEXT, action)
}

const fn in_activity(
    keys: &'static [&'static str],
    does: &'static str,
    action: super::Does,
) -> Key {
    Key::new(keys, does, activity::LIST_CONTEXT, action)
}

const fn in_events(keys: &'static [&'static str], does: &'static str, action: super::Does) -> Key {
    Key::new(keys, does, channel_events::LIST_CONTEXT, action)
}

const fn in_docs(keys: &'static [&'static str], does: &'static str, action: super::Does) -> Key {
    Key::new(keys, does, docs::LIST_CONTEXT, action)
}

/// A chart on a panel or in a message.
const fn in_chart(keys: &'static [&'static str], does: &'static str, action: super::Does) -> Key {
    Key::new(keys, does, panels::CHART_CONTEXT, action)
}

/// A month to pick a day in.
const fn in_month(keys: &'static [&'static str], does: &'static str, action: super::Does) -> Key {
    Key::new(keys, does, day_grid::KEY_CONTEXT, action)
}

const fn in_roles(keys: &'static [&'static str], does: &'static str, action: super::Does) -> Key {
    Key::new(keys, does, roles::KEY_CONTEXT, action)
}

/// What scrolls and has nothing else to go through with the arrows.
const fn scrolled(keys: &'static [&'static str], does: &'static str, action: super::Does) -> Key {
    Key::new(keys, does, scroll_keys::KEY_CONTEXT, action)
}

const fn in_requests(
    keys: &'static [&'static str],
    does: &'static str,
    action: super::Does,
) -> Key {
    Key::new(keys, does, dm_requests::KEY_CONTEXT, action)
}

/// ↑ in the lists under a search box: what `context` found.
const fn found_above(context: &'static str) -> Key {
    Key::new(&["up"], "Up", context, || Box::new(search::SelectPrev)).goes_on()
}

const fn found_below(context: &'static str) -> Key {
    Key::new(&["down"], "Down", context, || Box::new(search::SelectNext)).goes_on()
}

const fn in_palette(keys: &'static [&'static str], does: &'static str, action: super::Does) -> Key {
    Key::new(keys, does, composer_palette::CONTEXT, action)
}

pub const PALETTE_UP: Key =
    in_palette(&["up"], "Up", || Box::new(composer_palette::PaletteUp)).goes_on();
pub const PALETTE_DOWN: Key = in_palette(&["down"], "Down", || {
    Box::new(composer_palette::PaletteDown)
})
.goes_on();
pub const PALETTE_FILL_IN: Key = in_palette(&["tab"], "Fill in", || {
    Box::new(composer_palette::PaletteTab)
});
pub const PALETTE_FIRST_TAB: Key = in_palette(&["mod-1"], "The first tab", || {
    Box::new(composer_palette::PaletteScope { digit: 1 })
});

pub const COMMENT_ON_DOC: Key = Key::new(
    &["mod-shift-k"],
    "Comment on what’s selected, in Docs",
    docs::PAGE_CONTEXT,
    || Box::new(docs::CommentOnDoc),
);

/// The list of pages, with what's over it.
const fn over_docs(keys: &'static [&'static str], does: &'static str, action: super::Does) -> Key {
    Key::new(keys, does, docs::OVERVIEW_CONTEXT, action)
}

pub const OPEN_DOC: Key = in_docs(&["enter"], "Open it", || Box::new(docs::OpenDoc));
pub const FIND_DOC: Key = over_docs(&["mod-f"], "Find a page, in Docs", || {
    Box::new(docs::FindDoc)
});
pub const NEW_DOC: Key = over_docs(&["mod-n"], "New page, in Docs", || Box::new(docs::NewDoc));
pub const NEW_DOC_FOLDER: Key = over_docs(&["mod-shift-n"], "New folder, in Docs", || {
    Box::new(docs::NewDocFolder)
});
pub const RENAME_DOC: Key = over_docs(&["f2"], "Rename the page or folder, in Docs", || {
    Box::new(docs::RenameDoc)
});

const USUAL_IN_LISTS: &[Key] = &[
    PICK,
    in_grid(&["up"], "Up", || Box::new(grid::Up)).goes_on(),
    in_grid(&["down"], "Down", || Box::new(grid::Down)).goes_on(),
    in_grid(&["left"], "Left", || Box::new(grid::Left)).goes_on(),
    in_grid(&["right"], "Right", || Box::new(grid::Right)).goes_on(),
    in_grid(&["home"], "The first", || Box::new(grid::First)).goes_on(),
    in_grid(&["end"], "The last", || Box::new(grid::Last)).goes_on(),
    in_grid(&["pageup"], "A page up", || Box::new(grid::PageUp)).goes_on(),
    in_grid(&["pagedown"], "A page down", || Box::new(grid::PageDown)).goes_on(),
    in_row_button(&["left"], "Back to its row", || Box::new(grid::Left)),
    in_row_button(&["up"], "The row above", || Box::new(grid::Up)),
    in_row_button(&["down"], "The row below", || Box::new(grid::Down)),
    in_tabs(&["left"], "The one before", || Box::new(tabs::Before)),
    in_tabs(&["right"], "The next one", || Box::new(tabs::After)),
    in_tabs(&["home"], "The first", || Box::new(tabs::First)),
    in_tabs(&["end"], "The last", || Box::new(tabs::Last)),
    // Tab moves through the items too, so focus can't wander off an open menu.
    in_menu(&["up", "shift-tab"], "Up", || Box::new(menu::Up)).goes_on(),
    in_menu(&["down", "tab"], "Down", || Box::new(menu::Down)).goes_on(),
    in_menu(&["left"], "Less", || Box::new(menu::Less)).goes_on(),
    in_menu(&["right"], "More", || Box::new(menu::More)).goes_on(),
    in_menu(&["home"], "The first", || Box::new(menu::First)).goes_on(),
    in_menu(&["end"], "The last", || Box::new(menu::Last)).goes_on(),
    in_menu(&["enter", "space"], "Choose it", || Box::new(menu::Choose)),
    in_menu(&["escape"], "Close", || Box::new(menu::Dismiss)),
    in_dropdown(&["up"], "Up", || Box::new(dropdown::SelectPrev)).goes_on(),
    in_dropdown(&["down", "alt-down"], "Down, or open it", || {
        Box::new(dropdown::SelectNext)
    })
    .goes_on(),
    in_dropdown(&["home"], "The first", || Box::new(dropdown::SelectFirst)).goes_on(),
    in_dropdown(&["end"], "The last", || Box::new(dropdown::SelectLast)).goes_on(),
    in_dropdown(&["enter", "space"], "Choose it", || {
        Box::new(dropdown::Confirm)
    }),
    in_dropdown(&["escape"], "Close", || Box::new(dropdown::Close)),
    in_dropdown(&["tab", "shift-tab"], "Leave it", || {
        Box::new(dropdown::Leave)
    }),
    in_activity(&["up"], "Up", || Box::new(activity::PreviousRow)).goes_on(),
    in_activity(&["down"], "Down", || Box::new(activity::NextRow)).goes_on(),
    in_activity(&["home"], "The first", || Box::new(activity::TopRow)).goes_on(),
    in_activity(&["end"], "The last", || Box::new(activity::BottomRow)).goes_on(),
    in_activity(&["enter"], "Open it", || Box::new(activity::OpenRow)),
    in_events(&["up"], "Up", || Box::new(channel_events::PreviousEvent)).goes_on(),
    in_events(&["down"], "Down", || Box::new(channel_events::NextEvent)).goes_on(),
    in_events(&["home"], "The first", || {
        Box::new(channel_events::FirstEvent)
    })
    .goes_on(),
    in_events(&["end"], "The last", || Box::new(channel_events::LastEvent)).goes_on(),
    in_events(&["enter"], "Open it", || {
        Box::new(channel_events::OpenEvent)
    }),
    Key::new(
        &["escape"],
        "Back to the list",
        channel_events::PAGE_CONTEXT,
        || Box::new(channel_events::BackToEvents),
    ),
    in_docs(&["up"], "Up", || Box::new(docs::PreviousDoc)).goes_on(),
    in_docs(&["down"], "Down", || Box::new(docs::NextDoc)).goes_on(),
    in_docs(&["home"], "The first", || Box::new(docs::FirstDoc)).goes_on(),
    in_docs(&["end"], "The last", || Box::new(docs::LastDoc)).goes_on(),
    in_docs(&["right"], "Show what’s inside", || {
        Box::new(docs::OpenBranch)
    })
    .goes_on(),
    in_docs(&["left"], "Hide what’s inside, or go out", || {
        Box::new(docs::CloseBranch)
    })
    .goes_on(),
    OPEN_DOC,
    FIND_DOC,
    NEW_DOC,
    NEW_DOC_FOLDER,
    RENAME_DOC,
    Key::new(
        &["escape"],
        "Back a step, in Docs",
        docs::PAGE_CONTEXT,
        || Box::new(docs::BackInDocs),
    ),
    Key::new(
        &["mod-c"],
        "Copy what’s selected, in Docs",
        docs::PAGE_CONTEXT,
        || Box::new(docs::CopyFromDoc),
    ),
    COMMENT_ON_DOC,
    Key::new(&["mod-s"], "Save the doc", docs::EDITOR_CONTEXT, || {
        Box::new(docs::SaveDoc)
    }),
    in_chart(&["left"], "The step before", || {
        Box::new(panels::StepBefore)
    })
    .goes_on(),
    in_chart(&["right"], "The step after", || Box::new(panels::StepAfter)).goes_on(),
    in_chart(&["home"], "The first step", || Box::new(panels::FirstStep)),
    in_chart(&["end"], "The last step", || Box::new(panels::LastStep)),
    in_month(&["left"], "The day before", || {
        Box::new(day_grid::DayBefore)
    })
    .goes_on(),
    in_month(&["right"], "The day after", || Box::new(day_grid::DayAfter)).goes_on(),
    in_month(&["up"], "The week before", || {
        Box::new(day_grid::WeekBefore)
    })
    .goes_on(),
    in_month(&["down"], "The week after", || {
        Box::new(day_grid::WeekAfter)
    })
    .goes_on(),
    in_month(&["pageup"], "The month before", || {
        Box::new(day_grid::MonthBefore)
    })
    .goes_on(),
    in_month(&["pagedown"], "The month after", || {
        Box::new(day_grid::MonthAfter)
    })
    .goes_on(),
    in_month(&["home"], "The start of the week", || {
        Box::new(day_grid::WeekStart)
    })
    .goes_on(),
    in_month(&["end"], "The end of the week", || {
        Box::new(day_grid::WeekEnd)
    })
    .goes_on(),
    in_month(&["enter", "space"], "Pick the day", || {
        Box::new(day_grid::PickDay)
    }),
    Key::new(
        &["escape"],
        "Put the month away",
        day_grid::MONTH_CONTEXT,
        || Box::new(day_grid::PutAway),
    ),
    on_message(&["up"], "Up", || Box::new(message_row::RowUp)).goes_on(),
    on_message(&["down"], "Down", || Box::new(message_row::RowDown)).goes_on(),
    on_message(&["home"], "The first", || Box::new(message_row::FirstRow)).goes_on(),
    on_message(&["end"], "The last", || Box::new(message_row::LastRow)).goes_on(),
    in_roles(&["up"], "Up", || Box::new(roles::PreviousRole)).goes_on(),
    in_roles(&["down"], "Down", || Box::new(roles::NextRole)).goes_on(),
    in_roles(&["right"], "Open the role", || Box::new(roles::OpenRole)),
    in_roles(&["left"], "Back to the roles", || Box::new(GoBack)),
    scrolled(&["up"], "Up", || Box::new(scroll_keys::LineUp)).goes_on(),
    scrolled(&["down"], "Down", || Box::new(scroll_keys::LineDown)).goes_on(),
    scrolled(&["pageup"], "A page up", || Box::new(scroll_keys::ScreenUp)).goes_on(),
    scrolled(&["pagedown"], "A page down", || {
        Box::new(scroll_keys::ScreenDown)
    })
    .goes_on(),
    scrolled(&["home"], "To the top", || Box::new(scroll_keys::ToTop)),
    scrolled(&["end"], "To the bottom", || {
        Box::new(scroll_keys::ToBottom)
    }),
    in_requests(&["up"], "Up", || Box::new(dm_requests::Previous)).goes_on(),
    in_requests(&["down"], "Down", || Box::new(dm_requests::Next)).goes_on(),
    in_requests(&["right"], "Open the request", || {
        Box::new(dm_requests::Open)
    }),
    Key::new(
        &["left"],
        "Back to the requests",
        dm_requests::READING,
        || Box::new(GoBack),
    ),
    Key::new(&["escape"], "Back", sign_in::KEY_CONTEXT, || {
        Box::new(GoBack)
    }),
    found_above(search::KEY_CONTEXT),
    found_below(search::KEY_CONTEXT),
    found_above(crate::forward::KEY_CONTEXT),
    found_below(crate::forward::KEY_CONTEXT),
    found_above(docs::MOVE_CONTEXT),
    found_below(docs::MOVE_CONTEXT),
    found_above(docs::FIND_CONTEXT),
    found_below(docs::FIND_CONTEXT),
    found_above(crate::friends::FIND_CONTEXT),
    found_below(crate::friends::FIND_CONTEXT),
    found_above(paged::FINDER_CONTEXT),
    found_below(paged::FINDER_CONTEXT),
    found_above(quick_capture::CARD_CONTEXT),
    found_below(quick_capture::CARD_CONTEXT),
    found_above(soundboard::KEY_CONTEXT),
    found_below(soundboard::KEY_CONTEXT),
    PALETTE_UP,
    PALETTE_DOWN,
    PALETTE_FILL_IN,
    PALETTE_FIRST_TAB,
    in_palette(&["mod-2"], "The second tab", || {
        Box::new(composer_palette::PaletteScope { digit: 2 })
    }),
    in_palette(&["mod-3"], "The third tab", || {
        Box::new(composer_palette::PaletteScope { digit: 3 })
    }),
    Key::new(&["escape"], "Close", emoji_picker::PICKER_CONTEXT, || {
        Box::new(emoji_picker::ClosePicker)
    }),
    Key::new(&["tab"], "The next field", form::KEY_CONTEXT, || {
        Box::new(form::FocusNextField)
    })
    .goes_on(),
    Key::new(
        &["shift-tab"],
        "The field before",
        form::KEY_CONTEXT,
        || Box::new(form::FocusPrevField),
    )
    .goes_on(),
    Key::new(&["enter"], "Yes", confirm::KEY_CONTEXT, || {
        Box::new(confirm::Yes)
    }),
    Key::new(&["escape"], "No", confirm::KEY_CONTEXT, || {
        Box::new(confirm::No)
    }),
];

/// Where a key of `context` works, as `keys` is written: most of the window's go to the game
/// that has them.
pub(super) fn works_in(context: &'static str, keys: &str) -> &'static str {
    let command = match cfg!(target_os = "macos") {
        true => "cmd-",
        false => "ctrl-",
    };
    match context == SHELL && keys != "escape" && !keys.contains(command) {
        true => SHELL_WITHOUT_GAME,
        false => context,
    }
}
