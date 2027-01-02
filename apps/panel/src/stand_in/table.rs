//! Who sits at the stand-in table, and who hears what: as at a real one
//! (docs/plans/2026-12-25-networked-games.md, section 3), for one table. It passes nothing on
//! itself. What's to be passed on is in [`Goes`], in order.

use std::collections::HashMap;

use yapp_bot::games::{AtTable, Happens, Person as Player, Says, To as ProgramTo};
use yapp_domain::{GameLabel, GamePlayerId, ProgramTableId};
use yapp_protocol::game_tables::MOST_AT_A_TABLE;
use yapp_web_game::link::talk::{Heard, Message, Said, Somebody, To, Who};

/// As many as may sit at a table.
const NAMES: [&str; MOST_AT_A_TABLE] = [
    "Ada", "Bo", "Cleo", "Dan", "Eli", "Fay", "Gus", "Hana", "Ivo", "June", "Kim", "Leo", "Mia",
    "Noa", "Omar", "Pia",
];

/// A tab, for as long as it's connected.
pub type Tab = u64;

/// Something that's to be passed on.
#[derive(Debug, PartialEq)]
pub enum Goes {
    To(Tab, Heard),
    Program(Happens),
}

/// Somebody at the table. Of those, whoever has been connected the longest is first, and leads.
#[derive(Debug)]
pub struct Sits {
    pub tab: Tab,
    /// Which of [`NAMES`], and so which seat.
    who: usize,
}

impl Sits {
    pub fn name(&self) -> &'static str {
        NAMES[self.who]
    }

    pub fn seat(&self) -> u8 {
        self.who as u8 + 1
    }
}

#[derive(Debug)]
pub struct Table {
    game: GameLabel,
    /// The name it has for the program, while somebody sits there.
    id: Option<ProgramTableId>,
    people: Vec<Sits>,
    /// What the program knows each of [`NAMES`] by. Whoever comes back is the same person.
    players: [GamePlayerId; MOST_AT_A_TABLE],
    program: bool,
    /// How it goes, as each page said it. In YAPP that goes to their line in the channel, so
    /// nobody sits down by it.
    scores: HashMap<Tab, String>,
}

impl Table {
    pub fn new(game: GameLabel) -> Table {
        Table {
            game,
            id: None,
            people: Vec::new(),
            players: std::array::from_fn(|_| GamePlayerId::random()),
            program: false,
            scores: HashMap::new(),
        }
    }

    pub fn score_of(&self, tab: Tab) -> &str {
        self.scores.get(&tab).map_or("", String::as_str)
    }

    /// Without words it goes away.
    pub fn goes_so(&mut self, tab: Tab, score: &str) {
        match score.is_empty() {
            true => self.scores.remove(&tab),
            false => self.scores.insert(tab, score.to_owned()),
        };
    }

    pub fn people(&self) -> &[Sits] {
        &self.people
    }

    /// Whoever plays in `tab` sits down, as the first of the names that's free. Nobody new does
    /// at a full table.
    pub fn sits(&mut self, tab: Tab) -> Vec<Goes> {
        let free = |who: &usize| self.people.iter().all(|one| one.who != *who);
        let Some(who) = (0..NAMES.len()).find(free) else {
            return Vec::new();
        };
        if self.at(tab).is_some() {
            return Vec::new();
        }
        self.id.get_or_insert_with(ProgramTableId::random);
        self.people.push(Sits { tab, who });
        self.changed()
    }

    pub fn leaves(&mut self, tab: Tab) -> Vec<Goes> {
        self.scores.remove(&tab);
        let Some(at) = self.at(tab) else {
            return Vec::new();
        };
        self.people.remove(at);
        if self.people.is_empty() {
            let gone = self.id.take().filter(|_| self.program);
            return gone
                .into_iter()
                .map(|id| Goes::Program(Happens::Gone(id)))
                .collect();
        }
        self.changed()
    }

    /// Their line is gone for a moment, and back: they keep the seat, others lead before them,
    /// and their page is told that it missed something.
    pub fn line_drops(&mut self, tab: Tab) -> Vec<Goes> {
        let Some(at) = self.at(tab) else {
            return Vec::new();
        };
        let back = self.people.remove(at);
        self.people.push(back);
        let mut goes = vec![Goes::To(tab, Heard::Missed)];
        goes.extend(self.changed());
        goes
    }

    /// What the page in `tab` said.
    pub fn says(&mut self, tab: Tab, said: Said) -> Vec<Goes> {
        let Some(at) = self.at(tab) else {
            return Vec::new();
        };
        let seat = self.people[at].seat();
        let from = Who::Seat(seat);
        match said {
            Said::Say { to: To::Program, m } => {
                let id = self.id.filter(|_| self.program);
                let said = id.map(|table| Happens::Said {
                    table,
                    seat,
                    m: m.text().to_owned(),
                });
                said.into_iter().map(Goes::Program).collect()
            }
            Said::Say { to, m } => self.tell(Heard::Say { from, m }, |i, one| match to {
                To::All => i != at,
                To::Lead => i == 0,
                To::Seat(seat) => one.seat() == seat,
                To::Program => false,
            }),
            Said::Now { m } => self.tell(Heard::Now { from, m }, |i, _| i != at),
            Said::Afresh => vec![Goes::To(tab, self.here(Some(seat)))],
            Said::Listens | Said::Score { .. } => Vec::new(),
        }
    }

