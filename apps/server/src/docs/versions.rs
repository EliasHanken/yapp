//! The versions of a doc: which are kept for History, and who wrote each.
//!
//! - **Fewer the older they get** ([`too_many`]). What one person saves within a few minutes
//!   counts as one; after a day it's one an hour, after a week one a day, of the same people. The
//!   last one before somebody else wrote stays, and so do the newest and the one before it.
//! - **Nobody pushes out somebody else's.** Of the last day there are [`MAX_DOC_VERSIONS_A_DAY`]:
//!   when that's full, whoever saves makes room with what they alone wrote, down to an equal
//!   share. In all there are [`MAX_DOC_VERSIONS`], a quarter of them for those older than a day:
//!   when either part is full, one goes of whoever has the most in it. Each is counted for one
//!   person, whoever saved it.
//! - **The one before an agent's first change of a day** stays for a week, whatever the others do, and
//!   isn't counted among them ([`keep_before`]).
//! - **Everybody who wrote** since the version before is one of its authors. They're noted as
//!   they write ([`wrote`]), under the number the next version will have. Those of a version that
//!   goes are the next one's.

use std::collections::{HashMap, HashSet};

use sqlx::{FromRow, PgConnection};
use uuid::Uuid;
use yapp_domain::{DocId, DocTitle, MAX_DOC_VERSIONS, MAX_DOC_VERSIONS_A_DAY, UserId};
use yapp_protocol::docs::{DocSummaryDto, MAX_AUTHORS_NAMED};

use crate::error::AppError;
use crate::profiles::user_dto;

const QUICK: i64 = 5 * 60;
const HOUR: i64 = 60 * 60;
const DAY: i64 = 24 * HOUR;
const WEEK: i64 = 7 * DAY;
/// Of [`MAX_DOC_VERSIONS`], those that the last day never takes up.
const FOR_OLDER: usize = MAX_DOC_VERSIONS / 4;

/// A version, to say whether it stays.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Kept {
    version: i32,
    /// In seconds.
    at: i64,
    /// Whose it is: those who wrote it, in order. Not those of older ones that went.
    by: Vec<Uuid>,
    /// Whom it's counted for: whoever saved it or wrote in it last, if their account is there.
    saved_by: Option<Uuid>,
}

/// Those of `kept`, all versions of a doc with the newest first, that are too many at `now`, just
/// after the first of them was made.
///
/// What belongs together is told by the clock and not by what stands beside it, or whoever saves
/// every few minutes would never leave a version behind.
fn too_many(kept: &[Kept], now: i64) -> HashSet<i32> {
    let age = |version: &Kept| now - version.at;
    let mut stay: Vec<&Kept> = Vec::new();
    for (n, version) in kept.iter().enumerate() {
        let span = match age(version) {
            age if age < DAY => QUICK,
            age if age < WEEK => HOUR,
            _ => DAY,
        };
        let same = |newer: &Kept| {
            newer.by == version.by
                && newer.at.div_euclid(span) == version.at.div_euclid(span)
                // Of several, one may have taken out just then what another wrote.
                && (span != QUICK || version.by.len() == 1)
        };
        // The last one before somebody else wrote stays.
        if n < 2 || !same(&kept[n - 1]) {
            stay.push(version);
        }
    }
    let lately = |version: &&Kept| age(version) < DAY;
    if let Some(saved) = kept.first() {
        while stay.iter().copied().filter(|v| lately(v)).count() > MAX_DOC_VERSIONS_A_DAY {
            // Only their own make room, or several who save a lot would push out somebody else's.
            let people: HashSet<Option<Uuid>> = (stay.iter().filter(|v| lately(v)))
                .map(|v| v.saved_by)
                .collect();
            // Nor does what somebody else wrote go with it because they saved it.
            let own = |v: &Kept| lately(&v) && v.saved_by == saved.saved_by && v.by.len() <= 1;
            let share = (MAX_DOC_VERSIONS_A_DAY / people.len()).max(2);
            if stay.iter().filter(|v| own(v)).count() <= share {
                break;
            }
            // The oldest that's of the same hour as another of theirs, as it will be in a day.
            let hour = |v: &Kept| v.at.div_euclid(HOUR);
            let mut hours = HashSet::new();
            let same_hour = (stay.iter().enumerate())
                .filter(|(n, v)| own(v) && !hours.insert(hour(v)) && *n >= 2)
                .last();
            let goes = same_hour.map(|(n, _)| n);
            match goes.or_else(|| most_crowded(&stay, own, |_| 1)) {
                Some(goes) => drop(stay.remove(goes)),
                None => break,
            }
        }
    }
    // Then those with the most make room: of today, and of all that's older.
    let today = |stay: &[&Kept]| stay.iter().filter(|v| lately(v)).count();
    while today(&stay) > MAX_DOC_VERSIONS - FOR_OLDER {
        match of_who_has_most(&stay, |v| lately(&v), |_| 1) {
            Some(goes) => drop(stay.remove(goes)),
            None => break,
        }
    }
    while stay.len() > MAX_DOC_VERSIONS {
        match of_who_has_most(&stay, |v| !lately(&v), age) {
            Some(goes) => drop(stay.remove(goes)),
            None => break,
        }
    }
    let stay: HashSet<i32> = stay.iter().map(|version| version.version).collect();
    let all = kept.iter().map(|version| version.version);
    all.filter(|version| !stay.contains(version)).collect()
}

