//! Fast or Deep, or which model: of those that the agent's owner allowed at its computer, and how
//! hard it thinks.
//!
//! Which one is Fast and which is Deep only the owner can say. Until they have, the button has the
//! model's own name, and its menu all of them. Where there's nothing to choose there's no button.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use yapp_client_core::Speed;
use yapp_domain::UserId;
use yapp_protocol::agent_offer::{AgentEffortDto, AgentModelDto};
use yapp_protocol::agents::AgentDto;

use super::layout::pill;
use crate::icons::{Icon, icon};
use crate::segmented::low_ground;
use crate::shell::Shell;
use crate::small_moves::turning::turning;
use crate::ui::focus::{reachable, ring_around};
use crate::ui::menu::{Edge, Menu, MenuEvent, MenuItem, MenuSlider, Scale};
use crate::ui::tooltip::{Tips as _, Tooltip};

/// The widest the button gets, for a model with a long name.
const WIDEST: f32 = 180.0;

/// What there is to choose from.
pub(super) enum Speeds<'a> {
    Nothing,
    /// The one for what's small, and the one for what's hard.
    Picks {
        fast: &'a AgentModelDto,
        deep: &'a AgentModelDto,
        deep_is_usual: bool,
    },
    Models {
        all: &'a [AgentModelDto],
        usual: &'a AgentModelDto,
    },
}

/// What's lit, and what's sent for it.
#[derive(Debug, PartialEq)]
pub(super) struct Pick {
    word: String,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
}

fn least(model: &AgentModelDto) -> Option<&AgentEffortDto> {
    model.efforts.first()
}

fn most(model: &AgentModelDto) -> Option<&AgentEffortDto> {
    model.efforts.last()
}

/// Where among its efforts `model` is, by what was chosen for it, or else the usual.
fn effort_at(model: &AgentModelDto, chosen: Option<&str>) -> Option<usize> {
    let find = |id: Option<&str>| model.efforts.iter().position(|one| Some(&*one.id) == id);
    find(chosen).or_else(|| find(model.usual_effort.as_deref()))
}

