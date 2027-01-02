//! The questions the confirm dialog asks: each names who or what, and says what happens.

use yapp_domain::DOC_BIN_DAYS;

use super::Ask;

/// The longest bit of a message quoted in "Delete this message?".
const QUOTE_CHARS: usize = 80;

/// Before a link opens whose text doesn't show where it goes: the real host, and the
/// whole address.
pub fn open_link(text: &str, host: &str, address: &str) -> Ask {
    let mut text: String = text.trim().chars().take(QUOTE_CHARS).collect();
    if text.chars().count() == QUOTE_CHARS {
        text.push('…');
    }
    Ask {
        title: format!("Open a link to {host}?"),
        detail: format!("The link says “{text}”, but it goes to {address}"),
        action: "Open link",
    }
}

pub fn forget_server(host: &str) -> Ask {
    Ask {
        title: format!("Forget {host}?"),
        detail: "What YAPP keeps from it on this computer goes too, with messages not sent yet."
            .into(),
        action: "Forget",
    }
}

/// Before pictures or videos go whose hidden notes can't be taken out.
pub fn send_with_notes(names: &[String]) -> Ask {
    let (it, was) = match names {
        [_] => ("it", "it was"),
        _ => ("them", "they were"),
    };
    Ask {
        title: format!("Send {} with hidden notes?", names.join(", ")),
        detail: format!(
            "A picture or video can carry notes you don't see, such as where {was} taken. \
             YAPP takes them out of most, but couldn't here. To send {it} without, save {it} \
             as a new JPEG, PNG or MP4 first. A file's name is always sent, and so is what's \
             written into the pictures of a video."
        ),
        action: "Send as it is",
    }
}

pub fn remove_member(name: &str, workspace: &str) -> Ask {
    Ask {
        title: format!("Remove {name} from {workspace}?"),
        detail: format!(
            "{name} loses access to its channels and messages at once. They can join again \
             with a new invite."
        ),
        action: "Remove",
    }
}

pub fn ban(name: &str, workspace: &str) -> Ask {
    Ask {
        title: format!("Ban {name} from {workspace}?"),
        detail: format!(
            "{name} is removed at once and can't join again, even with an invite, until \
             someone unbans them. Bots and webhooks they set up here may stop until an admin \
             gives them a new token or URL, and their agents leave. Unbanning doesn't bring those \
             back. The ban is in the moderation log."
        ),
        action: "Ban",
    }
}

/// `username` too: someone else there may have the same name.
pub fn remove_from_channel(name: &str, username: &str, channel: &str) -> Ask {
    Ask {
        title: format!("Remove {name} (@{username}) from #{channel}?"),
        detail: format!(
            "{name} can no longer read or write in this private channel. Someone in it can \
             add them again."
        ),
        action: "Remove",
    }
}

pub fn cancel_event(name: &str) -> Ask {
    Ask {
        title: format!("Cancel {name}?"),
        detail: "Everyone who answered is told, and it can’t be brought back.".into(),
        action: "Cancel event",
    }
}

/// `kind`: "page" or "folder"; `inside`: how many others go with it.
pub fn delete_doc(title: &str, kind: &str, inside: usize, workspace: &str) -> Ask {
    let what = match inside {
        0 => "it".to_owned(),
        1 => format!("this {kind} and the doc in it"),
        n => format!("this {kind} and the {n} docs in it"),
    };
    Ask {
        title: format!("Delete {title}?"),
        detail: format!(
            "Everyone in {workspace} loses {what}. It stays in the bin for {DOC_BIN_DAYS} days."
        ),
        action: "Delete",
    }
}

/// Before a doc goes where others see it than now: `sees` says who.
pub fn move_doc(title: &str, to: &str, sees: String) -> Ask {
    Ask {
        title: format!("Move {title} to {to}?"),
        detail: sees,
        action: "Move",
    }
}

/// Before a comment on a doc is deleted, with the `answers` to it.
pub fn delete_doc_comment(answers: usize) -> Ask {
    let detail = match answers {
        0 => "It can’t be brought back.".to_owned(),
        1 => "The answer to it goes too. They can’t be brought back.".to_owned(),
        n => format!("The {n} answers to it go too. They can’t be brought back."),
    };
    Ask {
        title: "Delete this comment?".into(),
        detail,
        action: "Delete",
    }
}