    /// The game's program is there, or isn't any more.
    pub fn program_is(&mut self, there: bool) -> Vec<Goes> {
        self.program = there;
        let mut goes = self.tell_people();
        if there {
            let tables = self.for_program().into_iter().collect();
            goes.push(Goes::Program(Happens::There(tables)));
        }
        goes
    }

    pub fn program_says(&mut self, says: Says) -> Vec<Goes> {
        let from = Who::Program;
        let ours = |table| self.id == Some(table);
        match says {
            Says::Say { table, to, m } if ours(table) => {
                let Some(m) = Message::new(&m) else {
                    return Vec::new();
                };
                self.tell(Heard::Say { from, m }, |_, one| match to {
                    ProgramTo::All => true,
                    ProgramTo::Seat(seat) => one.seat() == seat,
                })
            }
            Says::Now { table, m } if ours(table) => match Message::new(&m) {
                Some(m) => self.tell(Heard::Now { from, m }, |_, _| true),
                None => Vec::new(),
            },
            Says::Say { .. } | Says::Now { .. } | Says::Forgot(_) => Vec::new(),
        }
    }

    fn at(&self, tab: Tab) -> Option<usize> {
        self.people.iter().position(|one| one.tab == tab)
    }

    fn tell(&self, heard: Heard, whom: impl Fn(usize, &Sits) -> bool) -> Vec<Goes> {
        let people = self.people.iter().enumerate();
        let people = people.filter(|(i, one)| whom(*i, one));
        people
            .map(|(_, one)| Goes::To(one.tab, heard.clone()))
            .collect()
    }

    /// Who is there has changed.
    fn changed(&self) -> Vec<Goes> {
        let mut goes = self.tell_people();
        let table = self.for_program().filter(|_| self.program);
        goes.extend(table.map(|at| Goes::Program(Happens::Here(at))));
        goes
    }

    fn tell_people(&self) -> Vec<Goes> {
        let here = |one: &Sits| Goes::To(one.tab, self.here(Some(one.seat())));
        self.people.iter().map(here).collect()
    }

    fn here(&self, me: Option<u8>) -> Heard {
        let people = self.people.iter().map(|one| Somebody {
            seat: one.seat(),
            name: one.name().to_owned(),
        });
        Heard::Here {
            me,
            lead: self.people.first().map(Sits::seat),
            people: people.collect(),
            program: self.program,
        }
    }

