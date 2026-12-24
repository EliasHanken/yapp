//! What a game's screen gives, as the app gets it. The app checks it: see
//! `yapp_box_game::picture`.

use yapp_box_game::picture::{Align, Area, Block, Change, Colour, Ink, Item, Text};

use crate::half::screen;

impl From<screen::Change> for Change {
    fn from(change: screen::Change) -> Change {
        Change {
            layer: change.layer,
            add: change.add,
            items: change.items.into_iter().map(Item::from).collect(),
        }
    }
}

impl From<screen::Item> for Item {
    fn from(item: screen::Item) -> Item {
        match item {
            screen::Item::Block(block) => Item::Block(Block {
                at: area(block.at),
                radius: block.radius,
                fill: colour(block.fill),
            }),
            screen::Item::Text(text) => Item::Text(Text {
                at: area(text.at),
                size: text.size,
                bold: text.bold,
                align: match text.align {
                    screen::Align::Start => Align::Start,
                    screen::Align::Middle => Align::Middle,
                    screen::Align::End => Align::End,
                },
                colour: colour(text.colour),
                words: text.words,
            }),
        }
    }
}

fn area(area: screen::Area) -> Area {
    Area {
        x: area.x,
        y: area.y,
        w: area.w,
        h: area.h,
    }
}

fn colour(colour: screen::Colour) -> Colour {
    use screen::Theme;
    Colour::Theme(match colour {
        screen::Colour::Rgba(all) => return Colour::Rgba(all),
        screen::Colour::Theme(theme) => match theme {
            Theme::Ink => Ink::Ink,
            Theme::Quiet => Ink::Quiet,
            Theme::Paper => Ink::Paper,
            Theme::Raised => Ink::Raised,
            Theme::Edge => Ink::Edge,
            Theme::Accent => Ink::Accent,
            Theme::OnAccent => Ink::OnAccent,
        },
    })
}