/// Of those of `stay` that are `which`, one of the person who has the most, by [`most_crowded`].
/// If several have as many, of whoever has the oldest.
fn of_who_has_most(
    stay: &[&Kept],
    which: impl Fn(&Kept) -> bool,
    unit: impl Fn(&Kept) -> i64,
) -> Option<usize> {
    let mut has: HashMap<Option<Uuid>, (usize, usize)> = HashMap::new();
    for (n, version) in stay.iter().enumerate().skip(2).filter(|(_, v)| which(v)) {
        let (many, oldest) = has.entry(version.saved_by).or_default();
        (*many, *oldest) = (*many + 1, n);
    }
    let (by, _) = has.into_iter().max_by_key(|(_, most)| *most)?;
    most_crowded(stay, |v| which(v) && v.saved_by == by, unit)
}

/// Which of `stay` that are `whose` stands closest to the next newer one of those,
/// measured by `unit`; the newest of those that are as close. Not one of the first two.
fn most_crowded(
    stay: &[&Kept],
    whose: impl Fn(&Kept) -> bool,
    unit: impl Fn(&Kept) -> i64,
) -> Option<usize> {
    let mut closest: Option<(i128, i128, usize)> = None;
    let mut newer: Option<i64> = None;
    for (n, version) in stay.iter().enumerate().filter(|(_, v)| whose(v)) {
        let gap = newer.map(|newer| i128::from(newer - version.at));
        newer = Some(version.at);
        // The newest of them only goes if it's the only one.
        let (gap, unit) = (
            gap.unwrap_or(i64::MAX.into()),
            i128::from(unit(version).max(1)),
        );
        if n >= 2 && closest.is_none_or(|(g, u, _)| gap * u < g * unit) {
            closest = Some((gap, unit, n));
        }
    }
    closest.map(|(.., n)| n)
}

/// `user` wrote something in `doc` that will be in its next version.
pub(super) async fn wrote(db: &mut PgConnection, doc: DocId, user: UserId) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO workspace_doc_authors (doc_id, version, user_id) \
         SELECT id, version + 1, $2 FROM workspace_docs WHERE id = $1 ON CONFLICT DO NOTHING",
    )
    .bind(doc.as_uuid())
    .bind(user.as_uuid())
    .execute(db)
    .await?;
    Ok(())
}

/// What was written in `doc` since its version `newest` was all undone: nobody wrote the next one
/// yet.
pub(super) async fn wrote_nothing(
    db: &mut PgConnection,
    doc: DocId,
    newest: i32,
) -> Result<(), AppError> {
    sqlx::query("DELETE FROM workspace_doc_authors WHERE doc_id = $1 AND version > $2")
        .bind(doc.as_uuid())
        .bind(newest)
        .execute(db)
        .await?;
    Ok(())
}

