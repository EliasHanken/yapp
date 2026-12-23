//! Finding a setting by typing: which settings there are, by their names and the words
//! people would really use, and showing the one chosen where it is on its page.
//!
//! A new page doesn't compile until [`settings_on`] and [`page_words`] know it, and a
//! new setting on a page fails a test until it's listed and marked with
//! [`Findable::findable`] (`every_setting_can_be_found` in `tests.rs`).

use std::time::Duration;

use gpui::{
    App, BorderStyle, Bounds, Global, Hsla, IntoElement, ParentElement, Pixels, ScrollHandle,
    Styled, Task, Window, canvas, fill, outline, point, px,
};
use yapp_client_core::ClientHandle;
use yapp_domain::{Power, Standing};

use super::SettingsTab;

#[cfg(test)]
pub(super) mod tests;

/// Under Voice's Advanced, which opens for it.
pub(crate) const SENSITIVITY: &str = "Input sensitivity";
/// On Sharing, where there is quick capture.
pub(super) const QUICK_CAPTURE: &str = "Send part of your screen";
/// On Sounds, where the server has one.
pub(super) const SOUNDBOARD: &str = "Soundboard";

/// How many are offered at most.
const MAX_FOUND: usize = 8;
/// How long the chosen one stays marked.
pub(crate) const MARKED_FOR: Duration = Duration::from_millis(2500);
/// How far the mark reaches around the setting, and it stays from the page's edges.
const AROUND: Pixels = px(4.0);
const FROM_EDGE: Pixels = px(20.0);

/// The settings pages there are for you before Settings opens and asks the server, for
/// ⌘K. The rest (invites, rate limits, AI tools) are found once it's open.
pub(crate) fn known_pages(client: &ClientHandle, standing: Option<Standing>) -> Vec<SettingsTab> {
    let mut workspace = Vec::new();
    let may = |power| standing.is_some_and(|me| me.may(power));
    if may(Power::ManageRoles) && client.server_has_roles() {
        workspace.push(SettingsTab::Roles);
    }
    if may(Power::ManageApps) {
        workspace.push(SettingsTab::Apps);
    }
    if may(Power::ManageWebhooks) && client.server_has_webhooks() {
        workspace.push(SettingsTab::Webhooks);
    }
    SettingsTab::groups(
        false,
        false,
        client.server_has_apps_dev(),
        crate::camera::camera_shown(),
        workspace,
    )
    .into_iter()
    .flat_map(|group| group.tabs)
    .collect()
}

/// A setting on a page: its name there, and other words to find it by.
type Setting = (&'static str, &'static str);

/// The settings on `tab`'s page. Empty where the page is one thing, found by its name.
pub(crate) fn settings_on(tab: SettingsTab) -> &'static [Setting] {
    match tab {
        SettingsTab::Profile => &[
            (
                "Your card",
                "display name nickname username picture avatar photo banner bio about me",
            ),
            ("Status", "away busy message emoji what you're up to clear"),
            ("Your colour", "color accent"),
            ("Show my local time", "timezone zone clock"),
        ],
        SettingsTab::Account => &[
            ("Change password", "new current login"),
            (
                "Two-step sign-in",
                "2fa mfa two factor authenticator code otp login security",
            ),
            (
                "Passkeys",
                "touch id face fingerprint windows hello security key yubikey passwordless login",
            ),
            ("Recovery codes", "backup lost phone 2fa locked out"),
            ("Your data", "export download copy archive gdpr"),
            ("Delete account", "remove close erase leave messages"),
        ],
        SettingsTab::Devices => &[(
            "Signed-in devices",
            "sessions log out sign out computer phone",
        )],
        SettingsTab::Appearance => &[
            ("Theme", "dark light mode night system colours colors look"),
            (
                "Tone",
                "focus play mixed calm lively fun gif gifs autoplay animation stickers emoji",
            ),
        ],
        SettingsTab::Messages => &[(
            "Undo Send",
            "unsend delay wait take back seconds sending cancel",
        )],
        SettingsTab::Voice => &[
            (
                "Microphone",
                "mic input device headset test my level meter bluetooth",
            ),
            (
                "Speakers",
                "output device headphones headset audio sound bluetooth",
            ),
            (
                "Make everyone equally loud",
                "volume quiet even normalise normalize level",
            ),
            (
                "Noise suppression",
                "background cancelling reduction keyboard fan krisp",
            ),
            ("Mode", "push to talk ptt open mic key hotkey shortcut"),
            (
                SENSITIVITY,
                "threshold gate cut off automatic manual activity mic",
            ),
        ],
        SettingsTab::Video => &[
            ("Camera", "webcam video device picture preview test my"),
            ("Effect", "blur background face track tracking filter"),
            ("Quality", "resolution hd 720p data saver bandwidth"),
            ("In calls", ""),
            ("Mirror my view", "flip camera reversed"),
            ("Show others' cameras", "hide video turn off webcams data"),
            ("Always show the preview first", "camera before call check"),
        ],
        SettingsTab::Sharing => &[
            (
                "Screen sharing",
                "stream window screenshare present sound quality",
            ),
            (
                QUICK_CAPTURE,
                "quick capture screenshot snip region shortcut hotkey keys",
            ),
        ],
        SettingsTab::Sounds => &[
            ("Play sounds", "mute silence off effects"),
            ("Volume", "louder quieter loud quiet"),
            (
                SOUNDBOARD,
                "effects memes funny people play call turn off mute",
            ),
            ("Calls", "ring ringtone ringing sound"),
            ("People in your call", "join leave sound"),
            ("Your voice", "mute unmute deafen join leave sound"),
            ("Messages", "ping mention dm sound"),
        ],
        SettingsTab::Notifications => &[
            (
                "Show notifications",
                "alerts pop up popup banner desktop turn off mentions",
            ),
            (
                "Show message text in notifications",
                "preview hide content private",
            ),
            ("Calls", "ring ringing incoming notifications alerts"),
        ],
        SettingsTab::Privacy => &[
            (
                "Who can message me",
                "dm direct messages strangers requests block",
            ),
            ("Who can send me friend requests", "add strangers"),
            ("Crash reports", "telemetry diagnostics send errors bugs"),
        ],
        SettingsTab::About => &[
            ("YAPP", "app version what's new changelog"),
            ("Server", "address url host"),
            ("Server version", ""),
            (
                "Updates",
                "upgrade version check new download beta stable channel",
            ),
        ],
        SettingsTab::Blocked
        | SettingsTab::AiTools
        | SettingsTab::Developer
        | SettingsTab::Roles
        | SettingsTab::Apps
        | SettingsTab::Webhooks
        | SettingsTab::GitHub
        | SettingsTab::WorkspaceAiTools
        | SettingsTab::Invites
        | SettingsTab::RateLimits => &[],
    }
}

