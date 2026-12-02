# One list of files: the account's, kept in step on this computer

Connected to a server account ([`connect-account.md`](connect-account.md)), the desktop app has **one
list of files**, the account's. Each file also exists on this computer as a **copy** that is kept as the
file is edited, so it opens without the server, can be worked on while the server is away, and what was
done meanwhile is sent when the server is back. There is no second list (no Local, no Online) and no
"which one is this?": a file is in your account, and a copy of it is here. Not connected, the app is
what it always was (local files, and the Online list for servers without accounts).

This page was written first, from the code, and kept accurate as the feature was built. Where the
protocol can't promise something, it says so, and so does the app.

## What the code did before this, and what it can promise

Answered from `docs/collab-protocol.md` and the code (`crates/collab`, `crates/collab-net`,
`crates/engine/src/sharing`), not from assumptions.

### Edits made while a live session is disconnected

- **The app stays open (the connection drops).** The session goes to `Reconnecting` and the file stays
  editable. The sync client keeps every batch the server hasn't confirmed, in order, in memory
  (`Client::pending`). On reconnect the hello carries the same session id, client id, secret and last
  sequence number (`Hello.resume`): the server gives the client its id back, and either sends the
  batches it missed (`CatchUp::Delta`, while they are in its log: 10 000 batches, 1 000 000 changes,
  64 MiB by default) or the whole document (`DeltaSnapshot`, `Packed` or `Snapshot`) when the client
  was away longer than the log reaches. The client applies that, then sends its unconfirmed batches
  again, **as they were made** (leniently: what no longer applies is skipped); batches the server
  refused (a layer deleted by someone else, say) come back as a `Reject` and a notice. Nothing is lost
  that the server accepts.
- **The app is closed or crashes while disconnected.** Before this work, nothing kept the file but the
  recovery copies (`Recovery/<pid>/<uid>.figcraft`, written at most every ten seconds) and, for a file
  of yours put on a server without its key, a note beside the copy (`<uid>.online`: server, file, and
  the `resume` the app had). The next start joined that file again as the same client
  (`collab.recoverFile`) and put the difference on top "as one edit", only when nothing changed on the
  server meanwhile; otherwise it opened the copy beside the file ("(recovered copy)"). A file joined by
  a link, or one of the account's in the browser, had only the copy opened as an unsaved document.
- **The session ended or couldn't go on** (`Failed`, the tab stays). "Try again" (`collab.reconnect`)
  joins again in the same tab, **as the same client when the server still knows it**, and merges what
  changed in the tab since the session was lost into what the server has now with the three-way merge of
  `crates/collab/src/merge.rs` (`live_merge_offline_work`): base = the server's state when the session
  stopped, one side = the tab, the other = the server now. What merges is described below. What doesn't
  (the same thing changed both ways, or layers the new client can't make) leaves the server's version as
  it is and opens **your whole version beside it, unsaved, as "<name> (offline copy)"**, so nothing is
  lost.

### What a copy can be

A copy is three things (`crates/engine/src/sharing/replica.rs`), written as one blob so they always
belong together:

1. **`base`**: the file as the server last confirmed it (`Client::confirmed`), the common ancestor for a
   later merge;
2. **`local`**: the file as it is here, only when it differs from `base` (the edits not yet confirmed);
3. **`who`**: the client the app was in the file's session: session id, client id, last sequence number
   and the secret the server gave that client id. The secret proves "this is the same client". It is
   no credential of the account: with it, and without the account's access token, nobody gets into the
   file.

The *operations* are not stored: they are recomputed. The difference between `base` and `local` is
exactly the app's unconfirmed work (`reissbrett_collab::diff`), and the three-way merge turns it into one
batch. What is lost against the in-memory queue is only the **grouping into undo steps** and the order
of the individual batches; the result is the same document.

### What the server does when a client comes back with old state

The same as for any reconnect: **resume** when the session id matches, the client id is one the server
issued (it remembers 65 536) and the secret fits; the catch-up is a delta while the log reaches back to
the client's last sequence number and the whole document when it doesn't. A client the server no longer
knows joins **as new**: it gets a new client id and the whole document. The app's own layers are in the
old client's id space (`client << 32 | counter`), and the server refuses a new layer whose id is not in
the sender's space, so **layers created offline can only be sent by the client that made them**. That is
why a copy holds `who`, and why a file opened from its copy sets the document's client id to it
(`Document::set_client_id`) before anything is edited: layers made after reopening are in the same space.

### Do two devices of the same account merge without anyone choosing?

Yes for different layers, different properties and different items of a list; and where they can't, they
**never lose an edit silently** except in one case below. Each device has its own client id (and its own
copy), so the server sees two people. The rules, as measured by `unified_files_tests` against the real
server:

| What both did while apart | What happens |
|---|---|
| Different layers; different properties of one layer; new layers on both sides | Both are in the file afterwards, the same on both devices. |
| Different items of one list (fills, strokes, effects, grids, exports, prototype interactions) | A device that **opens its copy** merges them item by item (the three-way merge). A device whose session **stayed open** replaces the list as one value (see next row). |
| **The same property** changed on both | Decided by **who reaches the server first**. *Session stayed open* (the connection dropped and came back): both batches are ordered by the server, **the one ordered last wins, the other is overwritten**, no copy is made. *Copy opened after a restart*, when the other device's edit is already on the server at the welcome: the server's value is kept and the whole local version opens beside it as "(offline copy)". *Both welcome at the same moment*: the last ordered wins, as in the first row. |
| A layer deleted on one side, edited (or filled with layers) on the other | An open session: the edit is refused by the server (a notice says so). A copy opened after a restart: a conflict, the server's side kept, the local version beside it as "(offline copy)". |
| Layers created offline, and the server no longer knows the client (its data was reset, or 65 536 other clients came since) | They can't be sent: nothing is dropped, the whole local version opens beside the file as "(offline copy)" and a message says why. |
| Text of one layer typed on both | One whole value wins (the text is one property). |

So "since there is only one account, conflicts can't really arise" holds for the usual case (one person
on one device at a time, or on two devices editing different things) and is **not guaranteed** when the
same account edits the same property on two devices while one is offline: then one edit is overwritten
(an open session) or set aside as an offline copy (a restart). The app says so when it sets a version
aside; for the overwritten case it can't know, so the documentation does.

## The one list

- **Home** shows **Your files** only (plus Templates): no Recents, no Online. Each row: the name, its
  size, when it changed, and how it stands, in words and with a mark (the mark is never the only sign):
  **Synced**, **Syncing…**, **Offline**, **Changes waiting to be sent** (this computer has work the
  server doesn't, and the file isn't open), **Not uploaded yet** (made here without the server).
- **New file** makes a file on the server and opens it; without the server it makes a file here, which
  is uploaded as a new file as soon as the server answers again (the tab becomes that file).
- **Import a file from this computer…** (File ▸ Open, drops on Home) opens a `.figcraft`, `.fig`,
  `.sketch`, `.jam`, `.penpot`, `.svg` or image file as any file is, uploads it to the account as a new
  file, and the tab goes on as that file. The file on disk is not changed. Without the server it is kept
  here and uploaded later.
- **Open, Rename, Delete** (with a confirmation; deleting also removes the copy here).
- **Save** says "Saved to your account as you work"; offline, "Saved on this computer: it is sent to your
  account when you reconnect"; a draft, "Saved on this computer: it goes to your account when you are
  back online". **Save a copy…** (File ▸ Save as, in this mode) writes a `.figcraft` file to this
  computer without changing the tab (`file.saveCopy`).
- **Offline.** The list kept from the last time the server answered shows, greyed, with "Offline — changes
  are kept and sent when you reconnect" and the time of the list (a polite live region; so is the strip
  over an open file that lost its server, and every toast). A file that was never opened here is
  not available offline and says "Not on this computer yet". A copy opens at once (the tab is there
  before the server answers) and the session joins as the client the app was, trying again with growing
  pauses for as long as the app runs.
