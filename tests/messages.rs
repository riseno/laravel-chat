//! Sending once per client ID, replies, files, editing and deleting your own, reactions, and
//! reading a thread back: catching up by `seq`, scrolling back, and pages.

mod common;

use common::{User, agent, cluster, error, moderator, user};
use laravel::storage;
use laravel::stream::TryStreamExt;
use laravel_chat::MessageRow;
use laravel_chat::prelude::*;

/// Sam and Alex in a thread, and Rose outside it.
async fn parents() -> laravel::Result<(Thread, User, User, User)> {
    let (sam, alex, rose) = (user("Sam").await, user("Alex").await, user("Rose").await);
    let thread = Thread::create().by(&sam).members([&alex]).await?;
    Ok((thread, sam, alex, rose))
}

#[tokio::test]
async fn a_message_is_sent_once_however_often_and_wherever_its_client_retries_it() {
    let cluster = cluster(4).await;
    let (thread, sam) = cluster
        .on(0, async || {
            let (thread, sam, ..) = parents().await?;
            Ok((thread, sam))
        })
        .await
        .unwrap();
    let id = laravel::str::uuid7();

    let sent = cluster
        .race(16, |_| {
            let (thread, sam) = (thread.clone(), sam.clone());
            Box::pin(async move { thread.send(&sam, "On my way").id(id).await })
        })
        .await;

    for message in &sent {
        let message = message.as_ref().expect("every try gets the message");
        assert_eq!((message.id, message.seq), (id, 1));
        assert_eq!(message.body.as_deref(), Some("On my way"));
    }
    cluster
        .on(1, async || {
            assert_eq!(thread.messages().get().await?.len(), 1);
            assert_eq!(
                Thread::find_in_organization(thread.id)
                    .await?
                    .expect("the thread")
                    .seq,
                1,
                "one send took one seq"
            );
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_message_id_belongs_to_its_author_and_thread() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (thread, sam, alex, _) = parents().await?;
            let other = Thread::create().by(&sam).await?;
            let id = laravel::str::uuid7();
            thread.send(&sam, "Mine").id(id).await?;

            assert_eq!(
                error(thread.send(&alex, "Mine?").id(id).await),
                Error::IdTaken { id }
            );
            assert_eq!(
                error(other.send(&sam, "Here?").id(id).await),
                Error::IdTaken { id }
            );
            assert_eq!(thread.messages().get().await?.len(), 1);
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn sending_needs_a_member_and_a_body_or_a_file() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (thread, sam, _, rose) = parents().await?;

            assert!(matches!(
                error(thread.send(&rose, "Hi").await),
                Error::NotAMember { .. }
            ));
            assert_eq!(error(thread.send(&sam, "").await), Error::EmptyMessage);
            assert!(thread.messages().get().await?.is_empty());
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_reply_names_a_message_of_its_thread() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (thread, sam, alex, _) = parents().await?;
            let elsewhere = Thread::create().by(&sam).await?;
            let question = thread.send(&sam, "Pick-up at 3?").await?;
            let stray = elsewhere.send(&sam, "Elsewhere").await?;

            let answer = thread.send(&alex, "Yes").reply_to(&question).await?;
            // A form's optional fields go straight in...
            let (no_id, no_reply) = (None, None);
            let plain = thread
                .send(&alex, "And")
                .id(no_id)
                .reply_to(no_reply)
                .await?;

            assert_eq!(answer.reply_to_id, Some(question.id));
            assert_eq!(plain.reply_to_id, None);
            assert_eq!(
                error(thread.send(&alex, "No").reply_to(&stray).await),
                Error::ReplyElsewhere { message: stray.id }
            );
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn files_are_kept_in_order_and_go_with_their_message() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let _disk = storage::fake("local")?;
            let (thread, sam, ..) = parents().await?;

            let mut message = thread
                .send(&sam, "")
                .attach(Attachment::make(
                    "one.jpg",
                    "image/jpeg",
                    b"first photo".to_vec(),
                ))
                .attach(
                    Attachment::make("voice.m4a", "audio/mp4", b"a voice note".to_vec())
                        .meta(serde_json::json!({ "duration_ms": 4200 })),
                )
                .await?;

            let names: Vec<_> = message
                .attachments
                .iter()
                .map(|file| file.name.as_str())
                .collect();
            assert_eq!(names, ["one.jpg", "voice.m4a"]);
            assert_eq!(message.body, None, "files alone have no text");
            assert_eq!(message.attachments[1].meta["duration_ms"], 4200);
            assert_eq!(message.attachments[1].size, 12);
            assert_eq!(
                &message.attachments[0].contents().await?[..],
                b"first photo"
            );
            let read = thread.message(message.id).await?.expect("the message");
            assert_eq!(&read.attachments[1].contents().await?[..], b"a voice note");
            let files = all_files().await?;
            assert_eq!(files.len(), 2, "{files:?}");
            message.edit(&sam, "A caption").await?;
            message.edit(&sam, "").await?;
            assert_eq!(message.body, None, "a caption taken back");

            message.delete(&sam).await?;

            assert!(message.attachments.is_empty());
            assert!(all_files().await?.is_empty(), "the files are gone");
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn only_the_author_edits_or_deletes_by_default() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (thread, sam, alex, _) = parents().await?;
            let mut message = thread.send(&sam, "On my way").await?;
            message.react(&alex, "👍").await?;

            assert!(matches!(
                error(message.edit(&alex, "Not yours").await),
                Error::NotAllowed { action: "edit", .. }
            ));
            assert!(matches!(
                error(message.delete(&alex).await),
                Error::NotAllowed {
                    action: "delete",
                    ..
                }
            ));

            message.edit(&sam, "On my way, 5 minutes").await?;
            assert_eq!(message.body.as_deref(), Some("On my way, 5 minutes"));
            assert!(message.edited_at.is_some());
            assert_eq!(
                (message.seq, message.changed_seq),
                (1, 3),
                "sent, reacted, edited"
            );
            assert_eq!(error(message.edit(&sam, "").await), Error::EmptyMessage);

            message.delete(&sam).await?;
            assert!(message.is_deleted());
            assert_eq!(message.body, None);
            assert!(message.reactions.is_empty());
            assert_eq!(message.changed_seq, 4);
            message.delete(&sam).await?;
            assert_eq!(message.changed_seq, 4, "a second delete does nothing");
            assert_eq!(
                error(message.edit(&sam, "Back").await),
                Error::MessageDeleted {
                    message: message.id
                }
            );
            assert_eq!(
                error(message.react(&alex, "👍").await),
                Error::MessageDeleted {
                    message: message.id
                }
            );

            let tombstone = thread
                .message(message.id)
                .await?
                .expect("the tombstone stays");
            assert!(tombstone.is_deleted() && tombstone.is_by(&sam));
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn an_app_lets_moderators_delete_others_messages() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (dana, lee) = (agent("Dana").await, moderator("Lee").await);
            let thread = Thread::create().by(&dana).member(&lee).await?;
            let mut message = thread.send(&dana, "Refund approved").await?;

            assert!(matches!(
                error(message.edit(&lee, "Edited").await),
                Error::NotAllowed { .. }
            ));
            message.delete(&lee).await?;

            assert!(message.is_deleted());
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_reaction_is_one_per_person_and_emoji() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (thread, sam, alex, rose) = parents().await?;
            let mut message = thread.send(&sam, "Dinner at 6").await?;

            message.react(&alex, "👍").await?;
            message.react(&alex, "👍").await?;
            message.react(&sam, "👍").await?;
            message.react(&alex, "🎉").await?;
            assert_eq!(message.reactions.len(), 3);
            assert_eq!(message.changed_seq, 4, "the repeat took no seq");

            message.unreact(&alex, "👍").await?;
            message.unreact(&alex, "👍").await?;
            let left: Vec<_> = message
                .reactions
                .iter()
                .map(|reaction| reaction.emoji.as_str())
                .collect();
            assert_eq!(left, ["👍", "🎉"]);
            assert!(message.reactions[0].is_by(&sam));
            assert_eq!(message.changed_seq, 5);

            assert!(matches!(
                error(message.react(&rose, "👍").await),
                Error::NotAMember { .. }
            ));
            assert_eq!(
                error(message.react(&alex, "").await),
                Error::InvalidReaction { length: 0 }
            );
            assert_eq!(
                error(message.react(&alex, &"x".repeat(65)).await),
                Error::InvalidReaction { length: 65 }
            );
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn catching_up_reads_every_change_after_a_seq_tombstones_too() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (thread, sam, alex, _) = parents().await?;
            let mut first = thread.send(&sam, "One").await?;
            let mut second = thread.send(&alex, "Two").await?;
            let mut third = thread.send(&sam, "Three").await?;
            let seen = third.seq;

            second.react(&sam, "👍").await?;
            first.edit(&sam, "One, edited").await?;
            third.delete(&sam).await?;

            let changed = thread.messages().since(seen).get().await?;
            let order: Vec<_> = changed
                .iter()
                .map(|message| (message.seq, message.changed_seq))
                .collect();
            assert_eq!(order, [(2, 4), (1, 5), (3, 6)]);
            assert_eq!(changed[1].body.as_deref(), Some("One, edited"));
            assert_eq!(changed[0].reactions.len(), 1);
            assert!(changed[2].is_deleted() && changed[2].body.is_none());
            assert!(thread.messages().since(6).get().await?.is_empty());
            assert_eq!(thread.messages().since(0).limit(2).get().await?.len(), 2);
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn history_pages_back_from_the_newest() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (thread, sam, ..) = parents().await?;
            for n in 1..=5 {
                thread.send(&sam, format!("Message {n}")).await?;
            }

            let seqs = |messages: Vec<Message>| {
                messages
                    .iter()
                    .map(|message| message.seq)
                    .collect::<Vec<_>>()
            };
            assert_eq!(seqs(thread.messages().get().await?), [1, 2, 3, 4, 5]);
            assert_eq!(
                seqs(thread.messages().latest().limit(2).get().await?),
                [5, 4]
            );
            assert_eq!(
                seqs(thread.messages().before(4).limit(2).get().await?),
                [3, 2]
            );
            assert_eq!(
                thread.last_message().await?.map(|message| message.seq),
                Some(5)
            );

            let page = thread.messages().latest().paginate(2).await?;
            assert_eq!((page.total(), page.last_page()), (5, 3));
            assert_eq!(page.items()[0].body.as_deref(), Some("Message 5"));
            Ok(())
        })
        .await
        .unwrap();
}

async fn all_files() -> laravel::Result<Vec<String>> {
    storage::default_disk()?.all_files("").try_collect().await
}

/// Reads stay in the package's API: what's stored is a row of `chat_messages`.
#[tokio::test]
async fn the_rows_are_there_for_reports() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (thread, sam, ..) = parents().await?;
            thread.send(&sam, "Hello").await?;

            let rows = MessageRow::query()
                .filter(
                    MessageRow::thread_id.eq(thread.id)
                        & MessageRow::organization_id.eq(thread.organization_id),
                )
                .count()
                .await?;
            assert_eq!(rows, 1);
            Ok(())
        })
        .await
        .unwrap();
}