/// Before leaving a doc that's being written.
pub fn discard_doc() -> Ask {
    Ask {
        title: "Discard what you wrote?".into(),
        detail: "It isn’t saved, and it can’t be brought back.".into(),
        action: "Discard",
    }
}

/// Before what you wrote in the page `title`, and couldn't be joined with it, is dropped.
pub fn discard_doc_copy(title: &str) -> Ask {
    Ask {
        title: format!("Discard your copy of {title}?"),
        detail: "What you wrote in it is nowhere else, and it can’t be brought back.".into(),
        action: "Discard",
    }
}

pub fn leave_workspace(workspace: &str) -> Ask {
    Ask {
        title: format!("Leave {workspace}?"),
        detail: "You lose access to its channels and messages. To come back you need a new \
                 invite."
            .into(),
        action: "Leave",
    }
}

pub fn leave_channel(channel: &str) -> Ask {
    Ask {
        title: format!("Leave #{channel}?"),
        detail: "It's private: to come back, someone in it has to add you again.".into(),
        action: "Leave",
    }
}

pub fn delete_section(name: &str) -> Ask {
    Ask {
        title: format!("Delete the section {name}?"),
        detail: "Its channels stay, with everything in them. They're listed above the sections."
            .into(),
        action: "Delete section",
    }
}

/// A bot's panel on its way out of a channel.
pub struct PanelGoes<'a> {
    pub title: &'a str,
    pub place: &'a str,
    pub bot: &'a str,
    pub seen_by: SeenBy,
    /// The channel is private, and the bot is in it.
    pub bot_inside: Option<BotInside>,
    /// It's the tab of an agent's job.
    pub is_job: bool,
}

/// Who sees a panel.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SeenBy {
    You,
    WhoTriesIt,
    Everyone,
}

/// A bot in a private channel.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BotInside {
    /// You let it in to try the panel, so it can go with it.
    LetInByYou,
    Stays {
        /// Whether it may read what's written there, if that's known.
        reads: Option<bool>,
        /// Whether you may take it out.
        may_take_out: bool,
    },
}

/// Taking a bot's panel out of a channel.
pub fn remove_panel(panel: PanelGoes<'_>) -> Ask {
    let PanelGoes {
        title,
        place,
        bot,
        seen_by,
        bot_inside,
        is_job,
    } = panel;
    let goes = match seen_by {
        SeenBy::You => "Only you see it, so nobody else misses it.",
        SeenBy::WhoTriesIt => "It goes for whoever is trying it, too.",
        SeenBy::Everyone => "Its tab goes for everyone who sees it, with the page on it.",
    };
    let stays = match bot_inside {
        None if is_job => format!(
            "What {bot} made stays, and so does the chat. If the job still goes on, it goes on \
             without a tab."
        ),
        None => format!(
            "{bot} stays, and so does the chat. You can add the panel again, and {bot} fills it \
             anew."
        ),
        Some(BotInside::LetInByYou) => format!(
            "You let {bot} into {place} to try it. Remove both, or only the panel: then {bot} \
             stays in {place}."
        ),
        Some(BotInside::Stays {
            reads,
            may_take_out,
        }) => {
            let reads = match reads {
                Some(true) => " and can read everything written there, also from before",
                Some(false) => ", and still can't read what people write there",
                None => "",
            };
            let out = match may_take_out {
                true => {
                    "To take it out, choose Invite people in the channel's menu: it lists who's \
                     in."
                }
                false => "Someone who manages channels can take it out.",
            };
            format!("{bot} is still in {place}{reads}. {out}")
        }
    };
    Ask {
        title: format!("Remove {title} from {place}?"),
        detail: format!("{goes} {stays}"),
        action: match bot_inside {
            Some(BotInside::LetInByYou) => "Remove both",
            _ => "Remove",
        },
    }
}

/// Taking back that the agent `bot` may make tabs in `place`, where it has so many.
pub fn take_back_tabs(bot: &str, place: &str, tabs: usize) -> Ask {
    let go = match tabs {
        1 => "Its tab there goes for everyone, also if somebody kept it.".to_owned(),
        tabs => format!("Its {tabs} tabs there go for everyone, also those somebody kept."),
    };
    Ask {
        title: format!("No more tabs from {bot} in {place}?"),
        detail: format!("{go} {bot} still works there, and says in the chat how a job goes."),
        action: "Remove its tabs",
    }
}

