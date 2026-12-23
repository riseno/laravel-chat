# Changelog

## Unreleased

The first version, for Laravel Rust 0.4, on SQLite, PostgreSQL and MySQL. The [README](README.md) shows each part and [docs/api.md](docs/api.md) lists every item.

- Threads with their own members (`Thread::create().by(..).members([..])`, `add_member`, `remove_member`), for any model with any key: `i64`, `u64`, `Uuid` or `String` (`HasConversations`).
- Messages a client can retry: `.id(uuid)` sends one message however often and wherever it's retried, and someone else's ID is refused. Replies, files (`Attachment::make`, `Attachment::upload`) and `meta`.
- Editing and deleting your own, with `can_edit_message` and `can_delete_message` for moderators; a delete leaves a tombstone. Reactions, one per member, message and emoji.
- A `seq` per thread that every change takes under the thread's lock, so `messages().since(n)` catches up from any number on any server; `before(n)`, `latest()`, `limit(n)` and `paginate(n)` for history.
- Read cursors (`mark_read`, `unread_count`), `seen_by()`, and the quiet `seen()`.
- Events for every change, safe to queue, and with `ChatServiceProvider::new().broadcast()` a hint on each member's private channel that carries IDs, never text.
- The `organization` feature: threads per laravel-organization organization, behind its guard and row-level security (`TABLES`), bodies sealed with its `encrypter()` and files with `storage().encrypted()`.
