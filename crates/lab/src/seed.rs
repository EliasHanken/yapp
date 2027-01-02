//! Lives the story again: the owner makes the community, everyone signs up with an
//! invite, and each says their lines in the order they were said, through the public API.
//!
//! **What the API can't do, and what does it instead:** the very first account needs the
//! operator's `yapp-server admin create-user` (scripts/lab.sh), and nothing may say that it
//! was written two weeks ago ([`crate::backdate`]).

use std::collections::{HashMap, HashSet};

use anyhow::{Context as _, Result, anyhow, ensure};
use reqwest::Method;
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};
use yapp_domain::{
    ChannelId, ChannelKind, ClientMessageId, LookPictureId, MessageId, PollChoice, Presence,
    RemindBefore, Role, RoleId, SectionId, Seq, WorkspaceId,
};
use yapp_protocol::channel_events::{
    EventInput, EventTimeDto, GoingRequest, InterestRequest, NewEvent,
};
use yapp_protocol::forum::CreatePostRequest;
use yapp_protocol::http::{
    CreateChannelRequest, CreateChannelResponse, CreateInviteRequest, CreateInviteResponse,
    CreateWorkspaceRequest, CreateWorkspaceResponse, FollowedThreadsResponse, ListMembersResponse,
    ListWorkspacesResponse, MarkReadRequest, MessageDto, PostMessageRequest, RegisterRequest,
    SetPresenceRequest, SetRoleRequest, SetTopicRequest, UpdateProfileRequest, WorkspaceDto,
};
use yapp_protocol::inbox::{InboxResponse, SetInboxDoneRequest};
use yapp_protocol::keys::Proof;
use yapp_protocol::look::{
    BannerDto, IconDto, LookDto, LookPageDto, LookPictureDto, SetLookRequest,
};
use yapp_protocol::polls::NewPoll;
use yapp_protocol::roles::{CreateRoleRequest, RoleDto};
use yapp_protocol::sections::{PlaceChannelRequest, SectionDto, SectionNameRequest};
use yapp_protocol::soundboard::SetSoundboardRequest;
use yapp_protocol::welcome::SetWelcomeRequest;

use crate::api::{Api, Session};
use crate::backdate::{self, Said};
use crate::story::{
    Banner, Channel, Event, Look, Message, Now, Person, Picture, Reply, Sign, Story,
};

/// How far back everyone has read: what came after is new when the app opens.
const UNREAD: Duration = Duration::HOUR;
/// The clocks the event is written for.
const EVENT_ZONE: &str = "Europe/London";

/// What a server asks `name` for before it makes a token ([`yapp_protocol::keys`]).
pub fn proof(name: &str) -> Proof {
    Proof {
        password: password(name),
        code: None,
    }
}

/// `password-<name>-dev`, as the demo accounts have.
pub fn password(name: &str) -> String {
    format!("password-{name}-dev")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// So many messages were said, replies included.
    Seeded(usize),
    AlreadyThere,
}

/// Seed `story` on `server`, whose database is `db`. The owner's account must be there
/// and an instance admin, and nobody else's of this story.
pub async fn seed(server: &str, db: &PgPool, story: &Story, now: Now) -> Result<Outcome> {
    let api = Api::new(server)?;
    let owner = story.owner();
    let owner = api.login(&owner.name, &password(&owner.name)).await?;
    let places = workspaces(&owner).await?;
    if places.iter().any(|w| w.name == story.community.name) {
        return Ok(Outcome::AlreadyThere);
    }
    let began = backdate::clock(db).await?;
    let mut town = Town::make(api, owner, places.is_empty(), story, now).await?;
    town.live().await?;
    town.catch_up().await?;
    backdate::place(db, began, &town.said).await?;
    Ok(Outcome::Seeded(town.said.len()))
}