/// Letting everyone who reads `place` watch the live sheet `title` that `bot` writes.
pub fn let_everyone_watch(title: &str, place: &str, bot: &str) -> Ask {
    Ask {
        title: format!("Let everyone in {place} watch {title}?"),
        detail: format!(
            "Everyone who can read {place} gets what {bot} writes there from now on, and {bot} \
             may send its last lines again. A log can hold passwords and people's addresses: \
             look through it first."
        ),
        action: "Let everyone watch",
    }
}

/// Ending the temporary room `name`, with `others` in voice there besides you.
pub fn end_room(name: &str, others: usize) -> Ask {
    Ask {
        title: format!("End {name}?"),
        detail: what_ending_does(others),
        action: "End room",
    }
}

fn what_ending_does(others: usize) -> String {
    let out = match others {
        0 => String::new(),
        1 => "1 other person in it is taken out of the call. ".to_owned(),
        n => format!("{n} other people in it are taken out of the call. "),
    };
    format!("{out}Its messages and files are deleted for everyone. This can't be undone.")
}

/// You asked for an open room and have a `private` one open, or the other way round.
pub fn room_open_already(name: &str, private: bool, others: usize) -> Ask {
    let (is, wanted) = match private {
        true => ("private", "an open one"),
        false => ("open to everyone in the workspace", "a private one"),
    };
    Ask {
        title: "You already have a room open".into(),
        detail: format!(
            "{name} is {is}. To start {wanted}, end it first. {}",
            what_ending_does(others)
        ),
        action: "End room",
    }
}

pub fn block(name: &str) -> Ask {
    Ask {
        title: format!("Block {name}?"),
        detail: format!(
            "Neither of you can send direct messages to the other, a call between you ends, \
             and {name}'s messages elsewhere are folded away for you. In voice they're \
             muted for you and what they share stays closed, but they can still hear you. You \
             can unblock them in Settings → Blocked."
        ),
        action: "Block",
    }
}

/// Ending your friendship with `name`. They aren't told beyond their list changing.
pub fn remove_friend(name: &str) -> Ask {
    Ask {
        title: format!("Remove {name} as a friend?"),
        detail: "You'll stop seeing each other's status unless you share a workspace or a \
                 conversation. Your messages stay."
            .into(),
        action: "Remove",
    }
}

/// Revoking an invite to `place` (a workspace's name, or none for a server invite).
pub fn revoke_invite(place: Option<&str>, uses: u32, max_uses: u32) -> Ask {
    let title = match place {
        Some(place) => format!("Revoke this invite to {place}?"),
        None => "Revoke this invite?".to_owned(),
    };
    Ask {
        title,
        detail: format!(
            "The link stops working at once ({uses} of {max_uses} uses taken). People who \
             already joined with it stay."
        ),
        action: "Revoke",
    }
}

/// Uninstalling the app whose bot is `name` from `workspace`. `made` here, it goes with the last
/// workspace that has it.
pub fn uninstall_app(name: &str, workspace: &str, made: bool) -> Ask {
    let detail = match made {
        true => {
            "Its bot leaves at once, and its computer can't do anything here any more. Its \
             messages stay. If no other workspace has it, it's gone for good."
        }
        false => {
            "Its bot leaves at once and its token stops working. Its messages stay. Installing \
             it again makes a new bot, approved again."
        }
    };
    Ask {
        title: format!("Uninstall {name} from {workspace}?"),
        detail: detail.into(),
        action: "Uninstall",
    }
}

/// Letting everyone in `workspace` use the bot `name` that only its maker had so far, to which
/// people write `/command`.
pub fn let_everyone_use_bot(name: &str, command: &str, workspace: &str) -> Ask {
    Ask {
        title: format!("Let everyone in {workspace} use {name}?"),
        detail: format!(
            "Everyone finds /{command} and can write to it, and your computer answers them. You \
             can't make it yours alone again: to stop it, disable or uninstall it."
        ),
        action: "Let everyone use it",
    }
}

