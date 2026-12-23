# laravel-chat

Conversations for [Laravel Rust](https://github.com/laravel/rust-framework): threads with their own members, messages a client can retry safely, replies, files, reactions, editing and deleting your own, read cursors with a quiet "seen", and catching up by a number that only grows, on any number of servers.

## Why

Support desks, team chat, marketplaces and family apps all need the same conversation layer, and it has to survive phones on flaky networks and several servers writing one thread at once. This package is that layer as Laravel-style models and events. With the `organization` feature each [laravel-organization](https://crates.io/crates/laravel-organization) organization has threads of its own, with bodies and files sealed with its key.

## Installation

Requires Rust 1.99 or newer and `laravel-rust` 0.4.0, on SQLite, PostgreSQL or MySQL. 0.1 stays on `laravel-rust` `=0.4.0` and laravel-organization 0.4 for now. `laravel new` scaffolds a `laravel-rust` 0.5 app now: pin it to 0.4.0, which laravel-organization 0.4 needs too (the 0.5 template builds on 0.4.0 unchanged):

```toml
laravel-rust = { version = "=0.4.0", features = ["database-postgres"] }
```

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
# async fn example(providers: &mut laravel::foundation::Providers, sam: User, alex: User, rose: User, photo: Vec<u8>, client_id: laravel::str::Uuid, id: laravel::str::Uuid) -> laravel::Result<()> {
// Setup: src/app.rs and src/models/user.rs
providers.add(ChatServiceProvider::new().broadcast());       // hints on private-user.{id}
impl HasConversations for User {}                            // any key: i64, u64, Uuid, String

// Threads with their own members
let thread = Thread::create().name("Parents").by(&sam).members([&alex]).await?;
thread.add_member(&rose).await?;                             // caught up: the history isn't unread
let inbox = alex.threads().limit(50).await?;                 // the latest active first
let thread = alex.threads().find_or_fail(id).await?;         // a route's start: a 404 for others

// Messages: the client's ID makes a retry send it once
let mut message = thread.send(&sam, "Pick-up at 3?").id(client_id).await?;
thread.send(&alex, "Yes").reply_to(&message).attach(Attachment::make("map.jpg", "image/jpeg", photo)).await?;
message.edit(&sam, "Pick-up at 3:30?").await?;               // a member's own, by default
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
- **Reading:** [History and catching up](#history-and-catching-up) · [Reading in a route](#reading-in-a-route) · [Read cursors and seen](#read-cursors-and-seen)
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
- The package has no routes: an application writes its own, and authorizes them (who may open a thread, who may add members). A route that reads a thread starts from its user, `user.threads().find_or_fail(id)`, so anyone else gets a `404`: see [Reading in a route](#reading-in-a-route).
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
let mut found = alex.threads().find_or_fail(id).await?;   // Alex's, or a 404
found.rename(&alex, "Pick-ups").await?;         // a member's change, hinted as chat.thread.updated
found.update_meta(&alex, serde_json::json!({ "kind": "family" })).await?;
# Ok(()) }
```

- `user.threads()` lists a participant's threads, the latest active first (by its last message, or when it was made): await it, or narrow it with `.limit(50)`, `.paginate(25)`, `.find(id)` and `.find_or_fail(id)`. Threads it left, or was taken out of, aren't among them.
- `Thread::find_in_organization(id)` finds a thread whoever asks, for jobs and admin screens; a route finds it through its user.
- The same `.id(..)` from the same creator returns the thread made first, from any server; from anyone else it's `Error::IdTaken`, a `409`. Name the creator with `.by(..)` whenever a client sends the ID: without a creator, the ID returns whichever thread was made with it and none. `.id(..)` takes an `Option` too, as a form's optional field is: `None` makes a new UUIDv7.
- The name is sealed, as bodies are. `meta` is the application's own JSON, such as what a support thread is about, stored as given so a report can query it: keep private text out of it.
- A member renames a thread with `thread.rename(&by, name)` and replaces its `meta` with `thread.update_meta(&by, meta)`; anyone else gets `Error::NotAMember`. Like a membership change, neither takes a `seq`, as no message changed: the hint `chat.thread.updated` tells the members to read the thread again.
- A member added later starts caught up: the messages sent before aren't unread for them, and they count among those who've read them in `seen()` and `seen_by()`. For a member who should find the history unread, as if they'd been there from the start, add them with `thread.add_member(&kim).with_history_unread()`: a new member's cursor starts at `0`, and one brought back keeps the cursor they left with. Either way, a member reads the whole history.
- Members can be any models, and the package doesn't check them against anything: a route that adds one checks that the user may add them, and with the `organization` feature, that they belong to the organization.
- A thread isn't deleted: take its members out to close it. With the `organization` feature, a purge deletes an organization's threads with the rest.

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
- **Members only:** a sender who isn't a member now, or never was, gets `Error::NotAMember`, a `403`, before any file is written or any retry read back. A message needs a body or a file, else `Error::EmptyMessage`, a `422`; a message of files alone, sent with `""`, has no body (`None`, `null` in JSON).
- `.id(..)` and `.reply_to(..)` take an `Option` too, so a form's optional fields go straight in: `thread.send(&me, body).id(input.id).reply_to(input.reply_to)`.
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
let photo = message.attachments[0].download().await?;   // for a route to return
# Ok(()) }
```

- `Attachment::upload` takes the name the device sent and the type the bytes show, which is `text/html` for a page. Validate uploads first (size, type, voice-note length): the package stores what it's given.
- Files keep the order they were attached in. Their paths are `chat/{thread}/{uuid}`, never the sent name, and their names are sealed, as bodies are; their types, sizes and `meta` are stored as given.
- Serve them with `attachment.download()`, from a route that found the thread through its user, as [Reading in a route](#reading-in-a-route) shows: it sends the file as a download, as its type only for an image, audio or a video, with `X-Content-Type-Options: nosniff`, so a page or an SVG someone sent never runs as one of yours; an `<img>` or `<audio>` still shows it. `attachment.contents()` reads the bytes, opened.

## Editing and deleting

Only a member of the thread edits or deletes in it, and by default only a message's author may; an application lets other members through its model.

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

- Someone who isn't a member now, the author too once they're taken out, gets `Error::NotAMember`, a `403`, before the hooks run: a moderator moderates the threads they're in. A member the hook refuses gets `Error::NotAllowed`, a `403`. `can_edit_message` is the other hook.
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

A reaction is 1 to 64 bytes, an emoji or a short name such as `thumbsup`, from a member, compared as written. A member leaves at most 20 different reactions on a message, else `Error::TooManyReactions`, a `422`, as every read of the message brings them. Reactions are stored as given and the events carry them: escape them when you show them, as any text.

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
- Messages come with their `attachments` and `reactions`, bodies opened. `thread.message(id)` and `thread.last_message()` read one; `Message::find_in_organization(id)`, like `Thread::find_in_organization`, reads one whoever asks, for jobs.

### Reading in a route

Every read starts from the user, so someone who isn't a member, or was taken out, reads nothing: not the thread, its messages, its members or its files. `Thread::find_in_organization` and `Message::find_in_organization` are for jobs: their names say they don't ask who's reading.

```rust,no_run
# use laravel::http::Download;
# use laravel::str::Uuid;
# use laravel_chat::prelude::*;
async fn changes(user: impl HasConversations, thread: Uuid, since: i64) -> laravel::Result<Vec<Message>> {
    let thread = user.threads().find_or_fail(thread).await?;    // a 404 for anyone else
    thread.messages().since(since).limit(100).get().await
}

async fn file(user: impl HasConversations, thread: Uuid, message: Uuid, file: usize) -> laravel::Result<Download> {
    let thread = user.threads().find_or_fail(thread).await?;
    let message = thread.message(message).await?.ok_or_else(|| laravel::abort(404))?;
    message.attachments.get(file).ok_or_else(|| laravel::abort(404))?.download().await
}
```

### Refusals in a response

A refusal answers with its status and a short message for the user, never the package's internals. To a JSON request, `ChatServiceProvider` renders it with a code to match on:

```json
{ "message": "Not a member of this thread", "code": "chat.not_a_member" }
```

With `APP_DEBUG` on, the body also has a `"hint"` for the developer, naming keys and saying what to do next, such as `user 42 isn't a member of thread 0193…: add them with thread.add_member(..) first`; `error.hint()` gives it too. A page shows the status's reason, or a `403`'s message. An application's own `errors.render::<laravel_chat::Error>(..)` in `with_errors` replaces this. [`docs/api.md`](docs/api.md#error) lists every code.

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

A `Participant`'s `read_seq` isn't serialized, so a route can return `thread.members()` without telling one member how far another has read. A member's own cursor is `thread.member(&me).await?.map(|me| me.read_seq)`, for "jump to the first unread".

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

- A hint is `{"thread": "<uuid>", "seq": 12, "message": "<uuid>"}`, with `"organization": "<slug>"` under the `organization` feature. Its name says what changed: `chat.message.sent`, `.edited`, `.deleted`, `chat.reaction.added`, `.removed`, `chat.thread.created`, `.updated`, `.read`, `chat.member.added`, `.removed`.
- The hint goes to the thread's members when it's written, so taking someone out of a thread stops their hints at once; `chat.member.removed` reaches them too. `chat.thread.read` carries the thread's `seq`, not who read it.
- Hints are nudges: one can be lost, as a socket drops or a publish fails, so a client always catches up with `since(..)`.
- Broadcasts go through the queue, after the transaction commits, as the framework delivers them; set `BROADCAST_QUEUE_CONNECTION` to a Redis queue for hints without the database queue's poll.
- A key that can't be part of a channel name (ASCII letters, digits and `_-=@,.;`), as an email with a `+`, fails the write that would add it, a `500` whose message for the log says so, so it never joins a thread: name such channels with `broadcast_to`. A channel route's `{id}` is one segment between dots, so a key with a dot, as most emails, needs `broadcast_to` too, with a name no two keys share, such as `format!("customer.{}", member.participant_id.replace('=', "=3D").replace('.', "=2E"))`; the channel route encodes the user's key the same way to compare it.

#### Participants inside an organization, on tokens

When the participant is a model of the organization, such as a family's `Person`, and phones sign in with tokens (laravel-sanctum), two things differ from the web example above:

- Echo's `/broadcasting/auth` is in the web group, with sessions. Route the channels again in the API group, behind the token guard: `let mut channels = Channels::default(); routes::channels::routes(&mut channels); route.post("/broadcasting/auth", channels).middleware(authenticate::<User>());`, and point Echo's `authEndpoint` at `/api/broadcasting/auth`.
- The authorization request runs in no organization, so the channel handler looks the person up across them, and compares the user:

```rust,no_run
# #[cfg(feature = "organization")]
# mod example {
# use laravel::prelude::*;
# use laravel::str::Uuid;
# use laravel_organization::prelude::*;
# use laravel_organization::rls;
# #[laravel::model::model] #[derive(laravel::auth::Authenticatable)] pub struct User { pub id: i64, #[serde(skip)] pub password: laravel::hash::PasswordHash, #[serde(skip)] pub remember_token: Option<laravel::auth::RememberToken> }
# #[belongs_to_organization] #[laravel::model::model(table = "people")] pub struct Person { pub id: Uuid, pub organization_id: i64, pub user_id: i64 }
// src/routes/channels.rs: channel.private("person.{id}", own_person)
async fn own_person(Params(id): Params<Uuid>, user: Authenticated<User>) -> laravel::Result<bool> {
    let person = rls::bypass(|| Person::without_organization_scope().filter(Person::id.eq(id)).first()).await?;
    Ok(person.is_some_and(|person| person.user_id == user.id))
}
# }
```

In tests, `/broadcasting/auth` needs a connection that can sign: with the tests' `BROADCAST_CONNECTION=discard`, the framework answers every channel with a `403` and never runs the handler, so a channel test sets `BROADCAST_CONNECTION=reverb` and dummy `REVERB_APP_ID`, `REVERB_APP_KEY` and `REVERB_APP_SECRET`.

## Events

Each change dispatches an event with IDs alone, and a reaction's emoji, safe to queue, for pushes, search indexing or audit:

| Event | When | Fields besides `organization_id` and `thread_id` |
| --- | --- | --- |
| `ThreadCreated` | A thread was made | — |
| `ThreadUpdated` | A member renamed it or changed its `meta` | `updated_by_type`, `updated_by_id` |
| `MemberAdded`, `MemberRemoved` | Someone joined, came back, left or was removed | `participant_type`, `participant_id` |
| `MessageSent` | A message was sent, once per ID | `message_id`, `seq`, `author_type`, `author_id`, `reply_to_id` |
| `MessageEdited` | A body changed | `message_id`, `seq`, `editor_type`, `editor_id` |
| `MessageDeleted` | A message was deleted | `message_id`, `seq`, `deleted_by_type`, `deleted_by_id` |
| `ReactionAdded`, `ReactionRemoved` | A reaction came or went | `message_id`, `seq`, `participant_type`, `participant_id`, `emoji` |
| `ThreadRead` | A read cursor moved forward | `participant_type`, `participant_id`, `read_seq` |

```rust,no_run
# #[cfg(feature = "organization")]
# mod example {
use laravel::event::{Event, listener};
use laravel_chat::Message;
use laravel_chat::events::{InThreadOrganization, MessageSent};

pub struct PushNewMessage;

#[listener(queued)]
impl PushNewMessage {
    // The `organization` feature's: the job runs in the thread's organization...
    fn middleware(event: &MessageSent) -> InThreadOrganization {
        InThreadOrganization(event.organization_id)
    }

    async fn handle(event: Event<MessageSent>) -> laravel::Result<()> {
        // Loaded in the job, so its text never sits in the queue...
        let message = Message::find_in_organization(event.message_id).await?;
        Ok(())
    }
}
# }
```

They're in `laravel_chat::events`. Inside a transaction they wait for its commit, as the framework's events do.

- Without the `organization` feature, leave `middleware` out.
- With it, use `InThreadOrganization`, not laravel-organization's `InOrganization`: an event dispatched inside `organization.execute(..)`, as a scheduled command's message is, reaches its queued listeners without the organization, as laravel-rust 0.4 runs after-commit work in a task of its own, outside `execute`. `InThreadOrganization` takes the organization from the event, wherever it was dispatched, and fails the job for good once the organization is trashed, deleted or suspended.

## Organizations

With the `organization` feature, each laravel-organization `Organization` has threads of its own, and bodies and files are sealed with its key.

```toml
laravel-chat = { version = "0.1", features = ["organization"] }
```

- **Chat runs in an organization:** a request behind `IdentifyOrganization`, a job with `InOrganization` (a chat event's queued listener with `InThreadOrganization`, as [Events](#events) shows), or `organization.execute(..)`. Outside one, every call fails with `NoCurrentOrganization`, so nothing is written without one. Another organization's thread is `Error::ThreadNotFound`, and its IDs are `Error::IdTaken`, without saying whose.
- **Sealed:** bodies and the names of threads and files with `laravel_organization::encrypter()`, and files with `storage().encrypted()`, under `organizations/{id}/chat/`. A purge destroys the key and deletes the rows and the files on the default disk, so what was sealed can't be read again; delete those on another `CHAT_DISK` in an `OrganizationPurged` listener. This is encryption at rest that the server can read, not end-to-end.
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

- **Exports** open what's sealed with `.decrypting(..)`: `acme.export().decrypting(MessageRow::body).decrypting(ThreadRow::name).decrypting(Attachment::name).with_files().await?`. A file is `files/chat/{thread}/{attachment id}` in the zip, when it's on the default disk.
- Thread and attachment `meta`, file types and sizes, reactions, and who wrote what when are stored as given.

## Many servers

Every change to a thread locks its row, so its changes are numbered one at a time whichever server makes them, a retry that waited behind its first try finds the message there, and a member taken out can't slip a change in after. On PostgreSQL and MySQL that's `SELECT .. FOR UPDATE`; SQLite takes its write lock when the transaction begins. Deadlock victims are retried up to five times. On MySQL the tables compare text as it's written (`utf8mb4_0900_bin`), not as its default collation does, so the keys `Kim` and `kim` are two members. CI runs the suite on SQLite, PostgreSQL 16 (as a role without `BYPASSRLS`) and MySQL 8.4, with tests that race sends, reactions and creates from four servers at once.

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
- **`unread_count` is a query per thread:** page an inbox with `user.threads().limit(..)` or `.paginate(..)`, and count a page at a time.
- **Tombstones stay** for good, so a client that was away for a year still catches up.
- **A server that stops** between writing a message's files and its row leaves the files unnamed on the disk, until a purge with the `organization` feature.
- **Without the `organization` feature,** bodies and names are sealed with `APP_KEY`: rotate it with the old key in `APP_PREVIOUS_KEYS`, and keep it there. Files are stored as given, so use a disk that encrypts them, such as S3 with SSE-KMS.
- **No limits but reactions:** a body, a file, the files of a message and the members of a thread are as big as your routes let them be.
- **Threads aren't deleted,** outside an organization's purge: take the members out to close one.

## License

MIT