    fn for_program(&self) -> Option<AtTable> {
        let people = self.people.iter().map(|one| Player {
            seat: one.seat(),
            player: Some(self.players[one.who]),
        });
        Some(AtTable {
            table: self.id?,
            game: self.game.clone(),
            people: people.collect(),
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn table() -> Table {
        Table::new(GameLabel::parse("Blocks").unwrap())
    }

    fn m(json: &str) -> Message {
        Message::new(json).unwrap()
    }

    /// Who heard `json` as something said.
    fn heard(goes: &[Goes], json: &str) -> Vec<Tab> {
        let mut who = Vec::new();
        for one in goes {
            match one {
                Goes::To(tab, Heard::Say { m, .. } | Heard::Now { m, .. }) if m.text() == json => {
                    who.push(*tab);
                }
                other => panic!("{other:?}"),
            }
        }
        who
    }

    /// Who `tab` is told is there, by seat, and who leads.
    fn sees(goes: &[Goes], tab: Tab) -> (Option<u8>, Option<u8>, Vec<u8>) {
        let mine = |one: &&Goes| matches!(one, Goes::To(to, Heard::Here { .. }) if *to == tab);
        let Some(Goes::To(
            _,
            Heard::Here {
                me, lead, people, ..
            },
        )) = goes.iter().find(mine)
        else {
            panic!("{tab} isn't told who is there: {goes:?}");
        };
        (*me, *lead, people.iter().map(|one| one.seat).collect())
    }

    #[test]
    fn everybody_is_told_who_is_there_and_who_leads() {
        let mut table = table();
        assert_eq!(sees(&table.sits(10), 10), (Some(1), Some(1), vec![1]));
        let second = table.sits(20);
        assert_eq!(sees(&second, 10), (Some(1), Some(1), vec![1, 2]));
        assert_eq!(sees(&second, 20), (Some(2), Some(1), vec![1, 2]));
        assert_eq!(table.sits(20), [], "they sit there already");
        let left = table.leaves(10);
        assert_eq!(sees(&left, 20), (Some(2), Some(2), vec![2]));
        // Whoever comes next is Ada again, and doesn't lead.
        assert_eq!(sees(&table.sits(30), 30), (Some(1), Some(2), vec![2, 1]));
    }

    #[test]
    fn said_to_the_others_to_the_leader_or_to_one_seat() {
        let mut table = table();
        for tab in [10, 20, 30] {
            table.sits(tab);
        }
        let mut says = |tab, to| heard(&table.says(tab, Said::Say { to, m: m("1") }), "1");
        assert_eq!(says(20, To::All), [10, 30]);
        assert_eq!(says(20, To::Lead), [10]);
        assert_eq!(says(10, To::Lead), [10], "also when that's you");
        assert_eq!(says(10, To::Seat(3)), [30]);
        assert_eq!(says(10, To::Seat(9)), [0; 0]);
        assert_eq!(says(10, To::Program), [0; 0], "there's none");
        assert_eq!(says(99, To::All), [0; 0], "who isn't there isn't heard");
        let now = table.says(30, Said::Now { m: m("2") });
        assert_eq!(heard(&now, "2"), [10, 20]);
    }

    #[test]
    fn a_line_that_dropped_keeps_the_seat_and_not_the_lead() {
        let mut table = table();
        table.sits(10);
        table.sits(20);
        let goes = table.line_drops(10);
        assert_eq!(goes[0], Goes::To(10, Heard::Missed), "before anything else");
        assert_eq!(sees(&goes, 10), (Some(1), Some(2), vec![2, 1]));
        // Its page asks to come in afresh, and is told who is there.
        let afresh = table.says(10, Said::Afresh);
        assert_eq!(sees(&afresh, 10), (Some(1), Some(2), vec![2, 1]));
    }

    #[test]
    fn a_full_table_takes_nobody_more() {
        let mut table = table();
        for tab in 0..MOST_AT_A_TABLE as u64 {
            assert_ne!(table.sits(tab), []);
        }
        assert_eq!(table.sits(99), []);
        assert_eq!(table.people().len(), MOST_AT_A_TABLE);
    }

    /// The table and who is there, as the program is told.
    fn here(goes: &[Goes]) -> (ProgramTableId, Vec<Player>) {
        let at = goes.iter().find_map(|one| match one {
            Goes::Program(Happens::Here(at)) => Some(at),
            Goes::Program(Happens::There(tables)) => tables.first(),
            _ => None,
        });
        let at = at.unwrap();
        assert_eq!(at.game.as_str(), "Blocks");
        (at.table, at.people.clone())
    }

    #[test]
    fn the_program_hears_who_is_there_and_what_is_said_to_it() {
        let mut table = table();
        assert_eq!(
            table.program_is(true),
            [Goes::Program(Happens::There(Vec::new()))]
        );
        let (id, people) = here(&table.sits(10));
        let ada = people[0].player;
        assert!(ada.is_some());
        let (to, text) = (To::Program, "{\"card\":7}");
        let said = table.says(10, Said::Say { to, m: m(text) });
        let hears = Happens::Said {
            table: id,
            seat: 1,
            m: text.to_owned(),
        };
        assert_eq!(said, [Goes::Program(hears)]);
        table.sits(20);
        let all = Says::Say {
            table: id,
            to: ProgramTo::All,
            m: "3".to_owned(),
        };
        assert_eq!(heard(&table.program_says(all.clone()), "3"), [10, 20]);
        let bo = Says::Say {
            table: id,
            to: ProgramTo::Seat(2),
            m: "4".to_owned(),
        };
        assert_eq!(heard(&table.program_says(bo), "4"), [20]);

        table.leaves(20);
        assert_eq!(table.leaves(10), [Goes::Program(Happens::Gone(id))]);
        // The next one to come is Ada, whom it knows, at a table it doesn't.
        let (next, people) = here(&table.sits(30));
        assert_ne!(next, id);
        assert_eq!(people[0].player, ada);
        assert_eq!(table.program_says(all), [], "that table is over");
    }

    #[test]
    fn a_program_that_comes_back_is_told_all_of_it_anew() {
        let mut table = table();
        table.sits(10);
        let goes = table.program_is(true);
        assert!(matches!(
            &goes[0],
            Goes::To(10, Heard::Here { program: true, .. })
        ));
        let (id, people) = here(&goes);
        assert_eq!(people.len(), 1);
        let goes = table.program_is(false);
        assert!(matches!(
            &goes[..],
            [Goes::To(10, Heard::Here { program: false, .. })]
        ));
        assert_eq!(here(&table.program_is(true)).0, id, "the same table");
    }

    #[test]
    fn how_it_goes_stands_with_whoever_plays() {
        let mut table = table();
        table.goes_so(10, "4 of 6");
        assert!(table.people().is_empty(), "nobody sits down by that");
        assert_eq!(table.score_of(10), "4 of 6");
        table.goes_so(10, "");
        assert_eq!(table.score_of(10), "");
        table.goes_so(10, "5 of 6");
        table.leaves(10);
        assert_eq!(table.score_of(10), "");
    }
}
