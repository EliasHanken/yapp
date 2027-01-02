//! YAPP domain types: identifiers, entities and validation rules.
//!
//! This crate has no IO, UI or database dependencies (see docs/architecture.md).

mod address;
mod as_it_is;
mod channel_event;
mod channel_use;
mod code_block;
mod command_name;
pub mod command_option;
mod custom_emoji;
mod direct;
mod dm_safety;
mod doc;
mod doc_change;
mod doc_comment;
mod doc_edit;
mod file_name;
mod forum;
mod friends;
mod game;
mod ids;
mod known;
mod look;
mod lookalike;
mod mention;
mod model;
mod poll;
mod power;
mod presence;
mod profile;
mod reaction;
mod release;
mod repository;
mod role_look;
mod rooms;
mod scheduling;
mod search_words;
mod section;
mod sound;
mod spelling;
mod standing;
mod sticker;
mod switch;
mod template;
mod text;
mod tone;
mod welcome;
pub mod when;

pub use address::address_spans;
pub use as_it_is::{
    MAX_ACTION_TITLE_CHARS, NotAsItIs, line_as_it_is, lines_as_they_are, with_plain_gaps,
};
pub use channel_event::{
    EventError, EventMakers, EventMinutes, EventName, EventText, EventTime, MAX_EVENT_MINUTES,
    MAX_EVENT_NAME_CHARS, MAX_EVENT_TEXT_CHARS, MAX_EVENTS_PER_PERSON, MAX_EVENTS_PER_WORKSPACE,
    MIN_EVENT_MINUTES, RemindBefore, ZoneName,
};
pub use channel_use::{ChannelUse, ChannelUses, MAX_ROLES_PER_USE};
pub use code_block::{CodeBlock, code_blocks};
pub use command_name::{COMMAND_NAME_CHARS, command_name, is_command_name, plain_letters};
pub use custom_emoji::{
    CustomEmojiName, CustomEmojiNameError, MAX_CUSTOM_EMOJI_BYTES, MAX_CUSTOM_EMOJI_PER_WORKSPACE,
};
pub use direct::DirectConnections;
pub use dm_safety::{DmFrom, DmRequest};
pub use doc::{
    DOC_BIN_DAYS, DocChangers, DocKind, DocText, DocTitle, DocTitleError, MAX_DOC_CHARS,
    MAX_DOC_DEPTH, MAX_DOC_LINES, MAX_DOC_PEOPLE, MAX_DOC_TITLE_CHARS, MAX_DOC_VERSIONS,
    MAX_DOC_VERSIONS_A_DAY, MAX_DOCS, MAX_DOCS_EACH, MAX_DOCS_IN_ALL, MAX_DOCS_IN_BIN,
    MAX_DOCS_IN_BIN_EACH,
};
pub use doc_change::{
    DocChange, DocChangeError, MAX_DOC_CHANGES, MAX_DOC_CHANGES_BYTES, MAX_PROOF_CHARS, change_doc,
    check_changes, nearest,
};
pub use doc_comment::{
    DocCommentError, DocCommentText, MAX_DOC_COMMENT_CHARS, MAX_DOC_COMMENT_LINES,
    MAX_DOC_COMMENTS, MAX_DOC_COMMENTS_CHARS,
};
pub use doc_edit::{DocEdit, DocEditError, DocEditPart, MAX_DOC_EDIT_PARTS, Stays, move_undo_past};
pub use file_name::{MAX_FILE_NAME_BYTES, clean_file_name, file_name_on_disk};
pub use forum::{MAX_POST_TITLE_CHARS, PostTitle, PostTitleError};
pub use friends::{
    FRIEND_REQUEST_COOL_DOWN_DAYS, FRIEND_REQUEST_DAYS, FRIEND_REQUEST_NOTIFY_DAYS,
    FriendRequestsFrom, MAX_FRIENDS, MAX_INCOMING_FRIEND_REQUESTS, MAX_OUTGOING_FRIEND_REQUESTS,
};
pub use game::{
    GameDigest, GameDigestError, GameLabel, GameLabelError, GameScore, GameScoreError,
    MAX_GAME_LABEL_CHARS, MAX_GAME_SCORE_CHARS, MAX_GAME_SEATS, MAX_GAMES,
};
pub use ids::{
    AccessTokenId, AgentStopId, AppId, AskId, AskRunId, AttachmentId, ChannelEventId, ChannelId,
    ClientAskId, ClientMessageId, CustomEmojiId, DeliveryId, DocCommentId, DocEditId, DocId,
    DocMentionId, DocPictureId, FriendRequestId, GameId, GamePlayerId, GameTableId, HeldMessageId,
    IdParseError, InstallationId, InteractionId, InviteId, LookPictureId, MessageId, PasskeyId,
    PollOptionId, ProfileImageId, ProgramTableId, RecoveryBatchId, ReportId, RoleId,
    ScheduledMessageId, SectionId, SessionId, SoundId, StickerId, TerminalId, UserId, WebhookId,
    WordFilterEntryId, WorkspaceId, spread,
};
pub use known::Known;
pub use look::{
    BANNER_HEIGHT, BANNER_WIDTH, ICON_SIDE, IconEmoji, IconLetters, IconShape, IconTextError,
    LAST_LOOK_DAYS, MAX_BANNER_BYTES, MAX_ICON_BYTES, MAX_ICON_LETTERS, MAX_LOOK_CHANGES_PER_HOUR,
    MAX_NEW_NAMES_PER_DAY, made_up_look,
};
pub use mention::{
    MAX_MENTIONED, mention_at, mention_being_typed, mention_spans, mentioned_names,
    mentioning_only, mentions, mentions_bot,
};
pub use model::{
    ChannelKind, ChannelMedium, MAX_ATTACHMENTS_PER_MESSAGE, MAX_DIRECT_MEMBERS,
    MAX_VOICE_PARTICIPANTS, Message, Role, Seq, SeqError,
};
pub use poll::{
    MAX_POLL_DURATION, MAX_POLL_OPTION_CHARS, MAX_POLL_OPTIONS, MAX_POLL_QUESTION_CHARS,
    MIN_POLL_DURATION, MIN_POLL_OPTIONS, PollChoice, PollDuration, PollError, PollOptions,
    PollQuestion,
};
pub use power::Power;
pub use presence::{Presence, Status};
pub use profile::{
    DoingName, DoingNameError, MAX_DOING_NAME_CHARS, MAX_STATUS_TEXT_CHARS, MAX_UTC_OFFSET_MINUTES,
    MIN_UTC_OFFSET_MINUTES, ProfileColour, StatusText, StatusTextError, UtcOffsetError,
    UtcOffsetMinutes,
};
pub use reaction::{MAX_REACTIONS_PER_MESSAGE, ReactionEmoji, ReactionError};
pub use release::release_label;
pub use repository::{GITHUB, Repository, number_spans};
pub use role_look::RoleIcon;
pub use rooms::{RoomMakers, room_name};
pub use scheduling::{
    MAX_REMINDERS, MAX_SCHEDULE_AHEAD, MAX_SCHEDULED_PER_AUTHOR, SendAtError, check_send_at,
};
pub use search_words::{FoundWord, MIN_SEARCH_WORD_CHARS, SearchWords, search_words};
pub use section::{MAX_SECTION_NAME_CHARS, SectionName, SectionNameError};
pub use sound::{MAX_SOUND_NAME_CHARS, MAX_SOUNDS_PER_WORKSPACE, SoundName, SoundNameError};
pub use spelling::closest;
pub use standing::{Level, MAX_CUSTOM_ROLES, MAX_ROLES_PER_PERSON, Standing};
pub use sticker::{
    MAX_PERSONAL_STICKERS, MAX_STICKER_BYTES, MAX_STICKERS_PER_WORKSPACE, StickerName,
    StickerNameError,
};
pub use switch::{Switch, Switches};
pub use template::{Template, TemplateChannel, WorkspaceTemplate};
pub use text::{
    Bio, BioError, BodyError, ChannelName, ChannelNameError, DisplayName, DisplayNameError,
    MAX_BIO_CHARS, MAX_BIO_LINES, MAX_BODY_BYTES, MAX_BODY_CHARS, MAX_CHANNEL_NAME_CHARS,
    MAX_DISPLAY_NAME_CHARS, MAX_PASSWORD_CHARS, MAX_PROGRAM_NAME_CHARS, MAX_ROLE_NAME_CHARS,
    MAX_WORKSPACE_NAME_CHARS, MIN_PASSWORD_CHARS, MessageBody, NewPassword, PasswordError,
    ProgramName, ProgramNameError, RoleName, RoleNameError, Username, UsernameError, WorkspaceName,
    WorkspaceNameError, has_hidden_characters, only_whats_drawn,
    with_hidden_characters_written_out, without_hidden_characters,
};
pub use tone::Tone;
pub use welcome::{
    Description, MAX_DESCRIPTION_CHARS, MAX_DESCRIPTION_LINES, MAX_RULES_CHARS, MAX_RULES_LINES,
    MAX_SUGGESTED_CHANNELS, MAX_TO_DO_CHARS, Rules, ToDo, WelcomeTextError,
};