/// Add a version to `doc`, after `newest` (0 for a new doc), saved by `by`, and let go of those
/// that are too many. Answers with everyone who wrote it.
pub(super) async fn add(
    db: &mut PgConnection,
    doc: DocId,
    newest: i32,
    (title, body): (&DocTitle, &str),
    by: Option<UserId>,
) -> Result<Vec<UserId>, AppError> {
    let next = newest + 1;
    sqlx::query(
        "INSERT INTO workspace_doc_versions (doc_id, version, title, body, changed_by) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(doc.as_uuid())
    .bind(next)
    .bind(title.as_str())
    .bind(body)
    .bind(by.map(|by| by.as_uuid()))
    .execute(&mut *db)
    .await?;
    sqlx::query(
        "INSERT INTO workspace_doc_authors (doc_id, version, user_id) \
         SELECT $1, $2, $3 WHERE $3 IS NOT NULL ON CONFLICT DO NOTHING",
    )
    .bind(doc.as_uuid())
    .bind(next)
    .bind(by.map(|by| by.as_uuid()))
    .execute(&mut *db)
    .await?;
    sqlx::query("UPDATE workspace_docs SET version = $2 WHERE id = $1")
        .bind(doc.as_uuid())
        .bind(next)
        .execute(&mut *db)
        .await?;
    let authors: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM workspace_doc_authors WHERE doc_id = $1 AND version = $2 ORDER BY at",
    )
    .bind(doc.as_uuid())
    .bind(next)
    .fetch_all(&mut *db)
    .await?;
    thin(db, doc).await?;
    Ok(authors.into_iter().map(UserId::from_uuid).collect())
}

/// Whether the version before the agent `bot`'s first change of the last day to `doc` is kept.
pub(super) async fn kept_before_today(
    db: &mut PgConnection,
    doc: DocId,
    bot: UserId,
) -> Result<bool, AppError> {
    let kept = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM workspace_doc_versions WHERE doc_id = $1 \
         AND before_agent = $2 AND before_agent_at > now() - interval '1 day')",
    )
    .bind(doc.as_uuid())
    .bind(bot.as_uuid())
    .fetch_one(db)
    .await?;
    Ok(kept)
}

/// The newest version of `doc` is the one before the agent `bot`'s first change of a day: it stays
/// for a week. One a day for each agent, so they can't fill the list.
pub(super) async fn keep_before(
    db: &mut PgConnection,
    doc: DocId,
    bot: UserId,
) -> Result<(), AppError> {
    let version = super::live::hold(&mut *db, doc).await?;
    sqlx::query(
        "UPDATE workspace_doc_versions SET before_agent = $3, before_agent_at = now() \
         WHERE doc_id = $1 AND version = $2",
    )
    .bind(doc.as_uuid())
    .bind(version)
    .bind(bot.as_uuid())
    .execute(db)
    .await?;
    Ok(())
}

/// A version, when it was made, who wrote it, who saved it, and whether it stays for being the one
/// before an agent ([`keep_before`]).
type KeptRow = (i32, i64, Vec<Uuid>, Option<Uuid>, bool);

