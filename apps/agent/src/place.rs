//! `yapp-agent pages-in atlas <page>`: the page in Docs that each of its jobs gets one inside of.
//! Its owner chooses it at the computer, after a look at who sees it. Nothing said in YAPP changes
//! it, and neither does the AI.
//!
//! **Who sees it is asked again each time before something is written there** ([`Who::fit`]). If those
//! are others than at the yes, nothing more is, until their owner said yes to that. Where it was yes to
//! everybody in the community, whoever joins is one of them. And what's asked where not everybody can
//! read goes into none, unless they chose that too.

use std::io::{BufRead, Write};
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use tokio::time::timeout;
use yapp_bot::Client;
use yapp_bot::types::{AGENTS_PAGES, AGENTS_READERS, AgentDocDto, AgentReadersDto};
use yapp_domain::{ChannelId, DocId};

use crate::bridge::May;
use crate::config::{Ai, Config, PagesIn};
use crate::empty::Empty;
use crate::folder::Around;
use crate::job::shown::{quoted, titled};
use crate::job_page::Not;
use crate::keep::Keep;
use crate::own::Own;
use crate::pages::{Left, answer};
use crate::setup::Talk;
use crate::tool;
use crate::yapp::AT_THE_START;

/// Who sees the page that jobs have theirs in, and who reads the channel that the agent works in.
/// Whoever sees a page in there sees that one too: nobody else can be let into what's inside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Who {
    page: AgentReadersDto,
    channel: AgentReadersDto,
}

/// Ask the server who that is now. It counts each time it's `asked`.
pub(crate) async fn who(
    client: &Client,
    place: DocId,
    channel: ChannelId,
    asked: impl Fn(),
) -> Result<Who, Left> {
    let of_channel = || {
        asked();
        client.channel_readers(channel)
    };
    Ok(Who {
        page: of_page(client, place, &asked).await?,
        channel: answer(|| true, of_channel).await?,
    })
}

/// Who sees `page` now.
pub(crate) async fn of_page(
    client: &Client,
    page: DocId,
    asked: &impl Fn(),
) -> Result<AgentReadersDto, Left> {
    let ask = || {
        asked();
        client.doc_readers(page)
    };
    answer(|| true, ask).await
}

/// The pages that `page` is in, from the inside out, as they are now.
pub(crate) async fn above(
    client: &Client,
    page: DocId,
    asked: impl Fn(),
) -> Result<Vec<DocId>, Left> {
    Ok(of_page(client, page, &asked).await?.above)
}

impl Who {
    /// Whether something of a job may go into the place, or into what's inside. `place` is as its owner
    /// chose it.
    pub fn fit(&self, place: &PagesIn) -> Result<(), Not> {
        if !self.channel.everyone && !place.from_closed {
            return Err(Not::ForSomeOnly);
        }
        let told = Told {
            everyone: place.everyone,
            digest: place.readers.clone(),
        };
        match told.fits(&self.page) {
            true => Ok(()),
            false => Err(Not::OthersSeeIt),
        }
    }

    fn see_the_page(&self) -> String {
        who_they_are(&self.page)
    }
}

/// Who saw a page when its owner said yes to something that goes in there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Told {
    everyone: bool,
    digest: String,
}

impl Told {
    pub fn of(readers: &AgentReadersDto) -> Told {
        Told {
            everyone: readers.everyone,
            digest: readers.digest.clone(),
        }
    }

    /// Whether those who see it `now` are no others. If it was everybody, whoever joins is one of them.
    pub fn fits(&self, now: &AgentReadersDto) -> bool {
        self.everyone || !now.everyone && now.digest == self.digest
    }
}

pub(crate) fn who_they_are(readers: &AgentReadersDto) -> String {
    let people = match readers.people {
        1 => "1 person".to_owned(),
        more => format!("{more} people"),
    };
    match readers.everyone {
        true => format!("everybody in the community, {people} now and whoever joins"),
        false => format!("{people}, as that page or what it's in is for some only"),
    }
}

/// The page in `said`: its link, or its id alone.
fn page_in(said: &str) -> Result<DocId> {
    let last = said.trim().trim_end_matches('/').rsplit('/').next();
    let id = last.and_then(|id| id.parse().ok());
    id.context("That isn't a page's id. yapp-cli agent let-in says it.")
}

/// The one of `pages`, those the agent was let into, that jobs may get theirs in.
fn place(pages: Vec<AgentDocDto>, id: DocId) -> Result<AgentDocDto> {
    let Some(page) = pages.into_iter().find(|page| page.id == id) else {
        bail!(
            "The agent wasn't let into that page. Do that first: yapp-cli agent let-in … --write"
        );
    };
    if !page.may_change {
        bail!("The agent may only read that page. Let it in with --write: yapp-cli agent let-in");
    }
    Ok(page)
}

