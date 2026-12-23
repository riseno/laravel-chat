//! Hints on each member's private channel carry IDs, never text, and events reach listeners
//! whether or not anything is broadcast.

mod common;

use common::{application, cluster, cluster_with, customer, user};
use laravel::broadcast::{self, BroadcastFake, Broadcasted};
use laravel::event;
use laravel_chat::events::{
    MemberAdded, MemberRemoved, MessageDeleted, MessageEdited, MessageSent, ReactionAdded,
    ReactionRemoved, ThreadCreated, ThreadRead,
};
use laravel_chat::prelude::*;

/// Every hint the package broadcast, of each of its events.
fn hints(fake: &BroadcastFake) -> Vec<Broadcasted> {
    [
        fake.broadcasted::<ThreadCreated>(),
        fake.broadcasted::<MemberAdded>(),
        fake.broadcasted::<MemberRemoved>(),
        fake.broadcasted::<MessageSent>(),
        fake.broadcasted::<MessageEdited>(),
        fake.broadcasted::<MessageDeleted>(),
        fake.broadcasted::<ReactionAdded>(),
        fake.broadcasted::<ReactionRemoved>(),
        fake.broadcasted::<ThreadRead>(),
    ]
    .concat()
}

#[tokio::test]
async fn hints_go_to_every_members_channel_and_carry_no_text() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let broadcasts = broadcast::fake();
            let (sam, alex, rose) = (user("Sam").await, user("Alex").await, user("Rose").await);
            let thread = Thread::create()
                .name("Secret plans")
                .by(&sam)
                .members([&alex])
                .await?;
            let mut message = thread.send(&sam, "The secret is in the shed").await?;
            message.edit(&sam, "The secret moved to the attic").await?;
            message.react(&alex, "🎉").await?;
            message.unreact(&alex, "🎉").await?;
            thread.mark_read(&alex, message.seq).await?;
            thread.add_member(&rose).await?;
            thread.remove_member(&rose).await?;
            message.delete(&sam).await?;

            let hints = hints(&broadcasts);
            let names: Vec<_> = hints.iter().map(|hint| hint.name.as_str()).collect();
            assert_eq!(names.len(), 9, "{names:?}");
            for name in [
                "chat.thread.created",
                "chat.member.added",
                "chat.member.removed",
                "chat.message.sent",
                "chat.message.edited",
                "chat.message.deleted",
                "chat.reaction.added",
                "chat.reaction.removed",
                "chat.thread.read",
            ] {
                assert!(names.contains(&name), "{name} in {names:?}");
            }
            let (sams, alexs, roses) = (
                format!("private-user.{}", sam.id),
                format!("private-user.{}", alex.id),
                format!("private-user.{}", rose.id),
            );
            for hint in &hints {
                let text = hint.payload.to_string();
                for secret in ["secret", "shed", "attic", "plans", "🎉", "Sam", "Alex"] {
                    assert!(
                        !text.contains(secret),
                        "{} carries {secret}: {text}",
                        hint.name
                    );
                }
                assert_eq!(hint.payload["thread"], thread.id.to_string());
                assert!(hint.payload["seq"].is_i64());
                assert!(
                    hint.channels.contains(&sams) && hint.channels.contains(&alexs),
                    "{hint:?}"
                );
            }

            let sent = &broadcasts.broadcasted::<MessageSent>()[0];
            assert_eq!(sent.channels, [sams.clone(), alexs.clone()]);
            assert_eq!(sent.payload["message"], message.id.to_string());
            assert_eq!(sent.payload["seq"], 1);
            let read = &broadcasts.broadcasted::<ThreadRead>()[0];
            assert!(
                read.payload.get("participant_id").is_none(),
                "seen stays quiet: {read:?}"
            );
            assert!(
                broadcasts.broadcasted::<MemberRemoved>()[0]
                    .channels
                    .contains(&roses)
            );
            assert!(
                !broadcasts.broadcasted::<MessageDeleted>()[0]
                    .channels
                    .contains(&roses)
            );
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn an_app_names_its_own_channels() {
    let cluster = cluster_with(1, |url, _| {
        application(url).with_providers(|providers| {
            providers.add(
                ChatServiceProvider::new()
                    .broadcast_to(|member| format!("App.Models.User.{}", member.participant_id)),
            );
        })
    })
    .await;
    cluster
        .on(0, async || {
            let broadcasts = broadcast::fake();
            let sam = user("Sam").await;
            Thread::create().by(&sam).await?;

            let created = &broadcasts.broadcasted::<ThreadCreated>()[0];
            assert_eq!(
                created.channels,
                [format!("private-App.Models.User.{}", sam.id)]
            );
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn without_broadcasting_events_still_reach_listeners() {
    let cluster = cluster_with(1, |url, _| {
        application(url).with_providers(|providers| {
            providers.add(ChatServiceProvider::new());
        })
    })
    .await;
    cluster
        .on(0, async || {
            let broadcasts = broadcast::fake();
            let events = event::fake();
            let (sam, alex) = (user("Sam").await, user("Alex").await);
            let thread = Thread::create().by(&sam).members([&alex]).await?;
            let message = thread.send(&sam, "Hello").await?;

            broadcasts.assert_nothing_broadcasted();
            events.assert_dispatched_where::<MessageSent>(|sent| {
                sent.message_id == message.id
                    && sent.seq == 1
                    && sent.author_id == sam.id.to_string()
                    && sent.organization_id == thread.organization_id
            });
            events.assert_dispatched_times::<ThreadCreated>(1);
            Ok(())
        })
        .await
        .unwrap();
}

/// The failure names the member's key for the log, so a client gets "Server Error" alone.
#[tokio::test]
async fn a_key_that_cant_name_a_channel_says_how_to_name_it_in_the_log() {
    let cluster = cluster_with(1, |url, _| {
        application(url)
            .with_env("APP_DEBUG", "false")
            .with_providers(|providers| {
                providers.add(ChatServiceProvider::new().broadcast());
            })
    })
    .await;
    cluster
        .on(0, async || {
            let kim = customer("kim+orders@example.com").await;

            let refused = Thread::create().by(&kim).await.expect_err("refused");

            let message = refused.to_string();
            assert!(
                message.contains("customer kim+orders@example.com"),
                "{message}"
            );
            assert!(message.contains("broadcast_to"), "{message}");
            assert_eq!(refused.status(), 500);
            assert_eq!(laravel::errors::public_message(&refused), "Server Error");
            Ok(())
        })
        .await
        .unwrap();
}