/// Whether the setting called `name` is on `tab`'s page with this server and on this
/// computer. The page asks before it draws one that may be missing and the search before
/// it offers it, so the two agree (`only_settings_that_are_there_are_offered`).
pub(crate) fn available(client: &ClientHandle, tab: SettingsTab, name: &str) -> bool {
    match (tab, name) {
        (SettingsTab::Profile, "Status" | "Your colour" | "Show my local time") => {
            client.server_has_profile_extras()
        }
        (SettingsTab::Account, "Two-step sign-in") => client.server_has_two_factor(),
        (SettingsTab::Account, "Passkeys") => client.server_has_passkeys(),
        (SettingsTab::Voice, "Microphone" | "Speakers" | "Make everyone equally loud") => {
            client.has_audio_devices()
        }
        // Without a camera of yours, others' still show.
        (SettingsTab::Video, "In calls" | "Show others' cameras") => true,
        (SettingsTab::Video, _) => client.has_camera(),
        (SettingsTab::Sounds, SOUNDBOARD) => client.server_has_soundboard(),
        (SettingsTab::Privacy, "Who can message me") => client.server_has_dm_requests(),
        (SettingsTab::Privacy, "Who can send me friend requests") => client.server_has_friends(),
        _ => true,
    }
}

/// Whether the search offers it: it's there ([`available`]), in the app as it runs now too.
pub(crate) fn offered(client: &ClientHandle, tab: SettingsTab, name: &str, cx: &App) -> bool {
    let running = name != QUICK_CAPTURE || crate::quick_capture::available(cx);
    running && available(client, tab, name)
}

/// Other words to find `tab`'s page by.
fn page_words(tab: SettingsTab) -> &'static str {
    match tab {
        SettingsTab::Profile => "me card",
        SettingsTab::Account => "security login",
        SettingsTab::Devices => "sessions",
        SettingsTab::Blocked => "block unblock ignore people",
        SettingsTab::AiTools => "mcp token claude assistant agent",
        SettingsTab::Developer => "bot api app token",
        SettingsTab::Appearance => "display",
        SettingsTab::Messages => "chat sending",
        SettingsTab::Voice => "audio call",
        SettingsTab::Video => "camera webcam",
        SettingsTab::Sharing => "screen",
        SettingsTab::Sounds => "audio",
        SettingsTab::Notifications => "alerts",
        SettingsTab::Privacy => "safety",
        SettingsTab::Roles => "permissions admin moderator rights groups people who can",
        SettingsTab::Apps => "bots integrations",
        SettingsTab::Webhooks => "integration github url post",
        SettingsTab::GitHub => "link cards preview pull request issue pr run",
        SettingsTab::WorkspaceAiTools => "mcp tokens claude members agent workspace",
        SettingsTab::Invites => "invite link code join people",
        SettingsTab::RateLimits => "spam slow limit blocked requests",
        SettingsTab::About => "version help",
    }
}

/// A setting that was found: where to go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Found {
    pub tab: SettingsTab,
    /// The setting's name, or the page's own when it's the page that was found.
    pub name: &'static str,
}

impl Found {
    /// The setting called `name` on `tab`'s page, for a button that leads to it.
    pub(crate) fn on(tab: SettingsTab, name: &'static str) -> Self {
        let listed = settings_on(tab).iter().any(|(n, _)| *n == name);
        debug_assert!(listed, "{name} is not on {tab:?}");
        Found { tab, name }
    }

