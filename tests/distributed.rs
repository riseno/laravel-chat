//! Many servers writing to one thread at once: every change takes its own `seq`, in order, so a
//! client catching up from any `seq` misses nothing.

mod common;

use common::{cluster, user};
use laravel_chat::prelude::*;

#[tokio::test]
async fn every_change_takes_its_own_seq_whichever_server_makes_it() {
    let cluster = cluster(4).await;
    let (thread, sam, alex, first) = cluster
        .on(0, async || {
            let (sam, alex) = (user("Sam").await, user("Alex").await);
            let thread = Thread::create().by(&sam).members([&alex]).await?;
            let first = thread.send(&sam, "First").await?;
            Ok((thread, sam, alex, first))
        })
        .await
        .unwrap();

    // Sends from both, and reactions to the first message, all at once...
    let results = cluster
        .race(40, |i| {
            let (thread, sam, alex, mut first) =
                (thread.clone(), sam.clone(), alex.clone(), first.clone());
            Box::pin(async move {
                match i % 4 {
                    0 => first.react(&alex, &format!("e{i}")).await,
                    1 | 2 => thread.send(&sam, format!("From Sam {i}")).await.map(|_| ()),
                    _ => thread
                        .send(&alex, format!("From Alex {i}"))
                        .await
                        .map(|_| ()),
                }
            })
        })
        .await;
    for result in &results {
        assert!(result.is_ok(), "{result:?}");
    }

    cluster
        .on(2, async || {
            let messages = thread.messages().get().await?;
            let seqs: Vec<i64> = messages.iter().map(|message| message.seq).collect();
            let mut changes: Vec<i64> =
                messages.iter().map(|message| message.changed_seq).collect();
            changes.sort_unstable();
            changes.dedup();
            assert_eq!(messages.len(), 31, "the first and 30 more");
            assert!(seqs.windows(2).all(|pair| pair[0] < pair[1]), "{seqs:?}");
            assert_eq!(messages[0].reactions.len(), 10);
            assert_eq!(
                Thread::find_in_organization(thread.id)
                    .await?
                    .expect("the thread")
                    .seq,
                41,
                "41 changes, 41 numbers"
            );
            assert_eq!(
                changes.len(),
                messages.len(),
                "no two messages share a change's number"
            );

            // Catching up from anywhere returns each change after it once, in order...
            for from in [0, 1, 17, 40] {
                let changed = thread.messages().since(from).get().await?;
                assert!(changed.iter().all(|message| message.changed_seq > from));
                assert!(
                    changed
                        .windows(2)
                        .all(|pair| pair[0].changed_seq < pair[1].changed_seq)
                );
            }
            Ok(())
        })
        .await
        .unwrap();
}