impl<'a> Speeds<'a> {
    pub(super) fn of(agent: &'a AgentDto) -> Speeds<'a> {
        let find = |id: &Option<String>| {
            let id = id.as_deref()?;
            agent.models.iter().find(|model| model.id == id)
        };
        if let (Some(fast), Some(deep)) = (find(&agent.quick_model), find(&agent.deep_model)) {
            let deep_is_usual = agent.usual_model == agent.deep_model;
            return Speeds::Picks {
                fast,
                deep,
                deep_is_usual,
            };
        }
        match find(&agent.usual_model) {
            Some(usual) if agent.models.len() > 1 || usual.efforts.len() > 1 => Speeds::Models {
                all: &agent.models,
                usual,
            },
            _ => Speeds::Nothing,
        }
    }

    fn is_deep(chosen: Option<&Speed>, deep: &AgentModelDto, is_usual: bool) -> bool {
        match chosen {
            Some(Speed::Fast) => false,
            Some(Speed::Deep) => true,
            Some(Speed::Model { id, .. }) => *id == deep.id,
            None => is_usual,
        }
    }
}

/// The one that's lit when `chosen` was chosen last. It's sent with its model wherever it was named
/// here, and as the agent's usual where nobody chose.
pub(super) fn pick(speeds: &Speeds<'_>, chosen: Option<&Speed>) -> Option<Pick> {
    match *speeds {
        Speeds::Nothing => None,
        Speeds::Picks {
            fast,
            deep,
            deep_is_usual,
        } => {
            let (word, model, effort) = match Speeds::is_deep(chosen, deep, deep_is_usual) {
                true => ("Deep", deep, most(deep)),
                false => ("Fast", fast, least(fast)),
            };
            Some(Pick {
                word: word.to_owned(),
                model: Some(model.id.clone()),
                effort: effort.map(|effort| effort.id.clone()),
            })
        }
        Speeds::Models { all, usual } => {
            let named = chosen.and_then(|chosen| match chosen {
                Speed::Model { id, effort } => {
                    Some((all.iter().find(|one| one.id == *id)?, effort.as_deref()))
                }
                _ => None,
            });
            Some(match named {
                None => Pick {
                    word: usual.name.clone(),
                    model: None,
                    effort: None,
                },
                Some((model, effort)) => Pick {
                    word: model.name.clone(),
                    model: Some(model.id.clone()),
                    effort: effort
                        .filter(|id| model.efforts.iter().any(|one| one.id == *id))
                        .map(str::to_owned),
                },
            })
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Does {
    Take(Speed),
    /// The model thinks this hard. The menu stays open.
    Think(Speed),
}

impl Shell {
    /// What's lit of Fast and Deep, or of the models, as a button that opens the menu of them.
    pub(super) fn render_speed(&self, agent: UserId, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = self.theme;
        let c = t.colors;
        let offer = self.offer_of(agent)?;
        let lit = pick(&Speeds::of(offer), self.chosen_for(agent).speed.as_ref())?;
        let word = SharedString::from(lit.word);
        let button = pill("speed", &t)
            .max_w(px(WIDEST))
            .bg(low_ground(&t))
            .pl(px(10.0))
            .child(
                div()
                    .min_w_0()
                    .debug_selector(|| "speed-word".into())
                    .child(turning("speed-word", word.clone())),
            )
            .child(div().flex_none().child(icon(Icon::Unfold, 12.0, c.soft)));
        let button = match self.asks_agent().is_some() {
            false => button.role(Role::Label).aria_value(word),
            true => button
                .role(Role::Button)
                .aria_label(SharedString::from(format!("{word}. How fast it is")))
                .tip(Tooltip::builder("How fast it is", t))
                .map(reachable)
                .cursor_pointer()
                .hover(|s| s.bg(c.fill))
                .focus_visible(|s| s.shadow(ring_around(&c)))
                .on_click(cx.listener(|this, click, window, cx| {
                    this.ai_field.speeds.button_clicked((), click, window, cx);
                    cx.notify();
                })),
        };
        let menu = self.render_speeds_menu(cx);
        let both = div().relative().min_w_0().child(button).children(menu);
        Some(both.into_any_element())
    }

    fn render_speeds_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.ai_field.speeds.target()?;
        let offer = self.offer_of(self.asks_agent()?.id)?;
        let chosen = self.chosen_for(offer.bot.id).speed;
        let mut menu = Menu::new("speeds-menu", "How fast it is").width(280.0);
        match Speeds::of(offer) {
            Speeds::Nothing => return None,
            Speeds::Picks {
                fast,
                deep,
                deep_is_usual,
            } => {
                let is_deep = Speeds::is_deep(chosen.as_ref(), deep, deep_is_usual);
                let item = |speed, word, glyph, about: &str, model: &AgentModelDto, effort, lit| {
                    let thinks = |effort: &AgentEffortDto| {
                        format!("{}, {}", model.name, effort.name.to_lowercase())
                    };
                    let with = Option::map_or(effort, model.name.clone(), thinks);
                    MenuItem::new(Does::Take(speed), word)
                        .icon(glyph)
                        .hint(with)
                        .detail(about.to_owned())
                        .checked(lit)
                };
                let small = "Answers and small changes";
                let hard = "Big or tricky work. Takes longer";
                let (least, most) = (least(fast), most(deep));
                let fast = item(
                    Speed::Fast,
                    "Fast",
                    Icon::Bolt,
                    small,
                    fast,
                    least,
                    !is_deep,
                );
                let deep = item(Speed::Deep, "Deep", Icon::Stack, hard, deep, most, is_deep);
                menu = menu.item(fast).item(deep);
            }
            Speeds::Models { all, usual } => {
                let (now, effort) = match &chosen {
                    Some(Speed::Model { id, effort }) if all.iter().any(|one| one.id == *id) => {
                        (id, effort.as_deref())
                    }
                    _ => (&usual.id, None),
                };
                for model in all {
                    let is_lit = model.id == *now;
                    let take = Speed::Model {
                        id: model.id.clone(),
                        effort: effort.filter(|_| is_lit).map(str::to_owned),
                    };
                    let mut item =
                        MenuItem::new(Does::Take(take), model.name.clone()).checked(is_lit);
                    let at = effort_at(model, effort.filter(|_| is_lit));
                    if let Some(at) = at {
                        item = item.hint(format!("Thinks: {}", model.efforts[at].name));
                    }
                    menu = menu.item(item);
                }
                let lit = all.iter().find(|one| one.id == *now).unwrap_or(usual);
                if let Some(how_hard) = how_hard(lit, effort) {
                    menu = menu.separator().slider(how_hard);
                }
                if all.len() > 1 {
                    let says = "Choose which one is Fast and which is Deep at your computer: \
                                yapp-agent picks";
                    menu = menu.separator().note(says, self.theme.colors.muted);
                }
            }
        }
        self.ai_field.speeds.render_along(
            Edge::LeftAbove,
            menu,
            |this: &mut Self| &mut this.ai_field.speeds,
            |this, event, window, cx| {
                cx.notify();
                let (speed, stays) = match event {
                    MenuEvent::Chose(Does::Take(speed)) => (Some(speed), false),
                    MenuEvent::Chose(Does::Think(speed)) => (Some(speed), true),
                    _ => (None, false),
                };
                if !stays {
                    this.ai_field.speeds.close(window, cx);
                }
                if let Some(speed) = speed {
                    this.choose(|chosen| chosen.speed = Some(speed), cx);
                }
            },
            &self.theme,
            cx,
        )
    }

    /// As a press on the button does.
    #[cfg(feature = "drawing-bench")]
    pub(crate) fn open_speeds_menu(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        let click = gpui::ClickEvent::default();
        self.ai_field.speeds.button_clicked((), &click, window, cx);
        cx.notify();
    }
}

/// How hard `model` thinks, from the least to the most that its owner allows.
fn how_hard(model: &AgentModelDto, chosen: Option<&str>) -> Option<MenuSlider<Does>> {
    if model.efforts.len() < 2 {
        return None;
    }
    let at = effort_at(model, chosen)?;
    let step = |at: usize| u8::try_from(at).unwrap_or(u8::MAX);
    let scale = Scale {
        least: 0,
        most: step(model.efforts.len() - 1),
        step: 1,
        usual: step(effort_at(model, None)?),
    };
    let (id, efforts) = (model.id.clone(), model.efforts.clone());
    let thinks = move |at: u8| {
        Does::Think(Speed::Model {
            id: id.clone(),
            effort: efforts.get(usize::from(at)).map(|one| one.id.clone()),
        })
    };
    let slider = MenuSlider::new("How hard it thinks", Icon::HowHard, scale, step(at), thinks);
    Some(slider.said(model.efforts[at].name.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_field::made_up::{self, model};

    fn sends(
        agent: &AgentDto,
        chosen: Option<Speed>,
    ) -> Option<(String, Option<String>, Option<String>)> {
        let pick = pick(&Speeds::of(agent), chosen.as_ref())?;
        Some((pick.word, pick.model, pick.effort))
    }

    fn lit(
        word: &str,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Option<(String, Option<String>, Option<String>)> {
        Some((word.into(), model.map(Into::into), effort.map(Into::into)))
    }

    fn named(id: &str, effort: Option<&str>) -> Option<Speed> {
        Some(Speed::Model {
            id: id.into(),
            effort: effort.map(Into::into),
        })
    }

    #[test]
    fn fast_thinks_least_and_deep_most() {
        let mut atlas = made_up::agent("Atlas", UserId::new(), true);
        atlas.models = vec![
            model("small", "Small", &["low", "high"]),
            model("large", "Large", &["low", "medium", "max"]),
            model("other", "Other", &[]),
        ];
        atlas.usual_model = Some("small".into());
        (atlas.quick_model, atlas.deep_model) = (Some("small".into()), Some("large".into()));
        let fast = lit("Fast", Some("small"), Some("low"));
        let deep = lit("Deep", Some("large"), Some("max"));
        assert_eq!(sends(&atlas, None), fast);
        assert_eq!(sends(&atlas, Some(Speed::Fast)), fast);
        assert_eq!(sends(&atlas, Some(Speed::Deep)), deep);
        assert_eq!(sends(&atlas, named("large", None)), deep);
        atlas.usual_model = Some("large".into());
        assert_eq!(sends(&atlas, None), deep, "as it is without a choice");
    }

    /// Nothing says Fast or Deep before the owner has, and what's gone is the usual one again.
    #[test]
    fn without_the_picks_its_the_models() {
        let mut atlas = made_up::agent("Atlas", UserId::new(), true);
        assert_eq!(sends(&atlas, Some(Speed::Fast)), None, "nothing to choose");
        atlas.models = vec![model("small", "Small", &[])];
        atlas.usual_model = Some("small".into());
        assert_eq!(sends(&atlas, None), None, "one that thinks one way");
        atlas.models.push(model("large", "Large", &["low", "max"]));
        for gone in [None, Some(Speed::Deep), named("old", Some("max"))] {
            assert_eq!(sends(&atlas, gone), lit("Small", None, None));
        }
        let large = |effort| lit("Large", Some("large"), effort);
        assert_eq!(
            sends(&atlas, named("large", Some("max"))),
            large(Some("max"))
        );
        assert_eq!(sends(&atlas, named("large", Some("gone"))), large(None));
    }
}
