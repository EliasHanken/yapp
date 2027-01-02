//! What a thing brings to get a tile on the call's stage: who it's of and what it's called,
//! how it's shown, and what can be done with it. A tile's press, its buttons and its
//! right-click menu are all worked out from that, here and in one order, so every kind says
//! the same things in the same words. How each looks is its own (`shared_tile.rs`,
//! `camera_view.rs`); its place and size are the grid's.
//!
//! A new kind is one more [`Kind`] and [`TileId`], its [`Brings`] and its picture.

use gpui::SharedString;
use yapp_client_core::call::{ChatPlace, ShareId, ShareVolume};
use yapp_domain::UserId;

use super::arrange::Way;
use super::tile_size::{Detail, TileSize};
use crate::icons::Icon;
use crate::one_sign::Said;
use crate::share::Another;
use crate::share_sound::SoundSwitch;
use crate::watchers::{Watchers, YOUR_NAME_SHOWS};

/// Which tile, wherever it stands: its place, its menu and what is asked of it go by this,
/// and not by whose it is alone, as one person can have several.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TileId {
    /// One of the two they may share.
    Share(ShareId),
    Terminal(UserId),
    /// Someone in the call, or being called: they keep their place when they pick up.
    Person(UserId),
    /// The game they play: yours, in YAPP's window (`games/inside.rs`).
    Game(UserId),
}

impl TileId {
    pub(crate) fn whose(self) -> UserId {
        match self {
            TileId::Share(share) => share.user,
            TileId::Terminal(user) | TileId::Person(user) | TileId::Game(user) => user,
        }
    }

    /// `part` of this tile, as an element's name.
    pub(crate) fn part(self, part: &str) -> SharedString {
        let (kind, user) = match self {
            TileId::Share(share) if share.slot.is_second() => ("second-share", share.user),
            TileId::Share(share) => ("share", share.user),
            TileId::Terminal(user) => ("terminal", user),
            TileId::Person(user) => ("person", user),
            TileId::Game(user) => ("game", user),
        };
        SharedString::from(format!("{part}-{kind}-{user}"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Face,
    Camera,
    Share,
    Terminal,
    /// One you play, in YAPP's window.
    Game,
}

impl Kind {
    pub(crate) fn sign(self) -> Icon {
        match self {
            Kind::Face => Icon::Profile,
            Kind::Camera => Icon::Camera,
            Kind::Share => Icon::Share,
            Kind::Terminal => Icon::Terminal,
            Kind::Game => Icon::Game,
        }
    }

    /// Whether what's in it can be made out on a tile of `size`; smaller, it shows its sign.
    pub(crate) fn readable_in(self, size: TileSize) -> bool {
        self != Kind::Terminal || size.shows_a_terminal()
    }
}

/// How it's shown to you now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shown {
    /// You haven't opened it: nothing of it is sent to you.
    Closed,
    /// On its tile.
    Small,
    /// Filling the main area.
    Large,
    /// Yours, put away for you alone.
    Hidden,
    /// In a small window of its own.
    Out,
    /// You blocked whoever shares it.
    Blocked,
    /// Yours, once you've picked what it is in the system's picker.
    Picking,
}

/// What the ♪ on a share says.
pub(crate) const WITH_SOUND: &str = "With sound";

/// What a tile brings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Brings {
    pub id: TileId,
    pub kind: Kind,
    /// "Ada's screen", "Your terminal".
    pub name: String,
    pub shown: Shown,
    pub yours: bool,
    /// Who watches it, where that's known: a screen, or your own terminal.
    pub watched_by: Option<Watchers>,
    /// Everyone in the call reads who watches it: said before you open it.
    pub name_shows: bool,
    /// It can go into a small window of its own now.
    pub pops_out: bool,
    /// Why it can't, where that's said in its place.
    pub stays_in: Option<StaysIn>,
    /// Large, with nothing else in the window.
    pub alone: bool,
    /// It's your share, and you could share another beside it now.
    pub another: Option<Another>,
    /// It's your share, and it could show something else now.
    pub switches: bool,
    /// Its sound, if it's yours and has one to share.
    pub sound: Option<SoundSwitch>,
    /// What it says besides its name, if it's yours.
    pub said: Vec<Said>,
    /// Someone else's share, which has sound now. An app or a server from before that was said
    /// leaves it out, so without this it may have some all the same.
    pub with_sound: bool,
    /// How loud its sound is for you, if it's someone else's share and you watch it.
    pub volume: Option<ShareVolume>,
    /// Whether every share's sound gets quieter while people talk: said beside the volume.
    pub quieter: bool,
    /// Whether it's bigger than the others, where it can be one or the other.
    pub bigger: Option<bool>,
    /// Reactions can be thrown at it.
    pub throws: bool,
    /// Where it can go among the others, if anywhere.
    pub moves: Option<Moves>,
    /// What only a game has.
    pub game: Option<InGame>,
}

/// Why a tile can't go into a window of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StaysIn {
    pub why: &'static str,
    /// It could at another time: its button stays too, and not only its row in the menu.
    pub for_now: bool,
}