/// What starting a bot or panel cuts off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ends<'a> {
    Nothing,
    /// The computer of this name.
    Computer(&'a str),
    /// Another folder on the computer of this name, which is what this one is called.
    OtherFolder(&'a str),
}

/// Starting `program` in `folder` for the bot or panel `name`, and that of the `game`
/// beside it if there's one, which cuts off what it `ends`. The folder is on a line of its own and in quotes: its name may be somebody else's words.
pub fn start_here(
    name: &str,
    program: &str,
    game: Option<&str>,
    folder: &str,
    ends: Ends<'_>,
) -> Ask {
    let (programs, they) = match game {
        None => (format!("\u{201c}{program}\u{201d}"), "It"),
        Some(game) => {
            let both = format!(
                "two programs, \u{201c}{program}\u{201d} for the panel and \u{201c}{game}\u{201d} \
                 for the game,"
            );
            (both, "They")
        }
    };
    let ends = match ends {
        Ends::Nothing => String::new(),
        Ends::Computer(name) => format!(" {name} was linked to it before. It ends there."),
        Ends::OtherFolder(name) => {
            format!(" It was in another folder on {name} before. That one stops.")
        }
    };
    // A Mac takes what an app starts for the app itself, and doesn't ask again.
    let yapps = match cfg!(target_os = "macos") {
        true => ", and use what you allowed YAPP, such as the microphone",
        false => "",
    };
    Ask {
        title: format!("Start {name} on this computer?"),
        detail: format!(
            "YAPP starts {programs} in this folder:\n{folder}\n{they} can do all that \
             you can do on this computer, such as read and change your files{yapps}. Start only \
             what you asked your AI for.{ends}"
        ),
        action: "Start it",
    }
}

/// Removing one of YAPP's own bots, `name` (its app's id `app`), from `workspace`.
pub fn remove_official_app(name: &str, app: &str, workspace: &str) -> Ask {
    let ends = match app {
        "yapp.whos-in" => {
            "Its open games end at once: nobody is reminded, and the buttons on their cards \
             stop working."
        }
        _ => "What it kept is deleted.",
    };
    Ask {
        title: format!("Remove {name} from {workspace}?"),
        detail: format!("{ends} Its messages stay. You can add it again any time."),
        action: "Remove",
    }
}

/// Replacing the token of the bot `name` in `workspace`.
pub fn new_bot_token(name: &str, workspace: &str) -> Ask {
    Ask {
        title: format!("Make a new token for {name} in {workspace}?"),
        detail: "The current token stops working at once, so the bot is offline until \
                 whoever runs it has the new one."
            .into(),
        action: "Make new token",
    }
}

/// Giving `name` a token in `workspace` when it has none, which sends what happens here to
/// `sends_to`, if anywhere.
pub fn token_it_lacks(name: &str, workspace: &str, sends_to: Option<&str>) -> Ask {
    let mut detail =
        "It has none now, so its bot is offline. Whoever runs it needs this one.".to_owned();
    if let Some(host) = sends_to {
        detail.push_str(&format!(
            " YAPP sends it what happens here, at {host}: check that this is still theirs."
        ));
    }
    Ask {
        title: format!("Make a new token for {name} in {workspace}?"),
        detail,
        action: "Make new token",
    }
}

/// Ending the token you made for the bot `name` in `place`.
pub fn end_bot_key(name: &str, place: &str) -> Ask {
    Ask {
        title: format!("End {name} in {place}?"),
        detail: "Its token stops working at once, so the bot is offline until somebody makes it a \
                 new one. Its messages stay."
            .into(),
        action: "End",
    }
}

/// The same for one that a linked computer runs: an agent, or a panel of your own.
pub fn end_linked_key(name: &str, place: &str) -> Ask {
    Ask {
        title: format!("End {name} in {place}?"),
        detail: "Its computer is unlinked at once, so it's offline until you link one again. Its \
                 messages stay."
            .into(),
        action: "End",
    }
}

/// Ending the address of the webhook `name` in `place`.
pub fn end_webhook_key(name: &str, place: &str) -> Ask {
    Ask {
        title: format!("End {name} in {place}?"),
        detail: "Its URL and GitHub secret stop working at once, so nothing can post to it until \
                 it has new ones. Its messages stay."
            .into(),
        action: "End",
    }
}

/// Ending all `count` of them.
pub fn end_all_keys(count: usize) -> Ask {
    Ask {
        title: format!("End all {count}?"),
        detail: "They stop at once, for everyone who uses them, and agents' computers are \
                 unlinked. Each needs a new token, URL or code to go on. Their messages stay."
            .into(),
        action: "End all",
    }
}

/// Installing the app `name` in `workspace`, with your password.
pub fn install_app(name: &str, workspace: &str) -> Ask {
    Ask {
        title: format!("Install {name} in {workspace}?"),
        detail: "This makes a token for whoever runs it. Its bot signs in with that, without you."
            .into(),
        action: "Install",
    }
}

/// What's said when another review came while the password for `name`'s was asked for.
pub fn not_installed(name: &str) -> String {
    format!("{name} wasn't installed: another app came in between. Look it over and try again.")
}

/// Making a panel or bot of your own called `name` in `workspace`, with your password.
pub fn make_your_own(name: &str, workspace: &str) -> Ask {
    Ask {
        title: format!("Make {name} in {workspace}?"),
        detail: "This makes a code too. The computer you use it on runs it, without you signing \
                 in there."
            .into(),
        action: "Make it",
    }
}

/// Making a code that links a computer to `name` in `workspace`, with your password.
pub fn new_link_code(name: &str, workspace: &str) -> Ask {
    Ask {
        title: format!("Make a code for {name} in {workspace}?"),
        detail: "The computer you use it on runs it from then on, without you signing in there. \
                 A computer linked before that stops."
            .into(),
        action: "Make code",
    }
}

/// Linking this computer to `name` in `workspace` to start it here, with your password.
pub fn link_to_start(name: &str, workspace: &str) -> Ask {
    Ask {
        title: format!("Link this computer to {name} in {workspace}?"),
        detail: "It runs here from then on, without you signing in for it. Starting it again \
                 takes no password while this computer stays linked."
            .into(),
        action: "Start it",
    }
}

/// Giving the app `name` a new webhook secret (its developer, Settings › Developer).
pub fn new_app_webhook_secret(name: &str) -> Ask {
    Ask {
        title: format!("Make a new webhook secret for {name}?"),
        detail: "The old one keeps working for a day beside it, so the bot can switch \
                 without missing events. End the overlap sooner once it has the new one."
            .into(),
        action: "Make new secret",
    }
}

/// Leaving a secret on screen that's shown only this once.
pub fn leave_uncopied() -> Ask {
    Ask {
        title: "You haven't copied this".into(),
        detail: "It won't be shown again.".into(),
        action: "Leave",
    }
}

/// Giving the webhook `name` in `workspace` a new URL.
pub fn new_webhook_url(name: &str, workspace: &str) -> Ask {
    Ask {
        title: format!("Make a new URL for {name} in {workspace}?"),
        detail: "Its URL and GitHub secret stop working at once, so whatever posts to it \
                 fails until it has the new ones."
            .into(),
        action: "Make new URL",
    }
}

/// Giving the webhook `name` in `workspace` an address when it has none.
pub fn url_it_lacks(name: &str, workspace: &str) -> Ask {
    Ask {
        title: format!("Make a new URL for {name} in {workspace}?"),
        detail: "It has none now, so nothing can post to it. Whatever posts to it needs this one."
            .into(),
        action: "Make new URL",
    }
}

/// Making the webhook `name`, which posts in `channel` of `workspace`, with your password.
pub fn make_webhook(name: &str, workspace: &str, channel: &str) -> Ask {
    Ask {
        title: format!("Make the webhook {name} in {workspace}?"),
        detail: format!("Whoever has its URL can post in {channel}, without signing in."),
        action: "Make webhook",
    }
}

/// Deleting the role `name`, which `holders` people have.
pub fn delete_role(name: &str, holders: usize) -> Ask {
    let lose = match holders {
        0 => "Nobody has it now.".to_owned(),
        1 => "1 person has it, and loses what it lets them do.".to_owned(),
        n => format!("{n} people have it, and lose what it lets them do."),
    };
    Ask {
        title: format!("Delete the role {name}?"),
        detail: lose,
        action: "Delete role",
    }
}

/// Deleting the webhook `name`, which posts in `channel`.
pub fn delete_webhook(name: &str, channel: &str) -> Ask {
    Ask {
        title: format!("Delete the webhook {name}?"),
        detail: format!(
            "Its URL stops working at once, so nothing more is posted to {channel} through it. \
             What it posted stays."
        ),
        action: "Delete",
    }
}

/// What's only here and goes with signing out, or with quitting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unsent {
    /// A voice message.
    pub voice: bool,
    /// Files or a GIF attached to a message that isn't sent.
    pub files: bool,
    /// Something written in Docs.
    pub doc: bool,
    /// What was written in a page and couldn't be joined with it.
    pub copies: bool,
}

