# Changelog

## 0.3.0

Released on 2026-12-27, for `laravel-rust` 0.7.0 and laravel-organization 0.6.

For `laravel-rust` 0.7.0, skipping 0.6. 0.2.x stays the line for `laravel-rust` 0.5.0. No migrations, and the package's API is unchanged: it built on 0.7.0 as it was.

- Requires `laravel-rust` 0.7.0 and, with the `organization` feature, laravel-organization 0.6.

### Upgrading

Move the application to `laravel-rust` 0.7.0 with its upgrade guide, its 0.6.0 section first, and laravel-organization 0.6, and set `laravel-chat = "0.3"`.

- Phones that sign in with laravel-sanctum tokens have to wait: it has no release for `laravel-rust` 0.7 yet.

## 0.2.0

Released on 2026-12-23, for `laravel-rust` 0.5.0 and laravel-organization 0.5.

For `laravel-rust` 0.5.0. 0.1.x stays the line for `laravel-rust` 0.4.0. No migrations.

- Requires `laravel-rust` 0.5.0 and, with the `organization` feature, laravel-organization 0.5.
- Chat's events run their listeners as they're dispatched (`#[event(at_dispatch)]`), inside the change's transaction. A queued listener's job is made then, in the thread's organization, and pushed once the transaction commits, so laravel-organization's `InOrganization` runs it in the thread's organization wherever the event was dispatched: inside `organization.execute(..)`, and inside another organization's `execute` within an outer transaction, whose commit ran a held listener in the outer organization.
- A listener that isn't queued now runs under the thread's lock, and its error undoes the change, where it came back as an `AfterCommitError` after the commit.
- `events::InThreadOrganization` is gone: laravel-organization's `InOrganization` does its work now.

### Upgrading

Move the application to `laravel-rust` 0.5.0 and laravel-organization 0.5 with their upgrade notes, and set `laravel-chat = "0.2"`.

- In a chat event's queued listener, replace `InThreadOrganization(event.organization_id)` with `laravel_organization::InOrganization`.
- Queue a listener that's slow, or that calls another service, as one that isn't queued holds the thread's lock while it runs.
- Writes after a dropped connection: laravel-rust 0.5 runs a write outside a transaction again when the connection drops. Chat's changes are in transactions, except `mark_read`'s, which only moves a cursor forward, so a repeat changes nothing; that read's `ThreadRead` may then not be dispatched.

## 0.1.0

Released on 2026-12-23, for `laravel-rust` 0.4.0 and laravel-organization 0.4.

The first version, for Laravel Rust 0.4, on SQLite, PostgreSQL and MySQL. The [README](README.md) shows each part and [docs/api.md](docs/api.md) lists every item.

- Threads with their own members (`Thread::create().by(..).members([..])`, `add_member`, `remove_member`), for any model with any key: `i64`, `u64`, `Uuid` or `String` (`HasConversations`).
- Messages a client can retry: `.id(uuid)` sends one message however often and wherever it's retried, and someone else's ID is refused. Replies, files (`Attachment::make`, `Attachment::upload`) and `meta`.
- Editing and deleting your own, with `can_edit_message` and `can_delete_message` for moderators; a delete leaves a tombstone. Reactions, one per member, message and emoji.
- A `seq` per thread that every change takes under the thread's lock, so `messages().since(n)` catches up from any number on any server; `before(n)`, `latest()`, `limit(n)` and `paginate(n)` for history.
- Read cursors (`mark_read`, `unread_count`), `seen_by()`, and the quiet `seen()`.
- Events for every change, safe to queue, and with `ChatServiceProvider::new().broadcast()` a hint on each member's private channel that carries IDs, never text.
- The `organization` feature: threads per laravel-organization organization, behind its guard and row-level security (`TABLES`), bodies and names sealed with its `encrypter()` and files with `storage().encrypted()`. Without it, bodies and names are sealed with `APP_KEY`.

### From the security review

- Routes start from the user: `user.threads().find_or_fail(id)` is a `404` for anyone who isn't a member now, so someone outside a thread, or taken out of it, reads nothing of it. `user.threads()` is a `Threads` builder with `.limit(n)`, `.paginate(n)`, `.find(id)` and `.find_or_fail(id)`; awaiting it lists them all, as before. `Thread::find` and `Message::find` stay, for jobs and admin screens.
- Editing and deleting need a current member, as sending, reacting and marking read do: `Error::NotAMember` before the `can_*` hooks run, so a member taken out can't rewrite or delete their messages.
- A send refuses a non-member before writing its files or reading a retry back.
- A member leaves at most 20 different reactions on a message (`Error::TooManyReactions`, a `422`).
- `attachment.download()` serves a file as a download with `nosniff`, as its type only for images, audio and video, so an HTML or SVG file never runs as one of the app's pages.
- Thread and file names are sealed as bodies are, and without the `organization` feature, bodies and names are sealed with `APP_KEY`.
- On MySQL the tables compare text as written (`utf8mb4_0900_bin`), so keys that differ only in case or accents are different members, and `Message::author` and `Participant::model` load the model whose key is exactly the stored one.

### From the dogfood test

- A refusal's response says what happened in a few words, such as `Thread not found`, never the package's internals: to a JSON request, `{"message": .., "code": "chat.thread_not_found"}`, with `Error::code()` stable to match on. The developer's hint, `Error::hint()`, is in the body while `APP_DEBUG` is on. A key that can't name a channel is a `500` whose message only the log sees.
- `members()` can go to a client as it is: a `Participant`'s `read_seq` isn't serialized, so no member learns how far another has read. `seen()` and `seen_by()` say that.
- `thread.rename(&by, name)` and `thread.update_meta(&by, meta)`, for members, hinted as `chat.thread.updated` (`events::ThreadUpdated`).
- A member added to a thread starts caught up: the history isn't unread for them. `thread.add_member(&kim).with_history_unread()` leaves it unread.
- A message of files alone has no body (`None`), not `""`.
- `.id(..)` and `.reply_to(..)` take an `Option` too, for a form's optional fields.
- `Thread::find` is `Thread::find_in_organization` and `Message::find` is `Message::find_in_organization`, so the names say they don't ask who's reading; `Thread::find_or_fail` is gone, so `user.threads().find_or_fail(id)` is the only one.
- With the `organization` feature, `events::InThreadOrganization(event.organization_id)` runs a chat event's queued listener in its organization, wherever the event was dispatched: inside `organization.execute(..)`, laravel-organization's `InOrganization` runs it in none.
- Docs: the queued listener under the `organization` feature, channel authorization for an organization's participants on tokens, testing channel authorization, late members, that threads aren't deleted outside a purge, that the row models aren't for writing, and pinning a `laravel new` app to `laravel-rust` 0.4.0.