- **Sign out** keeps the copies, so signing in again is instant, and says how many files still hold
  changes. **Sign out and remove local copies…** is a second, explicit step with its own confirmation;
  files that hold changes the server doesn't have are named and removing them needs a third yes
  (`discardUnsent`), never silently.

## Where the copies live

`<settings folder>/replicas/<hash of the server address>/<account id>/<file id>/{meta.json, data.bin}`
and `…/<account id>/list.json` (the list as the server last gave it). Folders are readable by their owner
only on Unix; Windows keeps the settings folder to your profile. Every file is written whole through a
temporary file and a rename. `meta.json` is small (name, last opened, last synced, whether the copy holds
changes the server doesn't) and is what lists and evictions read; `data.bin` is the blob above. A copy is
written when its file changes, at most every three seconds, on a thread of its own, and again when the app
quits and before signing out. A copy that holds changes says so (`meta.json`
first) before its content is written; one that doesn't says so after: the note never promises more than
the copy has. The app **never writes the password or any token** there (a test checks the bytes), and the
sign-in itself stays in `account.json` as before. A file kept this way is **not also written as a recovery
copy** (`Recovery/`): after a crash its copy here is what comes back, as the file, when it is opened,
not as a second, unsaved document. Closing a tab writes its copy first; closing or quitting with work the
server hasn't got asks the unsaved-changes question as for any file, and "Don't save" still leaves the
copy (the file then shows "Changes waiting to be sent").

**Eviction rule.** At sign-in and at start, copies are removed when they were not opened for **90 days**,
when there are more than **200** per account (the ones opened longest ago first), or when they take more
than **4 GiB** together (same order). **Never evicted:** a copy that holds changes the server doesn't
have, a draft, a file that is open. A copy of a file the account no longer has is removed at the next
list, unless it holds changes (those wait, and are listed as a problem when signing out).

## Commands (everything the window does)

`account.files.list | create | open | rename | delete` (as in the browser; on the desktop `list` answers
from the kept list when the server can't be reached: `online: false`), `account.files.import {path | data,
name | tab: true}`, `account.sync.status` (how each file stands; no network), `account.sync.run` (upload
the files made without the server), `account.disconnect {removeLocalCopies?, confirm?, discardUnsent?}`,
`file.saveCopy {path}`. See [`mcp.md`](mcp.md#server-account) and [`control-protocol.md`](control-protocol.md).

## What is not built, and what a person should know

- A copy is made when a file is **opened** while connected; there is no background download of every
  file of the account. A file never opened here is listed but can't be opened offline.
- A closed file whose copy holds unsent changes **is not sent until it is opened** with the server
  there (the app has no hidden sessions); it shows "Changes waiting to be sent". Open it to send.
- Version history and branches are not part of a copy (branches sync through the session as before).
- If the server removed a file while this computer held changes to it, the copy stays (it is never
  evicted), the file is no longer in the list, and signing out and removing copies names it.
- The merge rules above are the protocol's: the same property edited on two devices apart is not
  resolved by anyone.