impl StaysIn {
    pub(crate) fn for_now(why: &'static str) -> Self {
        StaysIn { why, for_now: true }
    }

    pub(crate) fn always(why: &'static str) -> Self {
        let for_now = false;
        StaysIn { why, for_now }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct InGame {
    /// It stopped by itself.
    pub ended: bool,
    /// Where the chat goes, if that's chosen here: outside your call nothing else has it.
    pub chat: Option<ChatPlace>,
    /// Whether its program knows you, while you play one that has a program.
    pub knows_you: Option<bool>,
}

/// Where a tile can go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Moves {
    /// Whether someone stands there to change places with, for each of [`Way::ALL`].
    pub ways: [bool; 4],
    /// You arranged the tiles, so they can all be put back.
    pub tidy: bool,
}

/// Something to do with a tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TileAction {
    Watch,
    /// Show yours to yourself again.
    Show,
    Large,
    /// From filling the main area, to its tile.
    Back,
    PopOut,
    /// Two by two places from now on, or one as the others.
    Bigger(bool),
    /// Opens where it can go.
    Moves(Moves),
    Move(Way),
    /// All the tiles as at the start.
    Tidy,
    /// Opens the reactions to throw at it.
    Reactions,
    /// The one of them so far down ([`crate::thrown::offered`]).
    Throw(usize),
    /// Nothing else in the window.
    OnlyThis,
    /// The rest again.
    TheRestToo,
    Hide,
    /// Send yours with its sound from now on, or without.
    Sound(bool),
    Volume(ShareVolume),
    /// Every share's sound gets quieter while people talk from now on, or not.
    Quieter(bool),
    Message,
    ViewProfile,
    StopWatching,
    /// Another of your screens or windows, in place of this one.
    Switch,
    /// One more of your screens or windows, beside this one.
    ShareAnother,
    /// You don't want the one you're picking any more.
    CallOff,
    /// For everyone: yours is over.
    StopSharing,
    /// Where the chat goes from now on.
    Chat(ChatPlace),
    /// Say yes to your game's program after all.
    LetKnow,
    /// Take that back.
    Forget,
    /// Close your game and get up.
    Leave,
    /// Put away that it stopped.
    Close,
}

impl Brings {
    /// Nothing is known yet of the tile `id` but whose it is.
    pub(crate) fn bare(id: TileId, yours: bool, alone: bool) -> Self {
        Brings {
            throws: false,
            id,
            kind: Kind::Face,
            name: String::new(),
            shown: Shown::Small,
            yours,
            watched_by: None,
            name_shows: false,
            pops_out: false,
            stays_in: None,
            alone,
            another: None,
            switches: false,
            sound: None,
            said: Vec::new(),
            with_sound: false,
            volume: None,
            quieter: true,
            bigger: None,
            moves: None,
            game: None,
        }
    }

    /// What ends it, if it's your game.
    fn ends_game(&self) -> Option<TileAction> {
        self.game.map(|game| match game.ended {
            true => TileAction::Close,
            false => TileAction::Leave,
        })
    }