impl Unsent {
    /// Whether something is unsent that wasn't when it was `before`.
    pub fn goes_beyond(self, before: Unsent) -> bool {
        (self.voice && !before.voice)
            || (self.files && !before.files)
            || (self.doc && !before.doc)
            || (self.copies && !before.copies)
    }
}

/// Signing out here, which deletes what's `unsent`.
pub fn sign_out(unsent: Unsent) -> Ask {
    let mut goes = String::new();
    if unsent.voice {
        goes += "Your voice message isn't sent and is deleted too. ";
    }
    if unsent.doc {
        goes += "What you wrote last in Docs isn't saved on the server and is deleted too. ";
    }
    if unsent.copies {
        goes += "Your copies of pages in Docs are deleted too. ";
    }
    Ask {
        title: "Sign out of this device?".into(),
        detail: format!(
            "YAPP deletes what it keeps on this computer: messages, drafts and settings. \
             {goes}Signing in again needs your password."
        ),
        action: "Sign out",
    }
}

/// Quitting (or restarting) with something that isn't sent or saved.
pub fn quit_and_lose(unsent: Unsent) -> Ask {
    let lost = [
        (unsent.voice, "your voice message"),
        (unsent.files, "what you attached to a message"),
        (unsent.doc, "what you wrote in Docs"),
    ];
    let lost: Vec<_> = (lost.into_iter())
        .filter_map(|(is, what)| is.then_some(what))
        .collect();
    let detail = match (&lost[..], unsent.doc) {
        ([_], true) => "It isn't saved yet, and it's only kept while YAPP is open.",
        ([_], false) => "It isn't sent yet, and it's only kept while YAPP is open.",
        _ => "None of it is sent or saved yet, and it's only kept while YAPP is open.",
    };
    Ask {
        title: format!("Quit and lose {}?", lost.join(" and ")),
        detail: detail.into(),
        action: "Quit",
    }
}