/// What the owner of @`agent` says yes to.
fn told(agent: &str, page: &str, who: &Who, from_closed: bool) -> String {
    let closed = match (who.channel.everyone, from_closed) {
        (true, false) => {
            "What you ask in a channel or a chat that isn't for everybody makes no page.\n"
        }
        (false, false) => {
            "The channel it works in isn't for everybody, so its jobs make no page as it is: the \
             results stand in the channel. To have pages all the same, add --from-closed.\n"
        }
        (_, true) => {
            "That goes for channels and chats too that aren't for everybody: people who can't read \
             them can then read here what you asked there, and what came of it.\n"
        }
    };
    let again = match who.page.everyone {
        true => "",
        false => " If it's others one day, it asks you again.",
    };
    format!(
        "Each longer job of @{agent} gets a page inside this one:\n\n{}\n\n\
         Who sees it: {}.{again}\n\
         They see what you asked for, word for word, and what the agent makes of it.\n\
         {closed}\
         The channel sees what each of these pages is called.",
        titled(page),
        who.see_the_page()
    )
}

/// Choose the page `said` for the jobs of the agent called `name`, after a typed yes.
pub async fn choose(
    agents: &Path,
    name: &str,
    said: &str,
    from_closed: bool,
    talk: &mut Talk<impl BufRead, impl Write>,
) -> Result<()> {
    let own = Own::find(agents, name)?;
    own.check_private()?;
    // Not under a console that's open: it goes by what was there at its start.
    let _held = own.hold()?;
    let config = Config::read(&own)?;
    let client = Client::new(config.server.as_str(), Keep::token_of(&own, &config)?)?;
    let me = client.me().await?;
    let knows = |feature| me.features.iter().any(|f| f == feature);
    if !knows(AGENTS_PAGES) || !knows(AGENTS_READERS) {
        bail!(
            "This YAPP server is too old: agents can't make pages there yet, or it doesn't say who \
             sees them."
        );
    }
    let page = place(client.docs().await?, page_in(said)?)?;
    let who = who(&client, page.id, config.channel, || ()).await;
    let who = who.map_err(|left| match left {
        Left::Refused { why, .. } => why.into(),
        _ => anyhow::anyhow!("YAPP doesn't say who sees that page. Try again in a while."),
    })?;
    talk.say(&told(&me.user.username, &page.title, &who, from_closed))?;
    if talk.ask("Type yes to choose it:")?.to_lowercase() != "yes" {
        bail!("Nothing was changed.");
    }
    let pages_in = Some(PagesIn {
        page: page.id,
        everyone: who.page.everyone,
        readers: who.page.digest,
        from_closed,
    });
    let config = Config { pages_in, ..config };
    config.keep(&own)?;
    talk.say("Done. It counts from the agent's next start.")?;
    if let Some(ai) = &config.ai
        && only_reads(agents, ai).await
    {
        talk.say(ONLY_READS)?;
    }
    Ok(())
}

const ONLY_READS: &str = "This agent only reads for now, as each start of it says, and why. As long as that's \
    so, its jobs make no page.";

/// Whether the agent with this `ai`, which yapp-agent starts itself, may only look now. If that can't
/// be found out, its next start says it.
async fn only_reads(agents: &Path, ai: &Ai) -> bool {
    let looks = async {
        let (around, empty) = (
            Around::with(agents, ai.settings.clone())?,
            Empty::new(agents)?,
        );
        let version = tool::version(tool::by_id(&ai.tool)?, &ai.program, &empty).await?;
        anyhow::Ok(May::today(ai.level(), &around, version).0)
    };
    looks.await.is_ok_and(|may| may == May::LookOnly)
}

/// The jobs of the agent called `name` get no page any more. What's said then.
pub fn nowhere(agents: &Path, name: &str) -> Result<&'static str> {
    let own = Own::find(agents, name)?;
    let _held = own.hold()?;
    let config = Config::read(&own)?;
    Config {
        pages_in: None,
        ..config
    }
    .keep(&own)?;
    Ok("Done. Its jobs make no page. Those that are there stay.")
}

