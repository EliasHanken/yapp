# Which music services can be connected, and how

- Status: done 2026-12-28, for [#746](https://github.com/EliasHanken/yapp/issues/746). Reading only:
  nothing was built or tried.
- Related: [listen together](../plans/2026-12-26-listen-together.md), where one person's sound goes
  to the others, and bots that speak ([#770](https://github.com/EliasHanken/yapp/issues/770)).
- Sources: the services' own pages, each opened on 2026-12-28. "Dated" is the date the page gives
  itself.

**The question:** can each person's own account play the same song in step while they're in a call,
and which services allow it?

**The short answer:** none of the big services says yes. Most rule out an app like ours, or ask for
a company and an approval first. YouTube allows a player in our app, but only while you can see it.
What friends host themselves needs nobody's approval, so if we try one, it's
[Navidrome](#recommendation).

What matters about YAPP here: it's a desktop app with open source, anyone can run a server, it's a
chat app with voice, and [it's meant to earn money later](../adr/0001-licensing.md).

## Spotify

Read 2026-12-28. The [terms][sp-terms] are dated 8 December 2026. The [policy][sp-policy] is dated 7
January 2027: it counts now for new developers, and [from that day for those who already
were][sp-blog].

- **Control:** yes. The [Web API][sp-play] starts, pauses and seeks in the person's own Spotify app.
  "The order of execution is not guaranteed", so how close to in step it gets has to be tried.
- **Who can use it:** without approval, [the owner of the app "and up to five other Spotify
  users"][sp-tiers]. For everybody: "A registered business, business verification, and approval for
  your integration." Another page says ["Registered companies or organizations with a public
  product"][sp-business]. The old demand of 250,000 users a month [is gone since
  December][sp-changes].
- **Paid accounts:** Premium for the app's owner, and [for every listener][sp-play].
- **Money:** controlling someone's Spotify app counts as ["Streaming"][sp-terms], and an app that
  does it can't be sold, carry ads, or have ["any e-commerce (e.g., in-app payment or
  monetization)"][sp-policy]. A supporter plan bought in YAPP would break that.
- **Playing for others and in step:** listeners get ["personal, non-commercial use"][sp-listeners].
  The [policy][sp-policy] doesn't name several accounts playing in step. Four of its rules come
  close:
  - No app "which plays content from a single source to several simultaneous listeners".
  - Nothing may "overlap any Spotify Content with any other audio content". In a call, people talk
    over it.
  - No product "integrated with streams or any other content from another service". Spotify's staff
    say this holds for [the app as a whole][sp-forum], not only for what one listener hears.
  - Nothing that tries "to replace a core user experience of Spotify". Listening together is one:
    Jam, below.
- **A way without us:** [Jam][sp-jam] is Spotify's own listening together, also from afar, with an
  invitation link. Everyone who joins from afar needs Premium. The link can be sent in a YAPP chat
  today.

## YouTube and YouTube Music

Read 2026-12-28, the dates again on 2026-12-30. They're from the foot of each page: the
[policies][yt-policy] say "Last updated 2026-11-06 UTC", the [rules for the player][yt-rmf] "Last
updated 2026-12-03 UTC". What changed on those days isn't said. [YouTube's own list of
changes][yt-history] names 23 January 2025 as the last one to the policies, and 7 July 2025 to the
rules for the player.

- **Control:** yes for YouTube. The [embedded player][yt-player] can be started, paused and moved to
  a second. It has to run in a web view, which YAPP has for games on Mac and Windows, not yet on
  Linux. **For YouTube Music** there's nothing in [YouTube's list of what it offers
  developers][yt-list].
- **Apps like ours:** allowed. ["You may distribute or sell API Clients"][yt-policy], and the
  player's rules have a part for [desktop apps][yt-rmf].
- **Approval and accounts:** none to embed the player, and it ["does not require
  authorization"][yt-policy], so no account for the listeners. We found no limit on users.
- **It must be in sight.** No ["background player, meaning a player that is not displayed in the
  page, tab, or screen that the user is viewing"][yt-policy]. YouTube's own example of what's
  forbidden is playing on when the window is ["closed or minimized"][yt-guide]. The player is [at
  least 200 by 200 pixels, with nothing over it][yt-rmf]. So it's for watching together, not for
  music while you play a game.
- **In step:** not named, neither allowed nor forbidden. We must not ["automate or trigger
  views"][yt-policy] without the user's "prior specific and express consent", so each person would
  press Join first. Ads must not be blocked, and they may put people out of step (our guess).
- **Playing for others:** [the terms for viewers][yt-terms] (dated 5 January 2022) are for
  "personal, non-commercial use", and "you may not publicly screen videos or stream music from the
  Service".
- **Work it brings:** we must [look up for each video whether it's made for children][yt-policy].
  That takes a [key][yt-kids], with 10,000 units a day before an audit, and we must not ["embed your
  API Credentials in open source projects"][yt-policy]. So a server would have to ask. YAPP would
  also need terms of use and a privacy policy that name YouTube.

## Apple Music

Read 2026-12-28. The [developer agreement][ap-agreement] is dated 29 October 2026.

- **Control:** yes. [MusicKit][ap-musickit] plays in an app on a Mac ([macOS 14][ap-player]) and on
  web pages.
- **Paid accounts:** an Apple Music membership for each listener, and the [Apple Developer Program,
  99 USD a year][ap-fee], for us. We must be in it already, as our Mac app is notarized. We found no
  approval of its own and no limit on users.
- **Money:** we may not ["require payment for or indirectly monetize access to the Apple Music
  service"][ap-agreement].
- **Playing for others:** members get the music ["only for personal, noncommercial
  purposes"][ap-listeners].
- **In step:** ["users must initiate playback"][ap-agreement], and Apple's music "cannot be
  synchronized with any other content, unless otherwise permitted by Apple in the Documentation".
  Whether that means the same song at several people's isn't said. For the App Store, Apple adds
  that to ["play a specific song at a particular moment"][ap-review] you have to ask the rights
  holders.
- **Windows and Linux:** the agreement means by "Application" one for ["an Apple-branded
  product"][ap-agreement], and names websites beside it. Whether the web player may run inside a
  Windows or Linux app isn't said.
- **A way without us:** [SharePlay][ap-shareplay] plays music in step in a FaceTime call, for those
  who have access to it.

## SoundCloud

Read 2026-12-28. The [terms for developers][sc-terms] have no date.

- **Control:** yes. The [embedded player][sc-widget] can be started, paused and moved. An app with
  its own player needs a key, and for that [an Artist Pro subscription][sc-key]. It then gets [1,500
  plays a day for the whole app][sc-limits] unless SoundCloud approves more.
- **The terms are against it.** The music may not be used ["with or into any advertisement, game,
  video, film or other audiovisual work, or any other application"][sc-terms] without licences from
  the rights holders, nor in a service that plays it "with content from other services (e.g.
  SoundCloud with YouTube)".
- **In step:** not named. Sounds may be played for a user only if that is ["specifically and
  deliberately initiated by the user"][sc-terms].
- **Money:** a few uses are allowed, and ours isn't among them. Others need SoundCloud's yes, case
  by case.
- **What only subscribers can hear** (SoundCloud Go) needs a written agreement.

## TIDAL

Read 2026-12-28. The [terms][ti-terms] and [guidelines][ti-guide] are version 3.0, dated 6 May 2024.

- **Not for us, by its own words:** ["Use TIDAL Content in podcasts, messaging applications, games,
  or exercise programs"][ti-terms] is on the list of what's forbidden.
- **Control:** in an app only previews, up to 30 seconds. Full songs play only in its embedded
  player, for subscribers.
- **Money:** only "non-commercial applications, websites or services".
- **Approval:** leaving "in development" takes one, and TIDAL reads the source code for it. How many
  users are allowed before isn't said.
- **Playing for others and in step:** forbidden without written approval is an app that ["plays
  content from one source to multiple listeners simultaneously"][ti-guide], and mixing with another
  service or with any other sound. Several accounts in step aren't named.

## Deezer

Read 2026-12-28. The [terms][dz-terms] are dated 27 October 2026.

- **Approval before anything:** access is for developers ["expressly selected and approved by
  DEEZER"][dz-terms]. It promises no time for an answer, and needn't give a reason for a no.
- **Control:** playing songs is ["only authorised through the Deezer Widget"][dz-terms]. Whether an
  app can start the widget and move it to a second isn't known: the documentation needs an account,
  and we made none.
- **Money:** "private, personal and non-commercial" only, with no income, "directly or indirectly".
- **In step:** not named. **Full songs** need [a paid account][dz-guide] in an app, by a guide
  without a date.

## Amazon Music

Read 2026-12-28. The [requirements][am-req] are dated 29 October 2024.

- **Closed.** ["The APIs are currently in closed Beta status and access is limited to already
  approved developers."][am-api]
- **Approval:** the finished app has to be [certified by Amazon][am-req] before anybody else gets
  it.
- **Playing with others:** no mixing [with "a third-party music service"][am-req]. Playing in step
  isn't named.

## What friends host themselves: Navidrome and Jellyfin

Read 2026-12-28. Both are free programs that play the music files you own from a computer of your
own. Each friend gets an account on it.

- **Control:** yes, all of it. YAPP would fetch the song and play it itself, so it decides when it
  starts and can turn it down while people talk. [Navidrome][nd-api] speaks the Subsonic interface,
  which other servers and players use too, with a key for each user. To start in the middle of a
  song, YAPP can name the second only when Navidrome converts the song. When it sends the original
  file, it [ignores that and starts at the beginning][nd-stream]. YAPP can then ask for a part of
  the file, and has to find the right place in it itself. [Jellyfin][jf-api] has a documented
  interface of its own.
- **In step:** Navidrome lists nothing for it, so YAPP would do it. Jellyfin has SyncPlay, which
  [its front page][jf-home] shows for films and [its web player][jf-audio] has for music too. An
  [open report][jf-bug] from July 2026 says that it doesn't work in version 12.0.
- **Approval, paid accounts, limit on users:** none that we found. Jellyfin says ["There are no
  costs, hidden or otherwise"][jf-home], also for a company. Both are open source
  ([Navidrome][nd-code] GPL-3.0, [Jellyfin][jf-code] GPL-2.0).
- **What's left is the law on the music itself:** whether you may play your files for friends. No
  service's terms answer that.

## At a glance

| | Can an app control it? | In step, for several people | An app like ours | Approval or paid account | Users before approval |
|---|---|---|---|---|---|
| **Spotify** | Yes | Not named; four rules come close | Only without earning on it | Registered business and approval; Premium for each | 6 |
| **YouTube** | Yes, in sight only | Not named | Yes | None | No limit found |
| **YouTube Music** | Nothing offered | | | | |
| **Apple Music** | Yes; Windows and Linux not known | Not clear | Yes, without earning on it | 99 USD a year for us; a membership for each | No limit found |
| **SoundCloud** | Yes | Not named | No, without licences | Own player: Artist Pro for us | 1,500 plays a day |
| **TIDAL** | Previews; full songs embedded | Not named | **No**, "messaging applications" | Approval, with the source code; subscription for full songs | Not known |
| **Deezer** | Its widget only; how, not known | Not named | Only if approved, no income | Approval; paid account for full songs | None |
| **Amazon Music** | Closed test | Not named | Only if certified | Approval | None |
| **Navidrome** | **Yes, all of it** | We'd build it | **Yes** | **None** | **No limit found** |
| **Jellyfin** | **Yes, all of it** | Built in; reported broken | **Yes** | **None** | **No limit found** |

## What isn't known

- **Whether any big service would accept this.** None names several accounts in step. Only asking
  them would tell.
- Whether talking over a song in a call counts as "overlap" for Spotify, and whether Spotify's rule
  on other services would also shut out a YAPP that plays from Navidrome or YouTube. As written, it
  reads that way.
- Whether a project without a registered company or organization can get past Spotify's five users.
  Spotify says that for sole traders it's ["reviewing this"][sp-tiers-forum].
- Whether each person or server could bring a key of their own. Spotify wants [one for each
  app][sp-terms] and YouTube [one project for each app][yt-policy], which reads like a no.
- How near to in step any of them gets. Nothing was tried.
- SoundCloud: whether the developer terms count for its embedded player when no key is used.
- What TIDAL, SoundCloud, Deezer and Amazon ask of their listeners. TIDAL's page refused to open,
  and the others weren't read: the terms for developers had already settled it.
- What the law in each country says about playing your own files for friends.

**This is no legal advice.** It's what the pages said on one day, read by someone who isn't a
lawyer. Terms change: Spotify's did this month.

## Recommendation

**Connect none of the big services now. If we try one, try Navidrome first.**

- **Why Navidrome:** it can be controlled fully, and nobody has to approve us, now or after a change
  of terms. It fits people who already host their own YAPP. It comes before Jellyfin because it's
  made for music and other servers speak the same interface.
- **Its weak spot:** few people have one (our guess). And a bot that plays files (#770) gives
  friends much of the same without an account for each. So see first whether that bot is enough.
- **A small trial would be:** two people, an account each on one Navidrome, the same song in a call.
  Measure how far apart they are.
- **For Spotify and Apple Music, point people to Jam and SharePlay.** A Jam link in the chat works
  without us.
- **YouTube is second,** as a feature of its own: watching together, with the player in sight.
- **What would change this:** a registered company, and a written yes from Spotify to three
  questions: several Premium accounts in step, people talking over it, and an app that also plays
  from elsewhere. Asking is for the founder.

[sp-terms]: https://developer.spotify.com/terms
[sp-policy]: https://developer.spotify.com/policy
[sp-blog]: https://developer.spotify.com/blog/2026-12-08-updates-to-spotify-for-developers
[sp-play]: https://developer.spotify.com/personal/documentation/web-api/reference/start-a-users-playback
[sp-tiers]: https://developer.spotify.com/personal/documentation/web-api/concepts/access-tiers
[sp-changes]: https://developer.spotify.com/personal/documentation/web-api/references/changes/december-2026
[sp-forum]: https://community.spotify.com/forum/en/discussion/7565926/policy-questions-before-a-business-application
[sp-tiers-forum]: https://community.spotify.com/forum/en/discussion/7564912/changes-to-spotify-for-developers-new-tiers-and-updated-terms
[sp-business]: https://developer.spotify.com/business
[sp-listeners]: https://www.spotify.com/us/legal/end-user-agreement/
[sp-jam]: https://support.spotify.com/us/article/jam/
[yt-policy]: https://developers.google.com/youtube/terms/developer-policies
[yt-terms]: https://www.youtube.com/static?template=terms&hl=en&gl=NO
[yt-history]: https://developers.google.com/youtube/terms/revision-history
[yt-guide]: https://developers.google.com/youtube/terms/developer-policies-guide
[yt-rmf]: https://developers.google.com/youtube/terms/required-minimum-functionality
[yt-player]: https://developers.google.com/youtube/iframe_api_reference
[yt-list]: https://developers.google.com/youtube/apis
[yt-kids]: https://developers.google.com/youtube/data/guides/made_for_kids_status
[ap-agreement]: https://developer.apple.com/support/terms/apple-developer-program-license-agreement/
[ap-listeners]: https://www.apple.com/legal/internet-services/itunes/us/terms.html
[ap-musickit]: https://developer.apple.com/musickit/
[ap-player]: https://developer.apple.com/documentation/musickit/applicationmusicplayer
[ap-fee]: https://developer.apple.com/programs/whats-included/
[ap-review]: https://developer.apple.com/app-store/review/guidelines/
[ap-shareplay]: https://support.apple.com/guide/iphone/shareplay-watch-listen-play-iphb657eb791/ios
[sc-terms]: https://developers.soundcloud.com/docs/api/terms-of-use
[sc-widget]: https://developers.soundcloud.com/docs/api/html5-widget
[sc-key]: https://developers.soundcloud.com/docs/api/register-app
[sc-limits]: https://developers.soundcloud.com/docs/api/rate-limits
[ti-terms]: https://developer.tidal.com/documentation/guidelines/guidelines-developer-terms
[ti-guide]: https://developer.tidal.com/documentation/guidelines/guidelines-developer-guidelines
[dz-terms]: https://developers.deezer.com/termsofuse
[dz-guide]: https://developers.deezer.com/guidelines
[am-req]: https://developer.amazon.com/docs/music/requ_AM-Program-Requirements.html
[am-api]: https://developer.amazon.com/docs/music/API_web_overview.html
[nd-api]: https://www.navidrome.org/docs/developers/subsonic-api/
[nd-stream]: https://www.navidrome.org/docs/developers/subsonic-api/#streaming
[nd-code]: https://github.com/navidrome/navidrome
[jf-api]: https://api.jellyfin.org/
[jf-home]: https://jellyfin.org/
[jf-audio]: https://github.com/jellyfin/jellyfin-web/blob/master/src/plugins/syncPlay/ui/players/HtmlAudioPlayer.js
[jf-code]: https://github.com/jellyfin/jellyfin
[jf-bug]: https://github.com/jellyfin/jellyfin/issues/17351