/// Recording another voice message while one that isn't sent waits in `place`.
pub fn delete_voice_message(place: &str) -> Ask {
    Ask {
        title: "Delete the voice message you didn't send?".into(),
        detail: format!("{place}: it waits there to be sent. There's one at a time."),
        action: "Delete",
    }
}

/// Signing out another of your devices, called `device`.
pub fn sign_out_device(device: &str) -> Ask {
    Ask {
        title: format!("Sign out {device}?"),
        detail: "That device is signed out at once and needs your password to sign in again."
            .into(),
        action: "Sign out",
    }
}

/// Deleting a message whose text is `body` (empty for one that's only files).
pub fn delete_message(body: &str) -> Ask {
    let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let detail = "It's deleted for everyone. This can't be undone.";
    let title = if body.is_empty() {
        "Delete this message?".to_owned()
    } else {
        format!("Delete “{}”?", quote(&body))
    };
    Ask {
        title,
        detail: detail.into(),
        action: "Delete",
    }
}

/// Deleting the custom emoji `:name:` from `workspace`.
pub fn delete_emoji(name: &str, workspace: &str) -> Ask {
    Ask {
        title: format!("Delete :{name}: from {workspace}?"),
        detail: "Nobody in the workspace can use it any more. This can't be undone.".into(),
        action: "Delete",
    }
}

/// Leaving a sound that's being made.
pub fn discard_sound() -> Ask {
    Ask {
        title: "Discard this sound?".into(),
        detail: "It hasn't been added yet.".into(),
        action: "Discard",
    }
}

/// Leaving a sound that got another name or emoji.
pub fn discard_sound_changes(name: &str) -> Ask {
    Ask {
        title: format!("Discard your changes to {name}?"),
        detail: "They haven't been saved yet.".into(),
        action: "Discard",
    }
}