async fn thin(db: &mut PgConnection, doc: DocId) -> Result<(), AppError> {
    let kept: Vec<KeptRow> = sqlx::query_as(
        "SELECT v.version, extract(epoch FROM v.changed_at)::bigint, ARRAY( \
             SELECT a.user_id FROM workspace_doc_authors a \
             WHERE a.doc_id = v.doc_id AND a.version = v.version AND NOT a.of_older \
             ORDER BY a.user_id), v.changed_by, \
             coalesce(v.before_agent_at > now() - interval '7 days', false) \
         FROM workspace_doc_versions v WHERE v.doc_id = $1 ORDER BY v.version DESC",
    )
    .bind(doc.as_uuid())
    .fetch_all(&mut *db)
    .await?;
    let now: i64 = sqlx::query_scalar("SELECT extract(epoch FROM now())::bigint")
        .fetch_one(&mut *db)
        .await?;
    let versions: Vec<i32> = kept.iter().map(|(version, ..)| *version).collect();
    // Those from before an agent stay, and count for nothing among the others.
    let others = kept.into_iter().filter(|(.., before_agent)| !before_agent);
    let others: Vec<Kept> = others
        .map(|(version, at, by, saved_by, _)| Kept {
            version,
            at,
            by,
            saved_by,
        })
        .collect();
    let going = too_many(&others, now);
    if going.is_empty() {
        return Ok(());
    }
    let (mut gone, mut into, mut stays) = (Vec::new(), Vec::new(), None);
    for version in versions {
        match (going.contains(&version), stays) {
            (true, Some(next)) => {
                gone.push(version);
                into.push(next);
            }
            // The newest never goes.
            (true, None) => {}
            (false, _) => stays = Some(version),
        }
    }
    sqlx::query(
        "INSERT INTO workspace_doc_authors (doc_id, version, user_id, at, of_older) \
         SELECT a.doc_id, g.into_version, a.user_id, min(a.at), true \
         FROM unnest($2::int[], $3::int[]) AS g (version, into_version) \
         JOIN workspace_doc_authors a ON a.doc_id = $1 AND a.version = g.version \
         GROUP BY 1, 2, 3 ON CONFLICT DO NOTHING",
    )
    .bind(doc.as_uuid())
    .bind(&gone)
    .bind(&into)
    .execute(&mut *db)
    .await?;
    for sql in [
        "DELETE FROM workspace_doc_authors WHERE doc_id = $1 AND version = ANY($2)",
        "DELETE FROM workspace_doc_versions WHERE doc_id = $1 AND version = ANY($2)",
    ] {
        sqlx::query(sql)
            .bind(doc.as_uuid())
            .bind(&gone)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

/// Say in each of `docs` who wrote it, where that's more than whoever wrote last: them first, then
/// the others in the order they began. `since` says of each whether it's told as it is after its
/// version: then it's the authors of the one to come.
pub(super) async fn name_authors(
    db: &mut PgConnection,
    docs: &mut [DocSummaryDto],
    since: Vec<bool>,
) -> Result<(), AppError> {
    #[derive(FromRow)]
    struct Row {
        nth: i32,
        among: i64,
        id: Uuid,
        username: String,
        display_name: String,
        avatar_id: Option<Uuid>,
        bot: bool,
    }
    let version = |(doc, since): (&DocSummaryDto, bool)| {
        i32::try_from(doc.version + u32::from(since)).unwrap_or(i32::MAX)
    };
    let ids: Vec<Uuid> = docs.iter().map(|doc| doc.id.as_uuid()).collect();
    let versions: Vec<i32> = docs.iter().zip(since).map(version).collect();
    let last = docs.iter().map(|doc| doc.changed_by.as_ref());
    let last: Vec<Option<Uuid>> = last.map(|by| by.map(|by| by.id.as_uuid())).collect();
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT nth, among, id, username, display_name, avatar_id, bot FROM ( \
             SELECT k.nth::int AS nth, count(*) OVER w AS among, \
             row_number() OVER (w ORDER BY u.id IS NOT DISTINCT FROM k.last DESC, a.at, u.id) \
                 AS place, \
             u.id IS NOT DISTINCT FROM k.last AS is_last, \
             u.id, u.username, u.display_name, u.avatar_id, u.kind = 'bot' AS bot \
             FROM unnest($1::uuid[], $2::int[], $3::uuid[]) \
                 WITH ORDINALITY AS k (doc_id, version, last, nth) \
             JOIN workspace_doc_authors a ON a.doc_id = k.doc_id AND a.version = k.version \
             JOIN users u ON u.id = a.user_id WINDOW w AS (PARTITION BY k.nth) \
         ) named WHERE (among > 1 OR NOT is_last) AND place <= $4 ORDER BY nth, place",
    )
    .bind(&ids)
    .bind(&versions)
    .bind(&last)
    .bind(i64::try_from(MAX_AUTHORS_NAMED).unwrap_or(i64::MAX))
    .fetch_all(db)
    .await?;
    let mut named: HashMap<i32, Vec<Row>> = HashMap::new();
    for row in rows {
        named.entry(row.nth).or_default().push(row);
    }
    for (doc, nth) in docs.iter_mut().zip(1..) {
        let Some(rows) = named.remove(&nth) else {
            continue;
        };
        let among = rows.first().map_or(0, |row| row.among);
        doc.more_authors = u32::try_from(among).unwrap_or(u32::MAX) - rows.len() as u32;
        let dto = |r: Row| user_dto(r.id, r.username, r.display_name, r.avatar_id, r.bot);
        doc.authors = rows.into_iter().map(dto).collect();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADA: u128 = 1;
    const TOM: u128 = 2;
    /// A day's first second.
    const TODAY: i64 = 20_000 * DAY;

    /// Versions made at these times by these people, the oldest first: when what's left of them
    /// was made, and whose it is. They're thinned after each, as they come.
    fn left(made: impl IntoIterator<Item = (i64, u128)>) -> Vec<(i64, u128)> {
        let mut kept: Vec<Kept> = Vec::new();
        for ((at, by), version) in made.into_iter().zip(1..) {
            let by = Uuid::from_u128(by);
            let (by, saved_by) = (vec![by], Some(by));
            kept.insert(
                0,
                Kept {
                    version,
                    at,
                    by,
                    saved_by,
                },
            );
            let going = too_many(&kept, at);
            kept.retain(|kept| !going.contains(&kept.version));
        }
        let by = |kept: &Kept| (kept.at, kept.by[0].as_u128());
        kept.iter().map(by).collect()
    }

    #[test]
    fn nobody_pushes_out_what_was_there() {
        // The last is of the same hour as what follows, and what follows goes on for a day.
        let old = [
            (TODAY - 40 * DAY, ADA),
            (TODAY - 3 * DAY, ADA),
            (TODAY - 2 * HOUR, ADA),
            (TODAY + 60, ADA),
        ];
        // One person, and several who take turns.
        for turns in [1, 2, 3, 7] {
            let flood = (0..4000).map(|n| (TODAY + 90 + n * 20, TOM + (n % turns) as u128));
            let left = left(old.into_iter().chain(flood));
            for hers in old {
                assert!(left.contains(&hers), "{turns}: {hers:?} of {left:?}");
            }
            assert!(left.len() <= MAX_DOC_VERSIONS_A_DAY + 5, "{}", left.len());
        }
    }

    #[test]
    fn several_who_save_a_lot_leave_all_that_somebody_wrote_today() {
        // Ada saves thirty times in a morning, and then the others have less each than she has.
        let hers: Vec<_> = (0..30).map(|n| (TODAY + n * 400, ADA)).collect();
        let flood = (0..3000).map(|n| (TODAY + 12_000 + n * 20, TOM + (n % 9) as u128));
        let left = left(hers.iter().copied().chain(flood));
        assert!(hers.iter().all(|hers| left.contains(hers)), "{left:?}");
        assert!(left.len() <= 2 * MAX_DOC_VERSIONS_A_DAY, "{}", left.len());
    }

    #[test]
    fn there_is_a_limit_in_all_and_those_with_the_most_make_room() {
        let hers: Vec<_> = (0..20).map(|n| (TODAY + n * DAY, ADA)).collect();
        // Two who take turns for three weeks.
        let flood = (0..3000).map(|n| (TODAY + 21 * DAY + n * 600, TOM + (n % 2) as u128));
        let some = left(hers.iter().copied().chain(flood));
        assert_eq!(some.len(), MAX_DOC_VERSIONS);
        assert!(hers.iter().all(|hers| some.contains(hers)), "{some:?}");
        // More people in a day than there's room for.
        let crowd = left((0..400).map(|n| (TODAY + n * 60, n as u128)));
        let room = MAX_DOC_VERSIONS - FOR_OLDER;
        assert_eq!(crowd.len(), room);
        let last = 400 - room as i64;
        assert_eq!(crowd.last(), Some(&(TODAY + last * 60, last as u128)));
        // They cost none of the older ones.
        let crowd = (0..400).map(|n| (TODAY + 21 * DAY + n * 60, 100 + n as u128));
        let some = left(hers.iter().copied().chain(crowd));
        assert!(hers.iter().all(|hers| some.contains(hers)), "{some:?}");
    }

    /// Versions with who wrote each, the last of them its saver, thinned as they come.
    fn left_of(made: impl IntoIterator<Item = (i64, Vec<u128>)>) -> Vec<Kept> {
        let mut kept: Vec<Kept> = Vec::new();
        for ((at, by), version) in made.into_iter().zip(1..) {
            let by: Vec<Uuid> = by.into_iter().map(Uuid::from_u128).collect();
            let saved_by = by.last().copied();
            kept.insert(
                0,
                Kept {
                    version,
                    at,
                    by,
                    saved_by,
                },
            );
            let going = too_many(&kept, at);
            kept.retain(|kept| !going.contains(&kept.version));
        }
        kept
    }

    #[test]
    fn what_somebody_wrote_stays_when_the_one_who_floods_saved_it() {
        let both = [(TODAY, vec![ADA]), (TODAY + 400, vec![ADA, TOM])];
        let flood = (0..3000).map(|n| (TODAY + 430 + n * 20, vec![TOM]));
        let kept = left_of(both.into_iter().chain(flood));
        assert!([1, 2].iter().all(|v| kept.iter().any(|k| k.version == *v)));
        assert!(kept.len() <= MAX_DOC_VERSIONS_A_DAY + 2, "{}", kept.len());
    }

    #[test]
    fn two_who_write_every_version_together_push_out_nobody() {
        let hers = (0..10).map(|n| (TODAY + n * 400, vec![ADA]));
        let flood = (0..3000).map(|n| {
            let turns = [vec![TOM, TOM + 1], vec![TOM + 1, TOM]];
            (TODAY + 5_000 + n * 20, turns[n as usize % 2].clone())
        });
        let kept = left_of(hers.chain(flood));
        let ada = Some(Uuid::from_u128(ADA));
        assert_eq!(kept.iter().filter(|k| k.saved_by == ada).count(), 10);
        assert!(kept.len() <= MAX_DOC_VERSIONS - FOR_OLDER, "{}", kept.len());
    }

    #[test]
    fn a_few_people_in_every_combination_are_still_a_few() {
        let hers = (0..14).map(|n| (TODAY + n * 400, vec![ADA]));
        // Three others, alone and together: seven sets of people.
        let flood = (0..3000_i64).map(|n| {
            let set = n % 7 + 1;
            let by = (0..3).filter(|bit| set & (1 << bit) != 0);
            (TODAY + 9_000 + n * 20, by.map(|bit| TOM + bit).collect())
        });
        let kept = left_of(hers.chain(flood));
        let of = |who: u128| {
            let who = Some(Uuid::from_u128(who));
            kept.iter().filter(|kept| kept.saved_by == who).count()
        };
        assert_eq!(of(ADA), 14);
        assert!(kept.len() <= MAX_DOC_VERSIONS - FOR_OLDER, "{}", kept.len());
    }

    #[test]
    fn what_one_person_saves_in_a_few_minutes_is_one() {
        let saves = |by: u128| (0..10).map(move |n| (TODAY + n * 20, by));
        let alone = left(saves(ADA).chain([(TODAY + 400, TOM)]));
        assert_eq!(alone, [(TODAY + 400, TOM), (TODAY + 180, ADA)]);
        // While they're at it, what the last one replaced is still there.
        assert_eq!(left(saves(ADA)), [(TODAY + 180, ADA), (TODAY + 160, ADA)]);
        // Two who take turns didn't write the same.
        let turns = (0..10).map(|n| (TODAY + n * 20, ADA + (n % 2) as u128));
        assert_eq!(left(turns).len(), 10);
        // Nor does somebody who goes on for long leave only the end.
        let long = left((0..60).map(|n| (TODAY + n * 60, ADA)));
        assert_eq!(long.len(), 13);
    }

    #[test]
    fn what_several_wrote_together_isnt_one_with_the_next() {
        let both = vec![Uuid::from_u128(ADA), Uuid::from_u128(TOM)];
        let kept = [3, 2, 1].map(|version| Kept {
            version,
            at: TODAY + i64::from(version),
            by: both.clone(),
            saved_by: Some(both[0]),
        });
        assert_eq!(too_many(&kept, TODAY + 9), HashSet::new());
    }

    #[test]
    fn the_older_the_fewer() {
        // One person, each ten minutes, for a hundred days.
        let left = left((0..100 * 144).map(|n| (TODAY + n * 600, ADA)));
        let now = TODAY + 100 * DAY;
        let between = |from: i64, to: i64| {
            let ages = left.iter().map(|(at, _)| now - at);
            ages.filter(|age| (from..to).contains(age)).count() as i64
        };
        let (day, week) = (between(0, DAY), between(DAY, WEEK));
        let older = between(WEEK, 200 * DAY);
        assert!((45..=51).contains(&day), "{day}");
        assert!((60..=145).contains(&week), "{week}");
        assert!((55..=94).contains(&older), "{older}");
    }

    #[test]
    fn a_page_nobody_wrote_in_for_long_keeps_all_it_has() {
        let made = (0..40).map(|n| (TODAY + n * 2 * DAY, ADA));
        assert_eq!(left(made).len(), 40);
    }
}