    /// What is said of it besides its name: that it has sound, that your name will show, before
    /// you open it, and who watches.
    pub(crate) fn described(&self) -> Option<String> {
        let shows = self
            .asks_for_your_name()
            .then(|| YOUR_NAME_SHOWS.to_owned());
        let sound = self.with_sound.then(|| format!("{WITH_SOUND}."));
        let all: Vec<_> = (sound.into_iter().chain(shows))
            .chain(self.watched_by.as_ref().map(|by| by.words(None)))
            .collect();
        (!all.is_empty()).then(|| all.join(" "))
    }

    /// Not opened yet, and your name will show once it is.
    pub(crate) fn asks_for_your_name(&self) -> bool {
        self.name_shows && self.shown == Shown::Closed
    }

    /// Whether a tile of `size` has no room to say that your name will show. Then a press opens
    /// its menu, which says so before Watch.
    pub(crate) fn asks_in_its_menu(&self, size: TileSize) -> bool {
        self.asks_for_your_name() && !size.has_a_line()
    }

    /// What a press on the tile does, and that in a word for a screen reader.
    pub(crate) fn press(&self) -> Option<(TileAction, &'static str)> {
        match (self.shown, self.kind) {
            (_, Kind::Face) => None,
            (Shown::Closed, _) => Some((TileAction::Watch, "watch")),
            (Shown::Small, Kind::Terminal | Kind::Game) => Some((TileAction::Large, "open")),
            (Shown::Small, _) => Some((TileAction::Large, "enlarge")),
            (Shown::Hidden, _) => Some((TileAction::Show, "hidden for you. Show")),
            (Shown::Large | Shown::Out | Shown::Blocked | Shown::Picking, _) => None,
        }
    }

    /// Whether it has a button that pops it out, or that says why it can't just now.
    pub(crate) fn pop_out_button(&self) -> bool {
        self.pops_out || self.stays_in.is_some_and(|stays| stays.for_now)
    }

    /// The button that comes over a tile of `size` once it's pointed at or the keys get to
    /// it: where it isn't among [`Self::buttons`], popping it out. Not where a press asks
    /// for your name in the menu first: that has it too.
    pub(crate) fn comes(&self, size: TileSize) -> Option<TileAction> {
        let there = match (self.shown, size.detail()) {
            (_, Detail::Sign) => false,
            (Shown::Closed, _) => !self.asks_in_its_menu(size),
            (Shown::Small, Detail::Label) => self.kind == Kind::Share,
            _ => false,
        };
        (there && self.pop_out_button()).then_some(TileAction::PopOut)
    }

    /// The buttons over its picture on a tile with room for `detail`. A press on the tile
    /// makes it large, so where there's room for one it's another; for yours, the one that
    /// ends it.
    pub(crate) fn buttons(&self, detail: Detail) -> Vec<TileAction> {
        if self.shown != Shown::Small {
            return Vec::new();
        }
        let end = match (self.ends_game(), self.yours) {
            (Some(end), _) => end,
            (None, true) => TileAction::StopSharing,
            (None, false) => TileAction::StopWatching,
        };
        // While it's being picked, its own tile says so.
        let another = self.another.filter(|another| *another == Another::Offered);
        let another = another.map(|_| TileAction::ShareAnother);
        match detail {
            Detail::Sign => Vec::new(),
            Detail::Label => another.into_iter().chain([end]).collect(),
            Detail::All => [
                Some(TileAction::Large),
                self.pop_out_button().then_some(TileAction::PopOut),
                self.sound
                    .as_ref()
                    .map(|sound| TileAction::Sound(!sound.on)),
                self.switches.then_some(TileAction::Switch),
                another,
                (self.yours && self.game.is_none()).then_some(TileAction::Hide),
                Some(end),
            ]
            .into_iter()
            .flatten()
            .collect(),
        }
    }