/// For whoever starts the agent: where the pages of its jobs go, if they go anywhere, and who sees
/// them. One that `only_reads` makes none yet.
pub async fn word_at_the_start(own: &Own, only_reads: bool) -> Option<String> {
    let config = Config::read(own).ok()?;
    let place = config.pages_in.as_ref()?;
    let client = Client::new(config.server.as_str(), Keep::token_of(own, &config).ok()?);
    let client = client.ok()?;
    let looks = async {
        let page = client.docs().await.ok()?;
        let page = page.into_iter().find(|page| page.id == place.page)?;
        let who = who(&client, place.page, config.channel, || ()).await.ok()?;
        Some((page, who))
    };
    let Ok(Some((page, who))) = timeout(AT_THE_START, looks).await else {
        return Some(format!(
            "Pages of jobs: YAPP doesn't say now who sees the page you chose for them, {}. Without \
             that none is made.",
            place.page
        ));
    };
    let agent = own.path().file_name().unwrap_or_default().display();
    Some(match who.fit(place) {
        Ok(()) => format!(
            "{} inside {}. Who sees them: {}.",
            match only_reads {
                true => "Once it may do more than read, pages of jobs go",
                false => "Pages of jobs go",
            },
            quoted(&page.title),
            who.see_the_page()
        ),
        Err(Not::ForSomeOnly) => "Pages of jobs: none, as not everybody can read the channel it \
            works in. The results stand there."
            .to_owned(),
        Err(_) => format!(
            "Pages of jobs: none for now. Other people can see {} than when you chose it: {}. If \
             that's right, end this one and choose it again: yapp-agent pages-in {agent} {}",
            quoted(&page.title),
            who.see_the_page(),
            page.id
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn readers(people: u32, everyone: bool, digest: &str) -> AgentReadersDto {
        AgentReadersDto {
            people,
            everyone,
            digest: digest.to_owned(),
            above: Vec::new(),
        }
    }

    /// Those of the yes, or everybody if that was the yes, and only from where everybody reads.
    #[test]
    fn a_page_is_only_for_those_its_owner_said_yes_to() {
        let place = |everyone, from_closed| PagesIn {
            page: DocId::new(),
            everyone,
            readers: "these".to_owned(),
            from_closed,
        };
        let (to_all, to_some) = (place(true, false), place(false, false));
        let all = || readers(9, true, "all");
        let these = || readers(2, false, "these");
        // As many as at the yes.
        let others = || readers(2, false, "others");
        for (page, channel, place, fits) in [
            (all(), all(), &to_all, Ok(())),
            (readers(10, true, "one more"), all(), &to_all, Ok(())),
            (others(), all(), &to_all, Ok(())),
            (these(), all(), &to_some, Ok(())),
            (others(), all(), &to_some, Err(Not::OthersSeeIt)),
            (all(), all(), &to_some, Err(Not::OthersSeeIt)),
            (
                readers(2, true, "these"),
                all(),
                &to_some,
                Err(Not::OthersSeeIt),
            ),
            (all(), these(), &to_all, Err(Not::ForSomeOnly)),
            (all(), these(), &place(true, true), Ok(())),
            (
                others(),
                these(),
                &place(false, true),
                Err(Not::OthersSeeIt),
            ),
        ] {
            let who = Who { page, channel };
            assert_eq!(who.fit(place), fits, "{who:?} {place:?}");
        }
    }

    #[test]
    fn whoever_chooses_reads_who_will_see_it() {
        let who = |page: &AgentReadersDto, channel: &AgentReadersDto| Who {
            page: page.clone(),
            channel: channel.clone(),
        };
        let (open, closed) = (readers(12, true, "a"), readers(2, false, "b"));
        let said = told("atlas-bot", "Jobs", &who(&open, &open), false);
        assert!(
            said.contains("everybody in the community, 12 people now"),
            "{said}"
        );
        let said = told(
            "atlas-bot",
            "Jobs",
            &who(&readers(1, false, "c"), &open),
            false,
        );
        assert!(
            said.contains("1 person, as") && said.contains("others one day"),
            "{said}"
        );
        let said = told("atlas-bot", "Jobs", &who(&open, &closed), false);
        assert!(said.contains("make no page as it is"), "{said}");
        let said = told("atlas-bot", "Jobs", &who(&open, &closed), true);
        assert!(
            said.contains("people who can't read them can then read"),
            "{said}"
        );
    }

    #[test]
    fn only_a_page_that_it_may_change_is_chosen() {
        let (id, other) = (DocId::new(), DocId::new());
        let pages = |may: bool| {
            let page = json!({ "id": id, "title": "Jobs", "may_change": may,
                "changed_at": "2026-12-31T00:00:00Z" });
            vec![serde_json::from_value::<AgentDocDto>(page).unwrap()]
        };
        assert_eq!(place(pages(true), id).unwrap().id, id);
        for (pages, id, why) in [
            (pages(false), id, "only read"),
            (pages(true), other, "wasn't let into"),
        ] {
            let said = place(pages, id).unwrap_err().to_string();
            assert!(said.contains(why), "{said}");
        }
        assert_eq!(page_in(&format!("yapp://doc/a.example/{id}/")).unwrap(), id);
        page_in("Jobs").unwrap_err();
    }
}
