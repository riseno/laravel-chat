# laravel-chat

Conversations for [Laravel Rust](https://github.com/laravel/rust-framework): threads with their own members, messages a client can retry safely, replies, files, reactions, editing and deleting your own, read cursors with a quiet "seen", and catching up by a number that only grows, on any number of servers.

## Why

Support desks, team chat, marketplaces and family apps all need the same conversation layer, and it has to survive phones on flaky networks and several servers writing one thread at once. This package is that layer as Laravel-style models and events. With the `organization` feature each [laravel-organization](https://crates.io/crates/laravel-organization) organization has threads of its own, with bodies and files sealed with its key.

## Installation

Requires Rust 1.99 or newer and `laravel-rust` 0.4.0, on SQLite, PostgreSQL or MySQL.

```toml
[dependencies]
laravel-chat = "0.1"
# laravel-chat = { version = "0.1", features = ["organization"] }   # laravel-organization 0.4
```

Then register the provider and run `migrate`: see [Setup](#setup).

## At a glance

```rust,no_run
# use laravel_chat::prelude::*;
# #[laravel::model::model] pub struct User { pub id: u64 }
# async fn example(providers: &mut laravel::foundation::Providers, sam: User, alex: User, rose: User, photo: Vec<u8>, client_id: laravel::str::Uuid) -> laravel::Result<()> {
// Setup: src/app.rs and src/models/user.rs
providers.add(ChatServiceProvider::new().broadcast());       // hints on private-user.{id}
impl HasConversations for User {}                            // any key: i64, u64, Uuid, String

// Threads with their own members
let thread = Thread::create().name("Parents").by(&sam).members([&alex]).await?;
thread.add_member(&rose).await?;
let threads = alex.threads().await?;                         // the latest active first

// Messages: the client's ID makes a retry send it once
let mut message = thread.send(&sam, "Pick-up at 3?").id(client_id).await?;
thread.send(&alex, "Yes").reply_to(&message).attach(Attachment::make("map.jpg", "image/jpeg", photo)).await?;
message.edit(&sam, "Pick-up at 3:30?").await?;               // the author's own, by default
message.react(&alex, "👍").await?;
message.delete(&sam).await?;                                 // a tombstone stays

// Reading: history, catching up by seq, read cursors
let newest = thread.messages().latest().limit(50).get().await?;
let changed = thread.messages().since(120).get().await?;    // every change after seq 120
thread.mark_read(&alex, newest[0].seq).await?;
let unread = thread.unread_count(&rose).await?;
let seen = newest[0].seen().await?;                          // everyone else read it; never who
# Ok(()) }
```

[`docs/api.md`](docs/api.md) lists every public type, method, event, error and table.

## Contents

- **Start:** [Setup](#setup) · [Threads and members](#threads-and-members) · [Sending](#sending) · [Files](#files)
- **Changing messages:** [Editing and deleting](#editing-and-deleting) · [Reactions](#reactions)
- **Reading:** [History and catching up](#history-and-catching-up) · [Read cursors and seen](#read-cursors-and-seen)
- **Live:** [Hints over Reverb](#hints-over-reverb) · [Events](#events)
- **Reference:** [Organizations](#organizations) · [Many servers](#many-servers) · [Testing](#testing) · [Limits](#limits)

## Setup

Register the provider, mark the models that chat, and migrate.

```rust,no_run
# use laravel::Application;
// src/app.rs
Application::configure().with_providers(|providers| {
    providers.add(laravel_chat::ChatServiceProvider::new());
});
```

```rust,no_run
// src/models/user.rs
# #[laravel::model::model] pub struct User { pub id: u64 }
impl laravel_chat::HasConversations for User {}
```

```shell
laravel migrate
```

- The provider adds the `chat_threads`, `chat_participants`, `chat_messages`, `chat_reactions` and `chat_attachments` tables, in migrations named `0001_01_05_*`, so they run before the application's own.
- Any `#[model]` can take part, with any key: users, support agents with UUID keys, customers keyed by email, bots. A thread knows each by its model's morph name and its key as text, so user 42 is `user` `42` in the rows and in JSON.
- The package has no routes: an application writes its own, and authorizes them (who may open a thread, who may add members).
- `use laravel_chat::prelude::*;` brings the types into scope. `CHAT_DISK` names the disk files go to; it's the default disk without it.

## Threads and members

A thread has its own member list, so two parents can have a thread without the caregivers.

```rust,no_run
# use laravel_chat::prelude::*;
# async fn example<U: HasConversations>(sam: U, alex: U, rose: U, id: laravel::str::Uuid) -> laravel::Result<()> {
let thread = Thread::create()
    .id(id)                                     // optional: the client's UUID, so a retry makes one
    .name("Parents")
    .meta(serde_json::json!({ "kind": "private" }))
    .by(&sam)                                   // the creator, and a member
    .members([&alex])
    .await?;

thread.add_member(&rose).await?;                // or brings her back
thread.remove_member(&rose).await?;             // her messages stay
let members = thread.members().await?;          // Vec<Participant>, in the order they joined
let yes = thread.has_member(&alex).await?;
let found = Thread::find(id).await?;            // or Thread::find_or_fail(id), a 404
# Ok(()) }
```

- `user.threads()` lists a participant's threads, the latest active first (by its last message, or when it was made).
- The same `.id(..)` from the same creator returns the thread made first, from any server; from anyone else it's `Error::IdTaken`, a `409`.
- `meta` is the application's own JSON, such as what a support thread is about. It isn't sealed.

## Sending

`thread.send(by, body)` starts a message from a member; awaiting it sends it.

```rust,no_run
# use laravel_chat::prelude::*;
# async fn example<U: HasConversations>(thread: Thread, sam: U, alex: U, client_id: laravel::str::Uuid) -> laravel::Result<()> {
let question = thread.send(&sam, "Pick-up at 3?").id(client_id).await?;
let answer = thread.send(&alex, "Yes").reply_to(&question).await?;
# Ok(()) }
```

- **Retries are safe.** A phone makes a UUID for each message and sends it with `.id(..)`: the same ID from the same author in the same thread returns the message sent first, on any server, with no second `seq` or event. The same ID from someone else, or in another thread, is `Error::IdTaken`. Without `.id(..)`, a message gets a new UUIDv7.
- **Members only:** a sender who isn't a member gets `Error::NotAMember`, a `403`. A message needs a body or a file, else `Error::EmptyMessage`, a `422`.
- **Replies** name a message of the same thread, by `&message` or its ID; another thread's is `Error::ReplyElsewhere`.
- Sending moves the author's read cursor to their message, and makes the thread the latest active.

## Files

Attach photos, voice notes and documents; they're written to `CHAT_DISK` before the message is.

```rust,no_run
# use laravel_chat::prelude::*;
# async fn example<U: HasConversations>(thread: Thread, sam: U, photo: Vec<u8>, voice: laravel::http::UploadedFile) -> laravel::Result<()> {
let message = thread
    .send(&sam, "Transcript: running late")
    .attach(Attachment::make("photo.jpg", "image/jpeg", photo))
    .attach(Attachment::upload(&voice).await?.meta(serde_json::json!({ "duration_ms": 4200 })))
    .await?;

let bytes = message.attachments[0].contents().await?;   // opened, for your own download route
# Ok(()) }
```

- `Attachment::upload` takes the name the device sent and the type the bytes show. Validate uploads first (size, type, voice-note length): the package stores what it's given.
- Files keep the order they were attached in. Their paths are `chat/{thread}/{uuid}`, never the sent name.
- Serve them through a route of yours that checks membership, as with any private file; with the `organization` feature they're sealed, so the disk can't serve them itself.

## Editing and deleting

By default only a message's author may edit or delete it; an application lets others through its model.

```rust,no_run
# use laravel_chat::prelude::*;
# async fn example<U: HasConversations>(mut message: Message, sam: U) -> laravel::Result<()> {
message.edit(&sam, "Pick-up at 3:30?").await?;     // edited_at is set; no history is kept
message.delete(&sam).await?;                      // for everyone
assert!(message.is_deleted() && message.body.is_none());
# Ok(()) }
```

```rust,no_run
# use laravel_chat::{HasConversations, Message};
# #[laravel::model::model] pub struct Agent { pub id: laravel::str::Uuid, pub moderator: bool }
impl HasConversations for Agent {
    async fn can_delete_message(&self, message: &Message) -> laravel::Result<bool> {
        Ok(self.moderator || message.is_by(self))
    }
}
```

- Someone else's edit or delete is `Error::NotAllowed`, a `403`. `can_edit_message` is the other hook.
- A delete removes the body, the files and the reactions, and keeps the row as a tombstone, so replies to it, and clients catching up, still know it. Deleting twice does nothing; editing or reacting to a deleted message is `Error::MessageDeleted`, a `409`.

## Reactions

One reaction per person, message and emoji.

```rust,no_run
# use laravel_chat::prelude::*;
# async fn example<U: HasConversations>(mut message: Message, alex: U) -> laravel::Result<()> {
message.react(&alex, "👍").await?;               // twice is still one
message.unreact(&alex, "👍").await?;
let mine = message.reactions.iter().any(|reaction| reaction.is_by(&alex));
# Ok(()) }
```

A reaction is 1 to 64 bytes, an emoji or a short name such as `thumbsup`, from a member.

## History and catching up

Every change to a thread, a send, an edit, a delete or a reaction, takes the thread's next `seq`. A message keeps its place (`seq`) and the number of its latest change (`changed_seq`).

```rust,no_run
# async fn example(thread: laravel_chat::Thread, cursor: i64) -> laravel::Result<()> {
let newest = thread.messages().latest().limit(50).get().await?;            // newest first
let older = thread.messages().before(newest[49].seq).limit(50).get().await?; // scrolling back
let changed = thread.messages().since(cursor).limit(100).get().await?;      // catching up
let page = thread.messages().latest().paginate(25).await?;                 // ?page=2, for admin screens
# Ok(()) }
```

- A client keeps the largest `changed_seq` it has seen (or the thread's `seq`) and asks for `since(it)` when it comes back or gets a hint: it gets each changed message once, in the order they changed, tombstones included, so it misses nothing.
- Messages come with their `attachments` and `reactions`, bodies opened. `thread.message(id)`, `thread.last_message()` and `Message::find(id)` read one.

## Read cursors and seen

Each member has a read cursor, a `seq`; reading takes no `seq` of its own, so it changes nothing others catch up on.

```rust,no_run
# use laravel_chat::prelude::*;
# async fn example<U: HasConversations>(thread: Thread, message: Message, alex: U) -> laravel::Result<()> {
thread.mark_read(&alex, message.seq).await?;     // forward only, up to the thread's seq
let unread = thread.unread_count(&alex).await?;   // others' messages after it, not deleted
let seen = message.seen().await?;                 // every other member has read it
let readers = message.seen_by().await?;           // who, for apps that show it
# Ok(()) }
```

`seen()` is the quiet "seen": true once every member but the author has read the message, and false while the author is alone. It never says who; in a thread of two, it can't help saying that the other one did.

## Hints over Reverb

With `.broadcast()`, every event is also a hint on each member's private channel: the thread, its `seq` and the message's ID, never text, so Reverb and the queue's job rows see IDs alone.

```rust,no_run
# use laravel::Application;
# use laravel_chat::ChatServiceProvider;
Application::configure().with_providers(|providers| {
    providers.add(ChatServiceProvider::new().broadcast());                  // private-user.42
    // or name the channel: .broadcast_to(|member| format!("App.Models.User.{}", member.participant_id))
});
```

```rust,no_run
# use laravel::broadcast::Channels;
# use laravel::prelude::*;
# #[laravel::model::model] #[derive(laravel::auth::Authenticatable)] pub struct User { pub id: u64, #[serde(skip)] pub password: laravel::hash::PasswordHash, #[serde(skip)] pub remember_token: Option<laravel::auth::RememberToken> }
// src/routes/channels.rs: each user's own channel, for them alone
pub fn routes(channel: &mut Channels) {
    channel.private("user.{id}", own);
}

async fn own(Params(id): Params<u64>, user: Authenticated<User>) -> bool {
    user.id == id
}
```

- A hint is `{"thread": "<uuid>", "seq": 12, "message": "<uuid>"}`, with `"organization": "<slug>"` under the `organization` feature. Its name says what changed: `chat.message.sent`, `.edited`, `.deleted`, `chat.reaction.added`, `.removed`, `chat.thread.created`, `.read`, `chat.member.added`, `.removed`.
- The hint goes to the thread's members when it's written, so taking someone out of a thread stops their hints at once; `chat.member.removed` reaches them too. `chat.thread.read` carries the thread's `seq`, not who read it.
- Hints are nudges: one can be lost, as a socket drops or a publish fails, so a client always catches up with `since(..)`.
- Broadcasts go through the queue, after the transaction commits, as the framework delivers them; set `BROADCAST_QUEUE_CONNECTION` to a Redis queue for hints without the database queue's poll.
- A key that can't be part of a channel name (ASCII letters, digits and `_-=@,.;`), as an email with a `+`, fails the write, saying so: name such channels with `broadcast_to`.

## Events

Each change dispatches an event with IDs alone, safe to queue, for pushes, search indexing or audit:

| Event | When | Fields besides `organization_id` and `thread_id` |
| --- | --- | --- |
| `ThreadCreated` | A thread was made | — |
| `MemberAdded`, `MemberRemoved` | Someone joined, came back, left or was removed | `participant_type`, `participant_id` |
| `MessageSent` | A message was sent, once per ID | `message_id`, `seq`, `author_type`, `author_id`, `reply_to_id` |
| `MessageEdited` | A body changed | `message_id`, `seq`, `editor_type`, `editor_id` |
| `MessageDeleted` | A message was deleted | `message_id`, `seq`, `deleted_by_type`, `deleted_by_id` |
| `ReactionAdded`, `ReactionRemoved` | A reaction came or went | `message_id`, `seq`, `participant_type`, `participant_id`, `emoji` |
| `ThreadRead` | A read cursor moved forward | `participant_type`, `participant_id`, `read_seq` |

```rust,no_run
# use laravel::event::{Event, listener};
# use laravel_chat::events::MessageSent;
#[listener(queued)]
pub async fn push_it(event: Event<MessageSent>) -> laravel::Result<()> {
    // Load the message by event.message_id in the job, so its text never sits in the queue...
    Ok(())
}
```

They're in `laravel_chat::events`. Inside a transaction they wait for its commit, as the framework's events do.

## Organizations

With the `organization` feature, each laravel-organization `Organization` has threads of its own, and bodies and files are sealed with its key.

```toml
laravel-chat = { version = "0.1", features = ["organization"] }
```

- **Chat runs in an organization:** a request behind `IdentifyOrganization`, a job with `InOrganization`, or `organization.execute(..)`. Outside one, every call fails with `NoCurrentOrganization`, so nothing is written without one. Another organization's thread is `Error::ThreadNotFound`, and its IDs are `Error::IdTaken`, without saying whose.
- **Sealed:** bodies with `laravel_organization::encrypter()` and files with `storage().encrypted()`, under `organizations/{id}/chat/`. A purge destroys the key and deletes the rows and the files on the default disk, so what was sealed can't be read again; delete those on another `CHAT_DISK` in an `OrganizationPurged` listener. This is encryption at rest that the server can read, not end-to-end.
- **Row-level security** on PostgreSQL: the tables are scoped, so turn it on for them in a migration of yours:

```rust,no_run
// database/migrations/2026_12_23_000000_secure_chat_tables.rs
# #[cfg(feature = "organization")]
pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
    for table in laravel_chat::TABLES {
        laravel_organization::rls::enable(tx, table).await?;
    }
    Ok(())
}
```

- **Exports** open the bodies with `.decrypting(MessageRow::body)`: `acme.export().decrypting(laravel_chat::MessageRow::body).with_files().await?`.
- Thread names, `meta` and attachment `meta` are stored as given: keep private text in message bodies.

## Many servers

Every change to a thread locks its row, so its changes are numbered one at a time whichever server makes them, and a retry that waited behind its first try finds the message there. On PostgreSQL and MySQL that's `SELECT .. FOR UPDATE`; SQLite takes its write lock when the transaction begins. Deadlock victims are retried up to five times. CI runs the suite on SQLite, PostgreSQL 16 (as a role without `BYPASSRLS`) and MySQL 8.4, with tests that race sends, reactions and creates from four servers at once.

## Testing

Use the framework's fakes: `broadcast::fake()` records hints, `event::fake()` the events, and `storage::fake("local")` keeps files in a temporary directory.

```rust,no_run
# use laravel_chat::prelude::*;
# async fn example<U: HasConversations>(thread: Thread, sam: U) -> laravel::Result<()> {
let broadcasts = laravel::broadcast::fake();
thread.send(&sam, "Hello").await?;
let sent = broadcasts.broadcast_named("chat.message.sent");
assert!(!sent[0].payload.to_string().contains("Hello"));
# Ok(()) }
```

The package's own tests run with `cargo test --features laravel/database-sqlite`; `--all-features` runs every one inside an organization, and `TEST_DATABASE_URL` points them at PostgreSQL or MySQL.

## Limits

- **No routes, typing indicators or presence:** the application writes its routes, and typing can go over Reverb's client events.
- **No edit history**, no threads within threads, no message search: with the `organization` feature bodies are sealed, so index them from `MessageSent` in a search engine of your own if you need one.
- **A participant's threads come all at once**, and `unread_count` is a query per thread: fine for a family or a team, slow for an inbox of thousands.
- **Tombstones stay** for good, so a client that was away for a year still catches up.
- **A server that stops** between writing a message's files and its row leaves the files unnamed on the disk.
- Without the `organization` feature, bodies and files are stored as given.

## License

MIT