    /// Its menu's rows, with a line between two groups: only what works now, and Pop out also
    /// where the menu says why it doesn't; last, where it never does.
    pub(crate) fn rows(&self) -> Vec<Vec<TileAction>> {
        let (opened, large) = match self.shown {
            Shown::Small => (true, false),
            Shown::Large => (true, true),
            Shown::Closed | Shown::Hidden => (false, false),
            Shown::Out | Shown::Blocked => return Vec::new(),
            Shown::Picking => return vec![vec![TileAction::CallOff]],
        };
        let shared = matches!(self.kind, Kind::Share | Kind::Terminal);
        let never = self.stays_in.is_some() && !self.pop_out_button();
        let never = never && self.shown != Shown::Hidden;
        let place = [
            self.press().map(|(action, _)| action),
            (self.bigger.filter(|_| !large)).map(|bigger| TileAction::Bigger(!bigger)),
            (self.moves.filter(|_| !large)).map(TileAction::Moves),
            large.then_some(TileAction::Back),
            (self.shown != Shown::Hidden && self.pop_out_button()).then_some(TileAction::PopOut),
            large.then_some(match self.alone {
                true => TileAction::TheRestToo,
                false => TileAction::OnlyThis,
            }),
            (opened && shared && self.yours).then_some(TileAction::Hide),
            (opened && self.throws).then_some(TileAction::Reactions),
        ];
        let chat = self.game.and_then(|game| game.chat).filter(|_| large);
        let chat = [
            chat.map(|_| TileAction::Chat(ChatPlace::Below)),
            chat.map(|_| TileAction::Chat(ChatPlace::Beside)),
        ];
        let volume = self.volume.filter(|_| opened);
        let heard = [
            (self.sound.as_ref()).map(|sound| TileAction::Sound(!sound.on)),
            volume.map(TileAction::Volume),
            volume.map(|_| TileAction::Quieter(!self.quieter)),
        ];
        let theirs = shared && !self.yours;
        let person = [
            theirs.then_some(TileAction::Message),
            theirs.then_some(TileAction::ViewProfile),
            (self.game.and_then(|game| game.knows_you)).map(|known| match known {
                true => TileAction::Forget,
                false => TileAction::LetKnow,
            }),
        ];
        let end = [
            (theirs && opened).then_some(TileAction::StopWatching),
            self.switches.then_some(TileAction::Switch),
            self.another.map(|_| TileAction::ShareAnother),
            (shared && self.yours).then_some(TileAction::StopSharing),
            self.ends_game(),
        ];
        let groups: [Vec<_>; 6] = [
            place.into_iter().flatten().collect(),
            chat.into_iter().flatten().collect(),
            heard.into_iter().flatten().collect(),
            person.into_iter().flatten().collect(),
            end.into_iter().flatten().collect(),
            never.then_some(TileAction::PopOut).into_iter().collect(),
        ];
        let some = groups.into_iter().filter(|group| !group.is_empty());
        some.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(kind: Kind, yours: bool, shown: Shown) -> Brings {
        let user = UserId::new();
        Brings {
            id: match kind {
                Kind::Share => TileId::Share(user.into()),
                Kind::Terminal => TileId::Terminal(user),
                Kind::Face | Kind::Camera => TileId::Person(user),
                Kind::Game => TileId::Game(user),
            },
            kind,
            name: "Ada's".to_owned(),
            shown,
            yours,
            watched_by: None,
            name_shows: false,
            pops_out: false,
            stays_in: None,
            alone: false,
            another: None,
            switches: false,
            sound: None,
            said: Vec::new(),
            with_sound: false,
            volume: None,
            quieter: true,
            bigger: None,
            throws: false,
            moves: None,
            game: None,
        }
    }

    fn rows(tile: &Brings) -> Vec<TileAction> {
        tile.rows().into_iter().flatten().collect()
    }

    use TileAction::*;

    #[test]
    fn someone_s_share_offers_what_works_now_and_no_more() {
        let theirs = |shown| tile(Kind::Share, false, shown);
        assert_eq!(rows(&theirs(Shown::Closed)), [Watch, Message, ViewProfile]);
        let volume = ShareVolume::default();
        let small = Brings {
            pops_out: true,
            volume: Some(volume),
            ..theirs(Shown::Small)
        };
        assert_eq!(
            small.rows(),
            [
                vec![Large, PopOut],
                vec![Volume(volume), Quieter(false)],
                vec![Message, ViewProfile],
                vec![StopWatching]
            ]
        );
        assert_eq!(
            rows(&theirs(Shown::Large)),
            [Back, OnlyThis, Message, ViewProfile, StopWatching],
            "it can't pop out now"
        );
        assert!(rows(&theirs(Shown::Blocked)).is_empty());
        assert!(rows(&theirs(Shown::Out)).is_empty(), "its place has a menu");
    }

    #[test]
    fn popping_out_is_offered_before_you_watch_and_says_why_it_cant() {
        let size = |width, height| TileSize { width, height };
        let (sign, small, big) = (size(72.0, 40.0), size(160.0, 90.0), size(320.0, 180.0));
        let closed = Brings {
            pops_out: true,
            ..tile(Kind::Share, false, Shown::Closed)
        };
        assert_eq!(rows(&closed), [Watch, PopOut, Message, ViewProfile]);
        assert_eq!(closed.comes(sign), None);
        assert_eq!(closed.comes(small), Some(PopOut));
        assert_eq!(closed.comes(big), Some(PopOut));
        // Others will see you watch, and there's no room to say so: its menu does.
        let shows = Brings {
            name_shows: true,
            ..closed.clone()
        };
        let narrow = size(140.0, 80.0);
        assert!(shows.asks_in_its_menu(narrow));
        assert_eq!(shows.comes(narrow), None);
        assert_eq!(shows.comes(big), Some(PopOut));

        let watched = Brings {
            shown: Shown::Small,
            ..closed
        };
        assert_eq!(watched.comes(small), Some(PopOut));
        assert_eq!(watched.comes(big), None, "it's among the others there");
        let full = Brings {
            pops_out: false,
            stays_in: Some(StaysIn::for_now("Four are out.")),
            ..watched
        };
        assert_eq!(full.comes(small), Some(PopOut));
        assert_eq!(full.buttons(Detail::All), [Large, PopOut, StopWatching]);
        assert!(rows(&full).contains(&PopOut));
        // What never works here has its row, last, and no button.
        let never = Brings {
            stays_in: Some(StaysIn::always("Not on this system.")),
            ..full
        };
        assert_eq!(never.comes(small), None);
        assert_eq!(never.buttons(Detail::All), [Large, StopWatching]);
        let wanted = [Large, Message, ViewProfile, StopWatching, PopOut];
        assert_eq!(rows(&never), wanted);
    }

    #[test]
    fn reactions_are_thrown_at_what_you_see() {
        let throws = |kind, shown| Brings {
            throws: true,
            ..tile(kind, false, shown)
        };
        for shown in [Shown::Small, Shown::Large] {
            assert!(rows(&throws(Kind::Share, shown)).contains(&Reactions));
            assert!(rows(&throws(Kind::Camera, shown)).contains(&Reactions));
        }
        assert_eq!(rows(&throws(Kind::Face, Shown::Small)), [Reactions]);
        for shown in [Shown::Closed, Shown::Hidden, Shown::Out, Shown::Blocked] {
            assert!(!rows(&throws(Kind::Share, shown)).contains(&Reactions));
        }
    }

    #[test]
    fn every_kind_moves_and_gets_bigger_where_it_can() {
        let moves = super::Moves {
            ways: [false, true, false, true],
            tidy: false,
        };
        for kind in [Kind::Face, Kind::Camera, Kind::Share, Kind::Terminal] {
            for shown in [Shown::Small, Shown::Closed, Shown::Hidden] {
                let one = Brings {
                    bigger: Some(true),
                    moves: Some(moves),
                    ..tile(kind, false, shown)
                };
                let rows = rows(&one);
                assert!(rows.contains(&Bigger(false)), "{kind:?} {shown:?}");
                assert!(
                    rows.contains(&TileAction::Moves(moves)),
                    "{kind:?} {shown:?}"
                );
            }
            let large = Brings {
                bigger: Some(false),
                moves: Some(moves),
                ..tile(kind, false, Shown::Large)
            };
            assert!(!rows(&large).contains(&Bigger(true)), "it has no place");
        }
    }

    #[test]
    fn whatever_you_share_can_be_stopped_from_its_tile_however_it_is_shown() {
        for kind in [Kind::Share, Kind::Terminal] {
            for shown in [Shown::Small, Shown::Large, Shown::Hidden] {
                let yours = tile(kind, true, shown);
                assert_eq!(
                    rows(&yours).last(),
                    Some(&StopSharing),
                    "{kind:?} {shown:?}"
                );
                assert!(!rows(&yours).contains(&StopWatching));
                assert!(!rows(&yours).contains(&Message), "nobody to write to");
            }
            let small = tile(kind, true, Shown::Small);
            assert_eq!(small.buttons(Detail::Label), [StopSharing]);
            assert_eq!(small.buttons(Detail::All), [Large, Hide, StopSharing]);
            let first = Brings {
                another: Some(Another::Offered),
                ..small
            };
            assert_eq!(first.buttons(Detail::Label), [ShareAnother, StopSharing]);
            assert_eq!(
                first.buttons(Detail::All),
                [Large, ShareAnother, Hide, StopSharing]
            );
            let hidden = tile(kind, true, Shown::Hidden);
            assert_eq!(rows(&hidden), [Show, StopSharing]);
        }
    }

    #[test]
    fn whatever_a_button_does_is_in_the_menu_too() {
        for kind in [Kind::Share, Kind::Terminal] {
            for yours in [true, false] {
                let small = Brings {
                    pops_out: !yours,
                    ..tile(kind, yours, Shown::Small)
                };
                for button in small.buttons(Detail::All) {
                    assert!(rows(&small).contains(&button), "{kind:?}: {button:?}");
                }
            }
        }
    }

    #[test]
    fn your_share_s_sound_turns_the_other_way() {
        let with = |on| {
            let sound = SoundSwitch {
                what: "Sound of this computer".to_owned(),
                on,
                state: "",
                note: None,
                words: true,
            };
            let yours = tile(Kind::Share, true, Shown::Small);
            rows(&Brings {
                sound: Some(sound),
                ..yours
            })
        };
        assert_eq!(with(false), [Large, Hide, Sound(true), StopSharing]);
        assert_eq!(with(true), [Large, Hide, Sound(false), StopSharing]);
    }

    #[test]
    fn a_camera_gets_larger_and_a_face_has_only_its_person() {
        assert_eq!(rows(&tile(Kind::Camera, false, Shown::Small)), [Large]);
        assert_eq!(
            rows(&tile(Kind::Camera, true, Shown::Large)),
            [Back, OnlyThis]
        );
        assert!(rows(&tile(Kind::Face, false, Shown::Small)).is_empty());
    }

    #[test]
    fn a_game_has_its_own_way_out_and_the_chat_s_place_outside_a_call() {
        let game = |shown, ended: bool, chat| Brings {
            pops_out: !ended,
            game: Some(InGame {
                ended,
                chat,
                knows_you: None,
            }),
            ..tile(Kind::Game, true, shown)
        };
        let small = game(Shown::Small, false, None);
        assert_eq!(rows(&small), [Large, PopOut, Leave]);
        assert_eq!(small.buttons(Detail::All), [Large, PopOut, Leave]);
        assert_eq!(small.buttons(Detail::Label), [Leave]);
        let beside = Some(ChatPlace::Beside);
        let large = game(Shown::Large, false, beside).rows();
        let places = vec![Chat(ChatPlace::Below), Chat(ChatPlace::Beside)];
        let wanted = [vec![Back, PopOut, OnlyThis], places, vec![Leave]];
        assert_eq!(large, wanted);
        let ended = game(Shown::Large, true, None);
        assert_eq!(rows(&ended), [Back, OnlyThis, Close]);
        for (known, says) in [(false, LetKnow), (true, Forget)] {
            let mut with_a_program = game(Shown::Large, false, None);
            with_a_program.game.as_mut().unwrap().knows_you = Some(known);
            assert_eq!(rows(&with_a_program), [Back, PopOut, OnlyThis, says, Leave]);
        }
    }

    #[test]
    fn a_press_does_the_first_thing_in_the_menu() {
        for kind in [Kind::Camera, Kind::Share, Kind::Terminal, Kind::Game] {
            for shown in [Shown::Closed, Shown::Small, Shown::Hidden] {
                let tile = tile(kind, false, shown);
                let press = tile.press().map(|(action, _)| action);
                assert_eq!(press, rows(&tile).first().copied(), "{kind:?} {shown:?}");
            }
        }
    }
}