    /// The page it's on, to say beside its name; `None` when it's the page itself.
    pub(crate) fn page(self) -> Option<&'static str> {
        (self.name != self.tab.label()).then(|| self.tab.label())
    }
}

/// How well `query` fits: 0 when `name` begins with it, 1 when its words all begin words
/// of `name`, 2 when they need `words` too, `None` when one is in neither.
pub(crate) fn fit(query: &str, name: &str, words: &str) -> Option<u8> {
    let begins = |text: &str, typed: &str| {
        text.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| word.starts_with(typed))
    };
    let whole = query.trim().to_lowercase();
    if !whole.is_empty() && name.to_lowercase().starts_with(&whole) {
        return Some(0);
    }
    let mut fit = None;
    for typed in query.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
        if typed.is_empty() {
            continue;
        }
        let this = match (begins(name, typed), begins(words, typed)) {
            (true, _) => 1,
            (false, true) => 2,
            (false, false) => return None,
        };
        fit = fit.max(Some(this));
    }
    fit
}

/// The settings on `tabs` that `query` finds and `there` says are there ([`available`]),
/// those named so first. None for an empty query.
pub(crate) fn matching(
    query: &str,
    tabs: &[SettingsTab],
    there: impl Fn(SettingsTab, &str) -> bool,
) -> Vec<Found> {
    let mut found = Vec::new();
    for &tab in tabs {
        let page = (tab.label(), page_words(tab));
        for &(name, words) in std::iter::once(&page).chain(settings_on(tab)) {
            if let Some(fit) = fit(query, name, words).filter(|_| there(tab, name)) {
                found.push((fit, Found { tab, name }));
            }
        }
    }
    found.sort_by_key(|(fit, _)| *fit);
    found.truncate(MAX_FOUND);
    found.into_iter().map(|(_, found)| found).collect()
}

/// The setting being shown: brought into view on its page and marked for a moment.
struct Sought {
    name: &'static str,
    page: ScrollHandle,
    /// What the mark is drawn in.
    colour: Hsla,
    /// Runs from when it was first drawn, as a page may load first, and ends the mark.
    time: Option<Task<()>>,
}

impl Global for Sought {}

/// Show the setting called `name` on the page that scrolls with `page`, once it's drawn.
/// The mark is drawn in `colour`.
pub(super) fn seek(name: &'static str, page: ScrollHandle, colour: Hsla, cx: &mut App) {
    cx.set_global(Sought {
        name,
        page,
        colour,
        time: None,
    });
}

/// Nothing is being shown: the person went elsewhere.
pub(super) fn forget(cx: &mut App) {
    if cx.has_global::<Sought>() {
        cx.remove_global::<Sought>();
    }
}

/// Whether the setting called `name` is marked now.
#[cfg(test)]
pub(crate) fn marked(name: &str, cx: &App) -> bool {
    cx.try_global::<Sought>()
        .is_some_and(|s| s.name == name && s.time.is_some())
}

/// A place on a settings page that finding a setting goes to.
pub(crate) trait Findable: ParentElement + Styled + Sized {
    /// This is the setting called `name` in [`settings_on`].
    fn findable(self, name: &'static str) -> Self {
        self.relative().child(spot(name))
    }
}

impl<E: ParentElement + Styled> Findable for E {}

/// Fills what holds it, and draws the mark there while `name` is sought.
fn spot(name: &'static str) -> impl IntoElement {
    canvas(
        move |at, window, cx| {
            #[cfg(test)]
            tests::drew(name, cx);
            reached(name, at, window, cx)
        },
        |at, mark, window, _| {
            if let Some(colour) = mark {
                let around = at.dilate(AROUND);
                let round = AROUND * 2.0;
                window.paint_quad(fill(around, colour.opacity(0.1)).corner_radii(round));
                let line = outline(around, colour, BorderStyle::Solid);
                window.paint_quad(line.corner_radii(round));
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// `name` is drawn at `at`. Its mark's colour, if it's the one sought; the first time,
/// bring it into view and start the time its mark has.
fn reached(
    name: &'static str,
    at: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Hsla> {
    let sought = cx.try_global::<Sought>().filter(|s| s.name == name)?;
    let mark = Some(sought.colour);
    if sought.time.is_some() {
        return mark;
    }
    let page = sought.page.clone();
    let shown = page.bounds();
    if at.top() < shown.top() + FROM_EDGE || at.bottom() > shown.bottom() - FROM_EDGE {
        // The page keeps it from going past its end.
        let up = at.top() - shown.top() - FROM_EDGE;
        let offset = page.offset();
        page.set_offset(point(offset.x, offset.y - up));
    }
    let window = window.window_handle();
    let draw_again = move |cx: &mut App| {
        // The window may have closed.
        let _ = window.update(cx, |_, window, _| window.refresh());
    };
    cx.defer(draw_again);
    let time = cx.spawn(async move |cx| {
        cx.background_executor().timer(MARKED_FOR).await;
        cx.update(|cx| {
            forget(cx);
            draw_again(cx);
        })
    });
    cx.global_mut::<Sought>().time = Some(time);
    mark
}
