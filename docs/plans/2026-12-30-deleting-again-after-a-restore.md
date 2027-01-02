# Deleting again after a restore

**Status: a design, nothing built.** It's larger than the rest of what makes old data go by
itself (threat model T49), so it waits for a yes.

A backup brings back everything as it was, also what somebody deleted since. Going back to the
copy from before an update (`rollback.sh --restore`) does the same.

## What comes back today

| Deleted after the copy was made | After a restore |
|---|---|
| An account whose owner asked **before** the copy | Goes again by itself: the request is in the copy, and the server's job finds it due |
| An account whose owner asked **after** the copy | Is back, and nobody knows it was to go. The owner thinks it goes in 7 days |
| A message, by its author, a moderator or a bot | Is back, for everybody who could read it |
| A sign-in that was ended, an old password | Works again, a sign-in for what is left of its 7 days |

Until this is built, the playbook has the accounts done by hand, from the server's log
(`deployment/hetzner/README.md`, "After a restore"). Messages can't be done by hand: no log names them.

## The list

One line for each deletion, with a kind, a number and a time. No name, no text, no channel, and not who did it:

```text
message 01900000-0000-7000-8000-00000000000a 2026-12-30T17:04:05Z
account 01900000-0000-7000-8000-00000000000b 2026-12-30T17:06:00Z with-messages
kept    01900000-0000-7000-8000-00000000000b 2026-12-31T08:00:00Z
```

`with-messages` is what the person ticked, and `with-messages-and-comments` if their box said that too.
`account` is the **request**, not the emptying a week later, or the second row above stays open. `kept` is a
sign-in that called it off. The numbers still belong to a person (and a message's number holds when it was
written), so the list is personal data too: it's kept as short as the backups, and nobody but root and the
server reads it.

**Written so that nothing is missed or made up.** A trigger on `messages` and `account_deletions` puts a row
into a small table in the same transaction, so every way of deleting is in it, also ones built later. The server
moves those rows into a file every few seconds: written, flushed to the disk, and only then taken out of the table. A
crash in between writes a line twice, which does no harm.

**Kept outside the database and the data directory,** which a restore replaces: `/var/lib/yapp/deleted/<day>.log`. A
rollback on the same machine finds it there. For a machine that is gone, the backup user sends this folder to
the Storage Box every hour, as archives of their own (`deleted-…`, so pruning `yapp-*` never counts them) with the same key that can
only add.

**For 12 weeks,** a week longer than the oldest backup lives when somebody prunes every week. Then the daily cleaning deletes the
day's file, and `prune-backups.sh` its archives. A backup older than the list is refused below.

## Using it

`yapp-server admin delete-again --since <when the copy was made> <folder>`, run by `restore-backup.sh`
and `rollback.sh --restore` before the server starts:

1. It stops if the list doesn't reach back to the copy, and says from when to when it knows nothing.
2. Messages still there are deleted the usual way, a batch at a time, files included.
3. Accounts get their request back **with its old time**, unless a later line kept them. The server's own job
   empties those that are due.
4. It ends every sign-in, so none that was ended lives on. People sign in once more.
5. It says how many of each it did. Running it again changes nothing.

## What it doesn't cover

- With the machine gone, what was deleted in its last hour: it's in no list. The page about a restore has to say so.
- Pages, comments, reactions, pictures, blocks, leaving a community, and passwords changed since: all as in the copy. Blocks are
  the first to add, as somebody may have blocked for their safety.
- Whoever runs another kind of server with `scripts/backup.sh` has to copy the folder themselves.

## Looked at and left

- **Only the server's log:** it names accounts already, but it's kept for 14 days, goes with the machine, and a line for each deleted
  message would be a list that more people read.
- **Every change since the backup** (Postgres's own write-ahead log, kept off the machine): loses almost nothing, neither messages nor
  deletions, and needs no list. But it can only be replayed whole and into the same version, so not after a bad update, and it holds all
  the content. Worth a look of its own if losing a day of messages becomes too much.

## Size and tests

A migration, a job, a command, an hourly timer and the two scripts: three slices (writing the list, sending it away, using it).
The tests that matter: a message deleted in each way there is lands in the list; a deletion that was rolled back doesn't; back up, delete, restore,
`delete-again`, and it's gone while its neighbour isn't; a request called off stays called off; twice is once; a list with a hole is refused.

## Questions

1. May everybody be signed out after a restore? My pick: yes. It's rare, and otherwise a stolen sign-in
   that was ended works again.
2. An hour between two sends? My pick: yes. Every ten minutes costs little more, if an hour feels long.