/// Deleting the sound `name` from `workspace`'s soundboard.
pub fn delete_sound(name: &str, workspace: &str) -> Ask {
    Ask {
        title: format!("Delete {name} from {workspace}?"),
        detail: "It stops at once if it's playing, and nobody can play it any more. This can't \
                 be undone."
            .into(),
        action: "Delete",
    }
}

/// Deleting the sticker `name`: the workspace's (`shared`) or your own.
pub fn delete_sticker(name: &str, shared: bool) -> Ask {
    let detail = match shared {
        true => "Nobody in the workspace can send it any more.".to_owned(),
        false => "It's gone from your stickers on all your devices.".to_owned(),
    };
    Ask {
        title: format!("Delete the sticker “{name}”?"),
        detail,
        action: "Delete",
    }
}

/// `text` cut to [`QUOTE_CHARS`] characters, with an ellipsis if it was longer.
fn quote(text: &str) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(QUOTE_CHARS).collect();
    if chars.next().is_some() {
        format!("{}…", head.trim_end())
    } else {
        head
    }
}

/// Before ending someone's place in a voice room.
pub fn disconnect_from_voice(name: &str, room: &str) -> Ask {
    Ask {
        title: format!("Disconnect {name} from {room}?"),
        detail: "They can join again right away. To keep them quiet, mute them for everyone \
                 instead."
            .into(),
        action: "Disconnect",
    }
}

/// Before sending a bot that plays out of a voice room. The server keeps it out for ten minutes.
/// `username` is there if another has the same name.
pub fn send_bot_out(name: &str, username: Option<&str>, room: &str) -> Ask {
    Ask {
        title: format!("Send {name} out of {room}?"),
        detail: format!(
            "{} stops playing for everyone, and can't come back to this room for 10 minutes. \
             After that it may play here again.",
            username.unwrap_or("It")
        ),
        action: "Send out",
    }
}

/// Before a lockdown (beta slice 5b): everything it does, said up front.
pub fn lock_down(workspace: &str) -> Ask {
    Ask {
        title: format!("Lock {workspace} down?"),
        detail: "Pause every invite, make people who joined in the last hour read-only, and \
                 slow every channel to 30 s? Everyone sees a banner until it's lifted."
            .into(),
        action: "Lock down",
    }
}

