//! What's where in your call's bar, as a plain function of how the call is and how much
//! room there is. In the middle are the buttons that are always there, in the same order;
//! what else runs comes out on their left, so they never move under your hand; the rest
//! waits in More. Something at rest may wait there. Something that isn't at rest never
//! hides.

/// A button of the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Button {
    Terminal,
    Microphone,
    Headphones,
    Camera,
    Screen,
    More,
}

/// How much the bar's row has room for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Room {
    /// Words on what runs, and on Leave.
    Words,
    /// Icons on what runs.
    Icons,
    /// Icons on Leave too, and the headphones wait in More.
    Narrow,
}

impl Room {
    pub fn of(width: f32) -> Self {
        match width {
            w if w >= 528.0 => Room::Words,
            w if w >= 328.0 => Room::Icons,
            _ => Room::Narrow,
        }
    }
}

/// A terminal of yours, as far as the bar goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Terminal {
    /// None can be shared here.
    #[default]
    NotHere,
    AtRest,
    /// It asks, is shared, or is being stopped.
    Runs,
}

/// How the call is, as far as the bar goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Has {
    pub deafened: bool,
    /// Your camera has a button now, and so has your screen.
    pub camera: bool,
    pub screen: bool,
    pub terminal: Terminal,
    /// Two or more of camera, screen, terminal and a shared sound are on, so one row stops them all.
    pub several: bool,
    /// There are microphones and speakers to choose between, and cameras.
    pub devices: bool,
    pub cameras: bool,
    /// The call has sounds to play.
    pub sounds: bool,
    /// Only the sound of a program may be shared here.
    pub only_sound: bool,
    /// There's a game to play.
    pub games: bool,
    /// The call can be folded away.
    pub folds: bool,
    /// The chat can go under the call, beside it or away.
    pub chat: bool,
    /// You arranged the tiles, so they can be put back.
    pub arranged: bool,
}

/// What waits in More.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Waiting {
    Headphones,
    /// Always here, however much room there is: it's nothing that runs.
    Sounds,
    Games,
    Terminal,
    OnlySound,
    StopEverything,
    Fold,
    Tidy,
    /// Where the chat goes.
    ChatPlaces,
    /// The choices of a button, beside its name.
    Microphones,
    Speakers,
    Cameras,
}

