# Changelog

## Unreleased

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