/// Before deleting a message held for review: it never reached anyone.
pub fn delete_held(name: &str) -> Ask {
    Ask {
        title: format!("Delete {name}'s held message?"),
        detail: "No one else ever sees it. Its author isn't told.".into(),
        action: "Delete",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_goes_and_its_bot_may_stay() {
        let ask = |seen_by, bot_inside| {
            let (title, place, bot) = ("Plan", "plans", "Days");
            let panel = PanelGoes {
                title,
                place,
                bot,
                seen_by,
                bot_inside,
                is_job: false,
            };
            remove_panel(panel).detail
        };
        let stays = |reads, may_take_out| {
            Some(BotInside::Stays {
                reads,
                may_take_out,
            })
        };
        let all = ask(SeenBy::Everyone, None);
        assert!(all.contains("everyone who sees it") && all.contains("Days stays"));
        let all = ask(SeenBy::You, stays(Some(true), true));
        assert!(!all.contains("everyone"), "{all}");
        assert!(all.contains("can read everything written there, also from before"));
        assert!(all.contains("Invite people"));
        let all = ask(SeenBy::WhoTriesIt, stays(Some(false), false));
        assert!(all.contains("still can't read") && !all.contains("Invite people"));
    }

    #[test]
    fn every_question_names_who_or_what() {
        let link = open_link("bank.example", "evil.example", "https://evil.example/x");
        assert!(link.title.contains("evil.example"));
        assert!(
            link.detail.contains("bank.example") && link.detail.contains("https://evil.example/x")
        );
        assert!(remove_member("Markus", "Gamers").title.contains("Markus"));
        assert!(remove_member("Markus", "Gamers").title.contains("Gamers"));
        assert!(ban("Markus", "Gamers").title.contains("Markus"));
        let ends = "Bots and webhooks they set up here may stop until an admin gives them a new token \
                    or URL, and their agents leave. Unbanning doesn't bring those back.";
        assert!(ban("Markus", "Gamers").detail.contains(ends));
        let removes = remove_from_channel("Markus", "markus2", "secret").title;
        assert_eq!(removes, "Remove Markus (@markus2) from #secret?");
        assert!(block("Markus").title.contains("Markus"));
        assert!(block("Markus").detail.contains("still hear you"));
        assert!(leave_workspace("Gamers").title.contains("Gamers"));
        assert!(leave_channel("secret").title.contains("#secret"));
        assert!(revoke_invite(Some("Gamers"), 0, 1).title.contains("Gamers"));
        assert!(
            sign_out_device("YAPP desktop (macos)")
                .title
                .contains("macos")
        );
        assert!(delete_emoji("party", "Gamers").title.contains(":party:"));
        assert!(
            delete_sound("Horn", "Gamers")
                .title
                .contains("Horn from Gamers")
        );
        assert!(delete_sticker("cat", false).title.contains("cat"));
        assert!(delete_message("hello there").title.contains("hello there"));
    }

    #[test]
    fn sending_with_notes_names_the_pictures_and_says_what_to_do_instead() {
        let one = send_with_notes(&["a.heic".into()]);
        assert_eq!(one.title, "Send a.heic with hidden notes?");
        assert!(one.detail.contains("where it was taken"));
        assert!(
            one.detail
                .contains("save it as a new JPEG, PNG or MP4 first")
        );
        let two = send_with_notes(&["a.heic".into(), "b.tif".into()]);
        assert_eq!(two.title, "Send a.heic, b.tif with hidden notes?");
        assert!(two.detail.contains("where they were taken"));
    }

    #[test]
    fn signing_out_names_all_that_goes_with_it() {
        let says = |voice, doc, copies| {
            let unsent = Unsent {
                voice,
                doc,
                copies,
                ..Unsent::default()
            };
            sign_out(unsent).detail
        };
        let nothing = says(false, false, false);
        for words in ["voice message", "in Docs", "Your copies"] {
            assert!(!nothing.contains(words), "{nothing}");
            assert!(says(true, true, true).contains(words));
        }
        assert!(says(false, false, true).contains("Your copies of pages in Docs are deleted too."));
    }

    #[test]
    fn quitting_names_all_that_goes_with_it() {
        let ask = |voice, files, doc| {
            quit_and_lose(Unsent {
                voice,
                files,
                doc,
                copies: false,
            })
        };
        let files = ask(false, true, false);
        assert_eq!(files.title, "Quit and lose what you attached to a message?");
        assert!(files.detail.starts_with("It isn't sent yet"));
        assert!(ask(false, false, true).detail.starts_with("It isn't saved"));
        let two = ask(true, false, true);
        assert_eq!(
            two.title,
            "Quit and lose your voice message and what you wrote in Docs?"
        );
        assert!(two.detail.starts_with("None of it is sent or saved"));
    }

    #[test]
    fn the_button_says_the_action() {
        assert_eq!(remove_member("a", "b").action, "Remove");
        assert_eq!(ban("a", "b").action, "Ban");
        assert_eq!(block("a").action, "Block");
        assert_eq!(revoke_invite(None, 0, 1).action, "Revoke");
        assert_eq!(sign_out(Unsent::default()).action, "Sign out");
        assert_eq!(delete_message("x").action, "Delete");
    }

    #[test]
    fn a_long_message_is_quoted_short_on_one_line() {
        let long = format!("first line\n\n{}", "word ".repeat(40));
        let ask = delete_message(&long);
        assert!(ask.title.starts_with("Delete “first line word"));
        assert!(ask.title.ends_with("…”?"));
        assert!(!ask.title.contains('\n'));
        assert!(ask.title.chars().count() < QUOTE_CHARS + 15);
        assert_eq!(delete_message("  ").title, "Delete this message?");
    }

    #[test]
    fn ending_a_room_says_what_is_lost_and_who_is_put_out() {
        let alone = end_room("adas-room", 0);
        assert_eq!(alone.title, "End adas-room?");
        assert!(
            alone
                .detail
                .starts_with("Its messages and files are deleted")
        );
        assert!(
            end_room("adas-room", 1)
                .detail
                .starts_with("1 other person ")
        );
        assert!(
            end_room("adas-room", 4)
                .detail
                .starts_with("4 other people ")
        );
    }
}
