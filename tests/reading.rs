//! Read cursors: forward only, unread counts, who has seen a message, and the quiet "seen".

mod common;

use common::{cluster, error, user};
use laravel_chat::prelude::*;

#[tokio::test]
async fn a_read_cursor_moves_forward_only_and_no_further_than_the_thread() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (sam, alex, rose) = (user("Sam").await, user("Alex").await, user("Rose").await);
            let thread = Thread::create().by(&sam).members([&alex]).await?;
            for n in 1..=4 {
                thread.send(&sam, format!("Message {n}")).await?;
            }
            assert_eq!(thread.unread_count(&alex).await?, 4);
            assert_eq!(
                thread.unread_count(&sam).await?,
                0,
                "your own messages aren't unread"
            );

            thread.mark_read(&alex, 3).await?;
            thread.mark_read(&alex, 1).await?;
            assert_eq!(read_seq(&thread, &alex).await?, 3, "forward only");
            assert_eq!(thread.unread_count(&alex).await?, 1);

            thread.mark_read(&alex, 99).await?;
            assert_eq!(
                read_seq(&thread, &alex).await?,
                4,
                "no further than the thread's seq"
            );
            assert_eq!(thread.unread_count(&alex).await?, 0);
            assert_eq!(thread.unread_count(&rose).await?, 0, "not a member");
            assert!(matches!(
                error(thread.mark_read(&rose, 4).await),
                Error::NotAMember { .. }
            ));
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn deleted_messages_arent_unread_and_sending_reads_up_to_your_message() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (sam, alex) = (user("Sam").await, user("Alex").await);
            let thread = Thread::create().by(&sam).members([&alex]).await?;
            let mut first = thread.send(&sam, "One").await?;
            thread.send(&sam, "Two").await?;
            first.delete(&sam).await?;
            assert_eq!(thread.unread_count(&alex).await?, 1);

            let reply = thread.send(&alex, "Got it").await?;

            assert_eq!(read_seq(&thread, &alex).await?, reply.seq);
            assert_eq!(thread.unread_count(&alex).await?, 0);
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn seen_by_says_who_and_seen_only_whether_everyone_has() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (sam, alex, rose) = (user("Sam").await, user("Alex").await, user("Rose").await);
            let thread = Thread::create().by(&sam).members([&alex, &rose]).await?;
            let message = thread.send(&sam, "Dinner at 6").await?;
            assert!(message.seen_by().await?.is_empty());
            assert!(!message.seen().await?);

            thread.mark_read(&alex, message.seq).await?;
            let readers = message.seen_by().await?;
            assert!(readers.len() == 1 && readers[0].is_model(&alex));
            assert!(!message.seen().await?, "Rose hasn't read it");

            thread.mark_read(&rose, message.seq).await?;
            assert!(message.seen().await?);

            let alone = Thread::create().by(&sam).await?;
            let note = alone.send(&sam, "Note to self").await?;
            assert!(!note.seen().await?, "no one else to see it");
            Ok(())
        })
        .await
        .unwrap();
}

async fn read_seq(thread: &Thread, member: &common::User) -> laravel::Result<i64> {
    Ok(thread.member(member).await?.expect("a member").read_seq)
}

#[tokio::test]
async fn a_late_member_starts_caught_up_unless_the_history_stays_unread() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (sam, kim, rose) = (user("Sam").await, user("Kim").await, user("Rose").await);
            let thread = Thread::create().by(&sam).await?;
            for n in 1..=3 {
                thread.send(&sam, format!("Before {n}")).await?;
            }

            thread.add_member(&kim).await?;
            thread.add_member(&rose).with_history_unread().await?;

            assert_eq!(thread.unread_count(&kim).await?, 0, "caught up");
            assert_eq!(read_seq(&thread, &kim).await?, 3);
            assert_eq!(thread.unread_count(&rose).await?, 3, "everything unread");

            // Brought back, Kim catches up again; Rose keeps the cursor she left with...
            thread.mark_read(&rose, 1).await?;
            thread.remove_member(&kim).await?;
            thread.remove_member(&rose).await?;
            thread.send(&sam, "While they were out").await?;
            thread.add_member(&kim).await?;
            thread.add_member(&rose).with_history_unread().await?;
            assert_eq!(thread.unread_count(&kim).await?, 0);
            assert_eq!(read_seq(&thread, &rose).await?, 1);
            assert_eq!(thread.unread_count(&rose).await?, 3);
            Ok(())
        })
        .await
        .unwrap();
}