/// Add `rooms`, channels that `story` got later, to its community on `server`: with their
/// people, sections and messages, and without a sound. All that's there stays as it is. So a
/// room is left out if there's a channel by its name, as is what somebody says who isn't in
/// the place any more. Returns the rooms that were made.
pub async fn add_rooms(
    server: &str,
    db: &PgPool,
    story: &Story,
    now: Now,
    rooms: &[String],
) -> Result<Vec<String>> {
    let api = Api::new(server)?;
    let owner = story.owner();
    let owner = api.login(&owner.name, &password(&owner.name)).await?;
    let place = community(&owner, story).await?;
    let place = place.with_context(|| format!("{} isn't there", story.community.name))?;
    for room in rooms {
        ensure!(story.channel(room).is_some(), "the story has no #{room}");
    }
    let taken = |name: &str| place.channels.iter().any(|c| c.name == name);
    let new: Vec<&str> = (rooms.iter().map(String::as_str))
        .filter(|room| !taken(room))
        .collect();
    if new.is_empty() {
        return Ok(Vec::new());
    }

    let (mut people, newcomers) = who_is_there(&api, &owner, &place, story).await?;
    let here = story.people.iter().map(|p| p.name.as_str());
    let here: Vec<&str> = here
        .filter(|name| people.contains_key(*name) || newcomers.contains(name))
        .collect();
    let part = story.clone().only_in(&new, &here);
    let mut town = Town {
        story: &part,
        first: false,
        silent: true,
        now,
        workspace: place.id.to_string(),
        people: (part.people.iter())
            .filter_map(|p| Some((p.name.as_str(), people.remove(p.name.as_str())?)))
            .collect(),
        channels: HashMap::new(),
        named: HashMap::new(),
        said: Vec::new(),
        read: HashMap::new(),
    };
    let newcomers = part
        .people
        .iter()
        .filter(|p| newcomers.contains(&p.name.as_str()));
    town.sign_up(&api, place.id, newcomers).await?;
    town.make_channels(&place).await?;
    town.live().await?;
    town.catch_up().await?;
    backdate::messages(db, &town.said).await?;
    Ok(new.into_iter().map(str::to_owned).collect())
}

/// Of the people of `story`: who is in `place`, signed in, and who has no account yet. Nobody
/// asks somebody back who left, or guesses a password they changed.
async fn who_is_there<'a>(
    api: &Api,
    owner: &Session,
    place: &WorkspaceDto,
    story: &'a Story,
) -> Result<(HashMap<&'a str, Session>, Vec<&'a str>)> {
    let path = ["v1", "workspaces", &place.id.to_string(), "members"];
    let members: ListMembersResponse = owner.get(&path).await?;
    let (mut there, mut newcomers) = (HashMap::new(), Vec::new());
    for name in story.people.iter().map(|p| p.name.as_str()) {
        let member = members.members.iter().any(|m| m.user.username == name);
        match (member, api.login(name, &password(name)).await) {
            (true, Ok(session)) => drop(there.insert(name, session)),
            (false, Err(_)) => newcomers.push(name),
            (true, Err(_)) | (false, Ok(_)) => {}
        }
    }
    Ok((there, newcomers))
}

/// The story's community, if `session`'s person is in it.
pub async fn community(session: &Session, story: &Story) -> Result<Option<WorkspaceDto>> {
    let mut all = workspaces(session).await?.into_iter();
    Ok(all.find(|w| w.name == story.community.name))
}

async fn workspaces(session: &Session) -> Result<Vec<WorkspaceDto>> {
    let all: ListWorkspacesResponse = session.get(&["v1", "workspaces"]).await?;
    Ok(all.workspaces)
}

/// The community while it's made.
struct Town<'a> {
    story: &'a Story,
    /// It's the owner's first place. In a later one they have a name already, maybe one they
    /// chose themselves.
    first: bool,
    /// Somebody may have it open: nobody is told of what's said.
    silent: bool,
    now: Now,
    workspace: String,
    people: HashMap<&'a str, Session>,
    channels: HashMap<&'a str, ChannelId>,
    /// The messages a later one answers.
    named: HashMap<&'a str, MessageId>,
    said: Vec<Said>,
    /// The newest message of each channel that everyone has read.
    read: HashMap<&'a str, Seq>,
}