impl Waiting {
    pub fn is_choices(self) -> bool {
        matches!(
            self,
            Waiting::ChatPlaces | Waiting::Microphones | Waiting::Speakers | Waiting::Cameras
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Layout {
    /// On the left, out of More while it runs.
    pub running: Vec<Button>,
    pub middle: Vec<Button>,
    pub more: Vec<Waiting>,
    /// Where the chat is, and fold, at the far right.
    pub chat: bool,
    pub fold: bool,
    /// And before those, once there's something to tidy.
    pub tidy: bool,
}

impl Layout {
    /// The buttons the arrows go through, from the left.
    pub fn buttons(&self) -> Vec<Button> {
        self.running.iter().chain(&self.middle).copied().collect()
    }
}

pub(crate) fn layout(has: Has, room: Room) -> Layout {
    let headphones_wait = room == Room::Narrow && !has.deafened;
    // The narrowest bar holds everything but this: deafened, with a terminal out.
    let crowded = room == Room::Narrow && has.deafened && has.terminal == Terminal::Runs;
    let more: Vec<Waiting> = [
        (headphones_wait, Waiting::Headphones),
        (has.sounds, Waiting::Sounds),
        (has.games, Waiting::Games),
        (has.terminal == Terminal::AtRest, Waiting::Terminal),
        (has.only_sound, Waiting::OnlySound),
        (has.several, Waiting::StopEverything),
        (has.folds && crowded, Waiting::Fold),
        (has.arranged && room != Room::Words, Waiting::Tidy),
        (has.chat && room == Room::Narrow, Waiting::ChatPlaces),
        (has.devices, Waiting::Microphones),
        (has.devices, Waiting::Speakers),
        (has.cameras, Waiting::Cameras),
    ]
    .into_iter()
    .filter_map(|(there, what)| there.then_some(what))
    .collect();
    let middle = [
        (true, Button::Microphone),
        (!headphones_wait, Button::Headphones),
        (has.camera, Button::Camera),
        (has.screen, Button::Screen),
        (!more.is_empty(), Button::More),
    ];
    Layout {
        running: match has.terminal {
            Terminal::Runs => vec![Button::Terminal],
            Terminal::NotHere | Terminal::AtRest => Vec::new(),
        },
        middle: (middle.into_iter())
            .filter_map(|(there, button)| there.then_some(button))
            .collect(),
        more,
        chat: has.chat && room != Room::Narrow,
        fold: has.folds && !crowded,
        tidy: has.arranged && room == Room::Words,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOMS: [Room; 3] = [Room::Words, Room::Icons, Room::Narrow];

    /// Everything a call can be.
    fn all() -> impl Iterator<Item = Has> {
        let terminals = [Terminal::NotHere, Terminal::AtRest, Terminal::Runs];
        terminals.into_iter().flat_map(|terminal| {
            (0..4096).map(move |bits| Has {
                deafened: bits & 1 != 0,
                camera: bits & 2 != 0,
                screen: bits & 4 != 0,
                folds: bits & 8 != 0,
                several: bits & 16 != 0,
                devices: bits & 32 != 0,
                cameras: bits & 64 != 0,
                sounds: bits & 128 != 0,
                games: bits & 256 != 0,
                chat: bits & 512 != 0,
                arranged: bits & 1024 != 0,
                only_sound: bits & 2048 != 0,
                terminal,
            })
        })
    }

    #[test]
    fn at_rest_its_the_five() {
        let has = Has {
            camera: true,
            screen: true,
            terminal: Terminal::AtRest,
            devices: true,
            cameras: true,
            sounds: true,
            games: true,
            only_sound: true,
            ..Has::default()
        };
        for room in [Room::Words, Room::Icons] {
            let bar = layout(has, room);
            assert!(bar.running.is_empty());
            assert_eq!(
                bar.middle,
                [
                    Button::Microphone,
                    Button::Headphones,
                    Button::Camera,
                    Button::Screen,
                    Button::More
                ]
            );
            assert_eq!(
                bar.more,
                [
                    Waiting::Sounds,
                    Waiting::Games,
                    Waiting::Terminal,
                    Waiting::OnlySound,
                    Waiting::Microphones,
                    Waiting::Speakers,
                    Waiting::Cameras
                ]
            );
        }
    }

    #[test]
    fn what_isnt_at_rest_never_hides_at_any_width() {
        for has in all() {
            for room in ROOMS {
                let bar = layout(has, room);
                if has.deafened {
                    assert!(bar.middle.contains(&Button::Headphones), "{has:?} {room:?}");
                }
                assert_eq!(
                    bar.running.contains(&Button::Terminal),
                    has.terminal == Terminal::Runs
                );
                assert_eq!(bar.middle.contains(&Button::Camera), has.camera);
                assert_eq!(bar.middle.contains(&Button::Screen), has.screen);
                assert_eq!(bar.fold != bar.more.contains(&Waiting::Fold), has.folds);
                assert_eq!(
                    bar.chat != bar.more.contains(&Waiting::ChatPlaces),
                    has.chat
                );
                assert_eq!(bar.tidy != bar.more.contains(&Waiting::Tidy), has.arranged);
                // In one place, whatever it is.
                let twice = bar.more.contains(&Waiting::Headphones)
                    == bar.middle.contains(&Button::Headphones);
                assert!(!twice, "{has:?} {room:?}");
            }
        }
    }

    #[test]
    fn the_middle_stays_the_same_when_a_terminal_starts() {
        for has in all().filter(|has| has.devices && has.terminal == Terminal::AtRest) {
            for room in ROOMS {
                let shared = Has {
                    terminal: Terminal::Runs,
                    ..has
                };
                assert_eq!(layout(has, room).middle, layout(shared, room).middle);
            }
        }
    }

    #[test]
    fn more_is_there_only_with_something_in_it() {
        for has in all() {
            for room in ROOMS {
                let bar = layout(has, room);
                assert_eq!(bar.middle.contains(&Button::More), !bar.more.is_empty());
            }
        }
    }

    #[test]
    fn a_narrow_bar_puts_the_headphones_away_first() {
        assert_eq!(Room::of(1000.0), Room::Words);
        assert_eq!(Room::of(400.0), Room::Icons);
        assert_eq!(Room::of(250.0), Room::Narrow);
        let bar = layout(Has::default(), Room::Narrow);
        assert_eq!(bar.middle, [Button::Microphone, Button::More]);
        assert_eq!(bar.more, [Waiting::Headphones]);
    }
}
