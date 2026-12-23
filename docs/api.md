# laravel-chat API reference

Every public item, by type. `P` is any model that implements `HasConversations`; `M` any `#[model]`. Async calls return `laravel::Result<..>`; the package's refusals are an [`Error`](#error) inside it.

## Setup

| Item | What it does |
| --- | --- |
| `ChatServiceProvider::new()` | Registers the `chat_*` migrations, and the JSON body of an [`Error`](#error). Broadcasting is off |
| `.broadcast()` | Each event is also a hint on every member's `private-{morph}.{key}` channel, as `private-user.42` |
| `.broadcast_to(\|member: &Participant\| -> String)` | Names each member's private channel, without `private-` |
| `ChatConfig { disk }` | `CHAT_DISK`: the disk files are written to, the default disk without it |
| `TABLES` | `["chat_threads", "chat_participants", "chat_messages", "chat_reactions", "chat_attachments"]`, for a migration of yours |
| `prelude::*` | `Attachment`, `ChatServiceProvider`, `Error`, `HasConversations`, `Message`, `Participant`, `Thread` |

Bodies and the names of threads and files are sealed: with the current organization's key under the `organization` feature, with `APP_KEY` without it.

## `HasConversations`

A model that takes part, with an empty `impl`. Its key may be `i64`, `u64`, `Uuid` or `String`: rows keep the model's morph name (`user`, or `#[model(morph = "..")]`) and its key as text.

| Method | Returns |
| --- | --- |
| `threads()` | [`Threads`](#threads): those it's a member of now, the latest active first; await it for `Vec<Thread>` |
| `can_edit_message(&Message)` | `bool`, by default whether it wrote the message. Override it for moderators. Asked of members only |
| `can_delete_message(&Message)` | The same, for deleting |

### `Threads`

| Method | Returns |
| --- | --- |
| `.limit(n)` | At most `n`; await it |
| `.find(id)` | `Option<Thread>`, while it's a member of the thread |
| `.find_or_fail(id)` | `Thread`, or `Error::ThreadNotFound` (`404`) for anyone not a member now: where a route starts |
| `.paginate(per_page)` | `laravel::pagination::Paginator<Thread>`, from the request's `page` |
| `.get()` | `Vec<Thread>`, as awaiting it does |

## `Thread`

Fields: `id: Uuid`, `name: Option<String>` (opened), `meta: Value`, `seq: i64` (its latest change when read), `created_by_type` and `created_by_id: Option<String>`, `active_at` (its last message, or when it was made), `created_at`, `updated_at`; `organization_id` isn't serialized.

| Method | Returns |
| --- | --- |
| `Thread::create()` | `PendingThread`; await it for the `Thread` |
| `Thread::find_in_organization(id)` | `Option<Thread>` in the current organization, whoever asks: for jobs and admin screens; a route uses `user.threads().find_or_fail(id)` |
| `send(&P, body)` | `PendingMessage`; await it for the `Message` |
| `messages()` | [`Messages`](#messages), oldest first |
| `message(id)` | `Option<Message>` of this thread |
| `last_message()` | `Option<Message>`, a tombstone if it was deleted |
| `members()` | `Vec<Participant>` now, in the order they joined |
| `member(&M)` | `Option<Participant>` while it's a member |
| `has_member(&M)` | `bool` |
| `add_member(&P)` | [`PendingMember`](#pendingmember); await it to add it, or bring it back; a member already is one. It starts caught up: earlier messages aren't unread for it |
| `remove_member(&P)` | Takes it out; its messages stay |
| `rename(&P, name)` | Renames it, for a member, sealed; reloads `self`. `ThreadUpdated`, no `seq` |
| `update_meta(&P, json)` | Replaces its `meta`, for a member, not sealed; reloads `self`. `ThreadUpdated`, no `seq` |
| `mark_read(&P, up_to)` | Moves its read cursor to `up_to`: forward only, no further than the thread's `seq`. `Error::NotAMember` for others |
| `unread_count(&M)` | `u64`: others' messages after its cursor, not deleted; `0` for someone who isn't a member |

### `PendingThread`

| Method | Sets |
| --- | --- |
| `.id(uuid)` | The client's ID, or an `Option` of it: the same one from the same creator returns the thread made first; from anyone else, `Error::IdTaken`. Without `.by(..)`, it returns the thread made with it and no creator |
| `.name(name)` | Its name, sealed |
| `.meta(json)` | The application's own details, not sealed |
| `.by(&P)` | Its creator, also a member |
| `.members([&a, &b])`, `.member(&P)` | Members, of one type per call |

### `PendingMember`

| Method | Sets |
| --- | --- |
| `.with_history_unread()` | Leaves the messages sent before it joined unread: a new member's cursor starts at `0`, one brought back keeps the cursor it left with |

## `Message`

Fields: `id: Uuid`, `thread_id`, `author_type`, `author_id`, `seq` (its place), `changed_seq` (its latest change), `reply_to_id: Option<Uuid>`, `body: Option<String>` (opened; `None` for files alone and once deleted), `attachments: Vec<Attachment>` (in order), `reactions: Vec<Reaction>`, `edited_at`, `deleted_at`, `created_at`, `updated_at`. `&Message` converts into `Option<Uuid>`, for `reply_to`.

| Method | Returns |
| --- | --- |
| `Message::find_in_organization(id)` | `Option<Message>` in the current organization, whoever asks: for jobs; a route uses `thread.message(id)` |
| `is_by(&M)` | `bool`: whether it wrote it |
| `is_deleted()` | `bool` |
| `author::<M>()` | `Option<M>` when its author is an `M` |
| `edit(&P, body)` | Changes the body, for a member when `can_edit_message` allows; `""` on a message with files is `None`; reloads `self` |
| `delete(&P)` | Deletes it for everyone, for a member when `can_delete_message` allows: body, files and reactions go, the row stays. A second delete does nothing |
| `react(&P, emoji)`, `unreact(&P, emoji)` | One reaction per member, message and emoji, 1 to 64 bytes; at most 20 per member and message |
| `seen_by()` | `Vec<Participant>`: members but the author who have read it |
| `seen()` | `bool`: every member but the author has read it; `false` while it's alone |

### `PendingMessage`

| Method | Sets |
| --- | --- |
| `.id(uuid)` | The client's ID, or an `Option` of it: the same one from the same author in the same thread returns the message sent first, on any server, while the author is a member; otherwise `Error::IdTaken` |
| `.reply_to(&message, uuid or Option)` | A message of the same thread, else `Error::ReplyElsewhere`; `None` replies to nothing |
| `.attach(PendingAttachment)` | A file; call it again for more |

### `Messages`

| Method | Narrows to |
| --- | --- |
| `.since(seq)` | Messages whose `changed_seq` is after `seq`, in the order they changed, tombstones included |
| `.before(seq)` | Messages before `seq`, newest first |
| `.latest()` | Newest first |
| `.limit(n)` | At most `n` |
| `.get()` | `Vec<Message>` |
| `.paginate(per_page)` | `laravel::pagination::Paginator<Message>`, from the request's `page` |

## `Attachment`

A model of `chat_attachments`. Fields: `id`, `message_id`, `name` (as sent, never a path; sealed in its row, opened in a `Message`), `content_type`, `size`, `meta: Value`, `created_at`; `disk`, `path` and `position` aren't serialized.

| Method | Returns |
| --- | --- |
| `Attachment::make(name, content_type, bytes)` | `PendingAttachment` |
| `Attachment::upload(&UploadedFile)` | `PendingAttachment` with the device's name and the type the bytes show, `application/octet-stream` when they show none |
| `PendingAttachment::meta(json)` | The application's own details, such as a voice note's length, not sealed |
| `download()` | `laravel::http::Download` of the bytes, opened, for a route to return: the sent name, `Content-Disposition: attachment`, `X-Content-Type-Options: nosniff`, and its type only for an image, audio or a video, else `application/octet-stream` |
| `contents()` | `Bytes`, opened |

## `Participant` and `Reaction`

`Participant` is a model of `chat_participants`: `thread_id`, `participant_type`, `participant_id`, `read_seq` (not serialized, so `members()` never says how far another has read), `joined_at`, `left_at: Option<Timestamp>`. `is_model(&M)` says whether it's that model; `model::<M>()` loads it.

`Reaction` is a model of `chat_reactions`: `message_id`, `participant_type`, `participant_id`, `emoji`, `created_at`. `is_by(&M)` says whether that model reacted.

## Events

In `laravel_chat::events`; each derives `Event` and `Queueable` and carries `organization_id` and `thread_id`. With `.broadcast()`, each is a hint `{"thread", "seq", "message"?, "organization"?}` to the thread's members.

| Event | Hint name | Other fields |
| --- | --- | --- |
| `ThreadCreated` | `chat.thread.created` | — |
| `ThreadUpdated` | `chat.thread.updated`, without the name | `updated_by_type`, `updated_by_id` |
| `MemberAdded` | `chat.member.added` | `participant_type`, `participant_id` |
| `MemberRemoved` | `chat.member.removed`, to the member too | `participant_type`, `participant_id` |
| `MessageSent` | `chat.message.sent` | `message_id`, `seq`, `author_type`, `author_id`, `reply_to_id` |
| `MessageEdited` | `chat.message.edited` | `message_id`, `seq`, `editor_type`, `editor_id` |
| `MessageDeleted` | `chat.message.deleted` | `message_id`, `seq`, `deleted_by_type`, `deleted_by_id` |
| `ReactionAdded` | `chat.reaction.added`, without the emoji | `message_id`, `seq`, `participant_type`, `participant_id`, `emoji` |
| `ReactionRemoved` | `chat.reaction.removed`, without the emoji | the same |
| `ThreadRead` | `chat.thread.read`, the thread's `seq`, not who | `participant_type`, `participant_id`, `read_seq` |

Each is `#[event(at_dispatch)]`: its listeners run as it's dispatched, inside the change's transaction, so a queued listener's job is made in the thread's organization, wherever the event was dispatched, and pushed once the transaction commits. With the `organization` feature, give a queued listener laravel-organization's `InOrganization` as its `middleware`. A listener that isn't queued runs under the thread's lock, and its error undoes the change.

## `Error`

`Error::from_laravel(&laravel::Error)` gets it back. A handler that returns it with `?` answers its status. Its `Display` is the short message below, for the user; `code()` is stable, for a client to match on; `hint()` says what to do next, for the developer. To a JSON request, the provider renders `{"message", "code"}`, and `"hint"` while `APP_DEBUG` is on; an application's own `errors.render::<laravel_chat::Error>(..)` replaces it.

| Variant | Status | `code()` | Message | When |
| --- | --- | --- | --- | --- |
| `ThreadNotFound { thread }` | 404 | `chat.thread_not_found` | Thread not found | No such thread in the current organization, or, from `user.threads()`, none the user is a member of now |
| `MessageNotFound { message }` | 404 | `chat.message_not_found` | Message not found | No such message in the current organization |
| `NotAMember { thread, participant }` | 403 | `chat.not_a_member` | Not a member of this thread | Sending, editing, deleting, reacting, marking read, renaming or changing `meta` by someone who isn't a member now |
| `NotAllowed { action, message, participant }` | 403 | `chat.not_allowed` | You may not edit (delete) this message | Editing or deleting another's message, by default |
| `IdTaken { id }` | 409 | `chat.id_taken` | This ID is taken | A client's ID that's another creator's, author's, thread's or organization's |
| `MessageDeleted { message }` | 409 | `chat.message_deleted` | This message was deleted | Editing or reacting to a deleted message |
| `EmptyMessage` | 422 | `chat.empty_message` | A message needs text or a file | No body and no files |
| `InvalidReaction { length }` | 422 | `chat.invalid_reaction` | A reaction is 1 to 64 bytes | A reaction that isn't 1 to 64 bytes |
| `TooManyReactions` | 422 | `chat.too_many_reactions` | Too many reactions on this message | A member's 21st different reaction to a message |
| `ReplyElsewhere { message }` | 422 | `chat.reply_elsewhere` | The message replied to isn't in this thread | A reply to another thread's message |

With the `organization` feature, every call outside an organization fails with laravel-organization's `NoCurrentOrganization`.

## Tables

| Table | Rows |
| --- | --- |
| `chat_threads` | `ThreadRow`: a thread, its `seq` and `active_at`; `name` sealed |
| `chat_participants` | `Participant`: a member, past or present, and its `read_seq` |
| `chat_messages` | `MessageRow`: a message; `body` sealed, `NULL` once deleted |
| `chat_reactions` | `Reaction` |
| `chat_attachments` | `Attachment`: a file's name (sealed), type, size, disk and path |

`ThreadRow` and `MessageRow` are public for exports (`.decrypting(MessageRow::body)`, `.decrypting(ThreadRow::name)`, `.decrypting(Attachment::name)`) and reports of your own. They, `Attachment`, `Participant` and `Reaction` are `#[model]`s, so they have `create`, `update` and `delete`: don't write with them. Write through `Thread` and `Message`, which lock the thread, number each change, seal names and bodies, delete files and tell the members; a row deleted directly, such as an attachment, leaves its file on the disk and takes no `seq`, so no client learns of it. Every table has `organization_id`, `0` without the feature. On MySQL the tables' text is `utf8mb4_0900_bin`, so keys and reactions compare as written.

## Features

| Feature | Adds |
| --- | --- |
| `organization` | laravel-organization 0.5: threads per organization, behind its guard and, with `rls::enable` on `TABLES`, its row-level security; bodies and names sealed with `encrypter()`, files with `storage().encrypted()`. Without it, bodies and names are sealed with `APP_KEY`, and files are stored as given |