/// Something someone says in a channel, not in a thread.
enum Line<'a> {
    Message(&'a Message),
    Event(&'a Event),
    /// In the thread under the message with this place in the story.
    Reply(usize, &'a Message, &'a Reply),
}

impl<'a> Town<'a> {
    /// The place itself: people, roles, channels, sections.
    async fn make(
        api: Api,
        owner: Session,
        first: bool,
        story: &'a Story,
        now: Now,
    ) -> Result<Town<'a>> {
        let req = CreateWorkspaceRequest {
            name: story.community.name.clone(),
            template: None,
            look: Some(look(&story.community.look)),
        };
        let made: CreateWorkspaceResponse = owner.post(&["v1", "workspaces"], &req).await?;
        let workspace = made.workspace;
        let mut town = Town {
            story,
            first,
            silent: false,
            now,
            workspace: workspace.id.to_string(),
            people: HashMap::from([(story.owner().name.as_str(), owner)]),
            channels: HashMap::new(),
            named: HashMap::new(),
            said: Vec::new(),
            read: HashMap::new(),
        };
        let others = story.people.iter().filter(|p| p.role != Role::Owner);
        town.introduce(story.owner()).await?;
        town.sign_up(&api, workspace.id, others).await?;
        town.give_roles().await?;
        town.make_channels(&workspace).await?;
        town.send_pictures().await?;
        town.write_welcome().await?;
        town.add_sounds().await?;
        Ok(town)
    }

    /// The pictures of its look, if it has any: they're sent to a place that's there.
    async fn send_pictures(&self) -> Result<()> {
        let theirs = &self.story.community.look;
        let mut new = look(theirs);
        if let Sign::Picture(file) = theirs.sign {
            let picture = self.send_picture("icon-picture", file).await?;
            new.icon = IconDto::Picture { picture };
        }
        if let Banner::Picture(file) = theirs.banner {
            let picture = self.send_picture("banner-picture", file).await?;
            new.banner = BannerDto::Picture { picture };
        }
        if new.pictures().next().is_none() {
            return Ok(());
        }
        let path = ["v1", "workspaces", &self.workspace, "look"];
        let now: LookPageDto = self.owner().get(&path).await?;
        let req = SetLookRequest {
            look: new,
            version: now.version,
        };
        self.owner().put(&path, &req).await
    }

    async fn send_picture(&self, to: &str, file: Picture) -> Result<LookPictureId> {
        let path = ["v1", "workspaces", &self.workspace, "look", to];
        let sent = self.owner().upload(&path, &[], file.0).await;
        let sent = sent.with_context(|| format!("sending the {to}"))?;
        Ok(sent.json::<LookPictureDto>().await?.id)
    }

    async fn write_welcome(&self) -> Result<()> {
        let welcome = &self.story.community.welcome;
        let to_do = welcome.suggested.iter();
        let to_do = to_do.map(|s| (self.channels[s.channel.as_str()], s.to_do.clone()));
        let req = SetWelcomeRequest {
            description: welcome.description.clone(),
            rules: String::new(),
            suggested: to_do.clone().map(|(channel, _)| channel).collect(),
            to_do: Some(to_do.collect()),
        };
        let path = ["v1", "workspaces", &self.workspace, "welcome"];
        self.owner().put(&path, &req).await
    }

    async fn add_sounds(&self) -> Result<()> {
        let path = ["v1", "workspaces", &self.workspace, "sounds"];
        for sound in &self.story.sounds {
            let label = [("name", &sound.name), ("emoji", &sound.emoji)];
            (self.owner().upload(&path, &label, sound.bytes()?).await)
                .with_context(|| format!("adding the sound {}", sound.name))?;
        }
        // Off until whoever runs a place wants it.
        let path = ["v1", "workspaces", &self.workspace, "soundboard"];
        let on = SetSoundboardRequest { enabled: true };
        self.owner().put(&path, &on).await
    }

    fn owner(&self) -> &Session {
        self.person(&self.story.owner().name)
    }

    /// Checked: the story names only its own people.
    fn person(&self, name: &str) -> &Session {
        &self.people[name]
    }

    /// `people` get an account, come in with an invite, and say who they are.
    async fn sign_up(
        &mut self,
        api: &Api,
        workspace: WorkspaceId,
        people: impl Iterator<Item = &'a Person>,
    ) -> Result<()> {
        let people: Vec<&Person> = people.collect();
        if people.is_empty() {
            return Ok(());
        }
        let req = CreateInviteRequest {
            workspace_id: Some(workspace),
            max_uses: Some(u32::try_from(people.len())?),
            expires_in_hours: Some(1),
        };
        let invite: CreateInviteResponse = self.owner().post(&["v1", "invites"], &req).await?;
        for person in people {
            let req = RegisterRequest {
                invite: invite.code.clone(),
                username: person.name.clone(),
                display_name: person.shown.clone(),
                password: password(&person.name),
            };
            let session = api.register(&req).await?;
            self.people.insert(&person.name, session);
            self.introduce(person).await?;
        }
        Ok(())
    }

    /// Fill in someone's profile.
    async fn introduce(&self, person: &Person) -> Result<()> {
        let new = self.first || person.role != Role::Owner;
        let req = UpdateProfileRequest {
            display_name: new.then(|| person.shown.clone()),
            bio: person.bio.clone(),
            status_text: person.status.clone().map(Some),
            colour: person.colour.map(Some),
            ..UpdateProfileRequest::default()
        };
        let path = ["v1", "account", "profile"];
        let me = self.person(&person.name);
        me.send(Method::PATCH, &path, Some(&req)).await?;
        if person.presence == Presence::Online {
            return Ok(());
        }
        let req = SetPresenceRequest {
            presence: person.presence,
        };
        me.put(&["v1", "account", "presence"], &req).await
    }

    async fn give_roles(&self) -> Result<()> {
        let owner = self.owner();
        let mut own: HashMap<&str, RoleId> = HashMap::new();
        for role in &self.story.roles {
            let req = CreateRoleRequest {
                name: role.name.clone(),
                icon: role.icon,
                colour: Some(role.colour),
                mentionable: true,
                switches: role.switches.clone(),
            };
            let path = ["v1", "workspaces", &self.workspace, "roles"];
            let made: RoleDto = owner.post(&path, &req).await?;
            own.insert(&role.name, made.id);
        }
        for person in &self.story.people {
            let id = self.person(&person.name).user.to_string();
            let member = ["v1", "workspaces", &self.workspace, "members", &id];
            if !matches!(person.role, Role::Owner | Role::Member) {
                let req = SetRoleRequest { role: person.role };
                owner.put(&[&member[..], &["role"]].concat(), &req).await?;
            }
            for role in &person.roles {
                let role = own[role.as_str()].to_string();
                owner
                    .set(&[&member[..], &["roles", &role]].concat())
                    .await?;
            }
        }
        Ok(())
    }

    async fn make_channels(&mut self, workspace: &WorkspaceDto) -> Result<()> {
        for channel in &self.story.channels {
            // The workspace came with one.
            let there = workspace.channels.iter().find(|c| c.name == channel.name);
            let id = match there {
                Some(there) => there.id,
                None => self.make_channel(channel).await?,
            };
            if let Some(topic) = &channel.topic {
                let req = SetTopicRequest {
                    topic: topic.clone(),
                };
                let path = ["v1", "channels", &id.to_string(), "topic"];
                self.owner_of(channel).put(&path, &req).await?;
            }
            self.channels.insert(&channel.name, id);
        }
        for section in &self.story.sections {
            let mut there = workspace.sections.iter();
            let id = match there.find(|s| s.name == section.name) {
                Some(there) => there.id,
                None => self.make_section(&section.name).await?,
            };
            for name in &section.channels {
                self.place(name, id).await?;
            }
        }
        Ok(())
    }

    async fn make_section(&self, name: &str) -> Result<SectionId> {
        let req = SectionNameRequest {
            name: name.to_owned(),
        };
        let path = ["v1", "workspaces", &self.workspace, "sections"];
        let made: SectionDto = self.owner().post(&path, &req).await?;
        Ok(made.id)
    }

    /// Who runs `channel`: the owner can't see into a private one they aren't in.
    fn owner_of(&self, channel: &Channel) -> &Session {
        let owner = &self.story.owner().name;
        match &channel.only {
            Some(only) if !only.contains(owner) => self.person(&only[0]),
            _ => self.owner(),
        }
    }

    async fn make_channel(&self, channel: &Channel) -> Result<ChannelId> {
        let kind = match channel.only {
            Some(_) => ChannelKind::Private,
            None => ChannelKind::Public,
        };
        let req = CreateChannelRequest {
            name: channel.name.clone(),
            kind,
            medium: channel.medium,
        };
        let path = ["v1", "workspaces", &self.workspace, "channels"];
        let maker = self.owner_of(channel);
        let made: CreateChannelResponse = maker.post(&path, &req).await?;
        let id = made.channel.id;
        for name in channel.only.iter().flatten() {
            let user = self.person(name).user;
            if user != maker.user {
                let (id, user) = (id.to_string(), user.to_string());
                let path = ["v1", "channels", &id, "members", &user];
                maker.set(&path).await?;
            }
        }
        Ok(id)
    }

    async fn place(&self, name: &str, section: SectionId) -> Result<()> {
        let channel = (self.story.channel(name)).with_context(|| format!("no #{name}"))?;
        let id = self.channels[name].to_string();
        let req = PlaceChannelRequest {
            section: Some(section),
            before: None,
        };
        let path = ["v1", "channels", &id, "place"];
        self.owner_of(channel).put(&path, &req).await
    }

    /// Two weeks, in the order they happened.
    async fn live(&mut self) -> Result<()> {
        let story = self.story;
        let mut lines: Vec<(OffsetDateTime, Line<'a>)> = Vec::new();
        if let Some(event) = &story.event {
            lines.push((self.now.moment(event.at), Line::Event(event)));
        }
        for (place, m) in story.messages.iter().enumerate() {
            lines.push((self.now.moment(m.at), Line::Message(m)));
            for reply in &m.thread {
                lines.push((self.now.moment(reply.at), Line::Reply(place, m, reply)));
            }
        }
        // Stable: what was said in the same minute stays in the story's order.
        lines.sort_by_key(|(at, _)| *at);
        let mut roots: HashMap<usize, MessageId> = HashMap::new();
        for (at, line) in lines {
            let sent = match line {
                Line::Message(m) => {
                    let sent = self.say(m).await?;
                    let place = story
                        .messages
                        .iter()
                        .position(|other| std::ptr::eq(other, m));
                    roots.extend(place.map(|place| (place, sent.id)));
                    sent
                }
                Line::Event(e) => self.hold(e).await?,
                Line::Reply(place, m, reply) => {
                    let root = roots[&place];
                    self.reply(m, root, reply).await?
                }
            };
            let id = sent.id;
            self.said.push(Said { id, at });
            let channel = match line {
                Line::Message(m) => m.channel.as_str(),
                Line::Event(e) => e.channel.as_str(),
                Line::Reply(..) => continue,
            };
            if let Some(seq) = sent.seq
                && at < self.now.0 - UNREAD
            {
                self.read.insert(channel, seq);
            }
        }
        Ok(())
    }

    async fn say(&mut self, m: &'a Message) -> Result<MessageDto> {
        let channel = self.channels[m.channel.as_str()].to_string();
        let by = self.person(&m.by);
        let sent: MessageDto = match &m.title {
            Some(title) => {
                let req = CreatePostRequest {
                    client_message_id: ClientMessageId::new(),
                    title: title.clone(),
                    body: m.text.clone(),
                    attachment_ids: Vec::new(),
                    reply_to: None,
                    gif: None,
                };
                by.post(&["v1", "channels", &channel, "posts"], &req).await
            }
            None => {
                let req = PostMessageRequest {
                    reply_to: m.re.as_deref().map(|re| self.named[re]),
                    poll: m.poll.as_ref().map(|poll| NewPoll {
                        question: poll.question.clone(),
                        options: poll.options.clone(),
                        choice: PollChoice::default(),
                        ends_in_secs: None,
                    }),
                    silent: self.silent,
                    ..words(&m.text)
                };
                by.post(&["v1", "channels", &channel, "messages"], &req)
                    .await
            }
        }
        .with_context(|| format!("{}: {:?}", m.by, m.text))?;
        if let Some(id) = &m.id {
            self.named.insert(id, sent.id);
        }
        self.respond(&channel, m, &sent).await?;
        Ok(sent)
    }

    /// The reactions to `m`, and its votes.
    async fn respond(&self, channel: &str, m: &Message, sent: &MessageDto) -> Result<()> {
        let id = sent.id.to_string();
        let message = ["v1", "channels", channel, "messages", &id];
        for (emoji, people) in &m.reactions {
            for name in people {
                let path = [&message[..], &["reactions", emoji]].concat();
                self.person(name).set(&path).await?;
            }
        }
        if let Some(poll) = &m.poll {
            let options = &sent
                .poll
                .as_ref()
                .context("a poll without its poll")?
                .options;
            for (name, option) in &poll.votes {
                let option = options[*option].id.to_string();
                let path = [&message[..], &["poll", "votes", &option]].concat();
                self.person(name).set(&path).await?;
            }
        }
        Ok(())
    }

    async fn reply(&self, m: &Message, root: MessageId, reply: &Reply) -> Result<MessageDto> {
        let channel = self.channels[m.channel.as_str()].to_string();
        let req = PostMessageRequest {
            thread_root: Some(root),
            silent: self.silent,
            ..words(&reply.text)
        };
        let path = ["v1", "channels", &channel, "messages"];
        self.person(&reply.by)
            .post(&path, &req)
            .await
            .with_context(|| format!("{}: {:?}", reply.by, reply.text))
    }

    async fn hold(&self, e: &Event) -> Result<MessageDto> {
        let channel = self.channels[e.channel.as_str()].to_string();
        let starts = self.now.moment(e.starts);
        let req = NewEvent {
            client_message_id: ClientMessageId::new(),
            event: EventInput {
                name: e.name.clone(),
                text: e.text.clone(),
                starts: EventTimeDto {
                    day: starts.date(),
                    clock: starts.time(),
                    zone: EVENT_ZONE.to_owned(),
                },
                minutes: e.minutes,
                voice_channel: Some(self.channels[e.room.as_str()]),
            },
        };
        let events = ["v1", "channels", &channel, "events"];
        let sent: MessageDto = self.person(&e.by).post(&events, &req).await?;
        let event = sent.event.as_ref().context("an event without its event")?;
        let date = event.dates.first().context("an event without a date")?;
        let (id, day) = (event.id.to_string(), starts.date().to_string());
        for name in &e.interested {
            let req = InterestRequest {
                interested: true,
                remind: RemindBefore::default(),
            };
            let path = [&events[..], &[&id, "interest"]].concat();
            self.person(name).put(&path, &req).await?;
        }
        for name in &e.going {
            let req = GoingRequest {
                going: true,
                starts_at: date.starts_at,
            };
            let path = [&events[..], &[&id, "going", &day]].concat();
            self.person(name).put(&path, &req).await?;
        }
        Ok(sent)
    }

    /// Everyone has read all but the last hour, and is done with what needed them before. In
    /// other places their owner has read what they've read.
    async fn catch_up(&self) -> Result<()> {
        let here: HashSet<MessageId> = self.said.iter().map(|said| said.id).collect();
        let old: Vec<MessageId> = (self.said.iter())
            .filter(|said| said.at < self.now.0 - UNREAD)
            .map(|said| said.id)
            .collect();
        for person in &self.story.people {
            let me = self.person(&person.name);
            for channel in &self.story.channels {
                let read = self.read.get(channel.name.as_str());
                let (Some(seq), true) = (read, self.story.reads(&person.name, channel)) else {
                    continue;
                };
                let id = self.channels[channel.name.as_str()].to_string();
                let req = MarkReadRequest { seq: *seq };
                me.put(&["v1", "channels", &id, "read"], &req).await?;
            }
            let threads: FollowedThreadsResponse = me.get(&["v1", "account", "threads"]).await?;
            let roots = threads.threads.into_iter().map(|t| t.root);
            for root in roots.filter(|root| here.contains(&root.id)) {
                let (channel, id) = (root.channel_id.to_string(), root.id.to_string());
                let seq = root
                    .thread
                    .context("a thread without its summary")?
                    .last_seq;
                let path = ["v1", "channels", &channel, "threads", &id, "read"];
                me.put(&path, &MarkReadRequest { seq }).await?;
            }
            let inbox: InboxResponse = me.get(&["v1", "inbox"]).await?;
            let ids = inbox.items.iter().map(|i| i.message.id);
            let message_ids: Vec<MessageId> = ids.filter(|id| old.contains(id)).collect();
            if !message_ids.is_empty() {
                let done = SetInboxDoneRequest {
                    message_ids,
                    done: true,
                };
                me.put(&["v1", "inbox", "done"], &done).await?;
            }
        }
        Ok(())
    }
}

/// `look` without its pictures.
fn look(look: &Look) -> LookDto {
    LookDto {
        colour: Some(look.colour),
        shape: Some(look.shape),
        icon: match &look.sign {
            Sign::Emoji(emoji) => IconDto::Emoji {
                emoji: emoji.clone(),
            },
            Sign::Picture(_) => IconDto::Name,
        },
        banner: match look.banner {
            Banner::Drawn => BannerDto::Drawn,
            Banner::Picture(_) => BannerDto::None,
        },
    }
}

/// `text` as a message of its own.
pub fn words(text: &str) -> PostMessageRequest {
    PostMessageRequest {
        client_message_id: ClientMessageId::new(),
        body: text.to_owned(),
        attachment_ids: Vec::new(),
        reply_to: None,
        gif: None,
        thread_root: None,
        also_in_channel: false,
        poll: None,
        silent: false,
        thread_read_seq: None,
        way: None,
        model: None,
        effort: None,
    }
}

/// Channel `name` of the story's community, as `session`'s person sees it.
pub async fn channel_named(session: &Session, story: &Story, name: &str) -> Result<ChannelId> {
    let community = community(session, story).await?;
    let community = community.context("the lab isn't seeded")?;
    let mut channels = community.channels.into_iter();
    let found = channels.find(|c| c.name == name);
    found
        .map(|c| c.id)
        .ok_or_else(|| anyhow!("there's no #{name} here"))
}
