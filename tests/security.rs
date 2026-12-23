//! Attacks a hostile client or member could make, each as a test: every one is refused, or
//! shows nothing it shouldn't.

mod common;

use common::{Customer, application, cluster, cluster_with, customer, error, user};
use laravel::db;
use laravel::http::IntoResponse;
use laravel::storage;
use laravel::testing::prelude::*;
use laravel_chat::prelude::*;

#[tokio::test]
async fn a_route_finds_a_thread_for_its_members_alone() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (sam, alex, rose) = (user("Sam").await, user("Alex").await, user("Rose").await);
            let thread = Thread::create().by(&sam).members([&alex]).await?;
            let missing = Error::ThreadNotFound { thread: thread.id };

            assert_eq!(alex.threads().find_or_fail(thread.id).await?.id, thread.id);
            assert_eq!(error(rose.threads().find_or_fail(thread.id).await), missing);
            assert!(rose.threads().find(thread.id).await?.is_none());

            thread.remove_member(&alex).await?;
            thread.send(&sam, "After Alex left").await?;
            assert_eq!(error(alex.threads().find_or_fail(thread.id).await), missing);
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_removed_member_can_no_longer_send_react_or_mark_read() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (sam, alex) = (user("Sam").await, user("Alex").await);
            let thread = Thread::create().by(&sam).members([&alex]).await?;
            let mut message = thread.send(&sam, "Before").await?;
            message.react(&alex, "👍").await?;

            thread.remove_member(&alex).await?;

            for refused in [
                error(thread.send(&alex, "After").await),
                error(message.react(&alex, "🎉").await),
                error(message.unreact(&alex, "👍").await),
                error(thread.mark_read(&alex, message.seq).await),
            ] {
                assert!(matches!(refused, Error::NotAMember { .. }), "{refused:?}");
            }
            assert_eq!(thread.messages().get().await?.len(), 1);
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_removed_member_can_no_longer_edit_or_delete_their_messages() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (sam, alex) = (user("Sam").await, user("Alex").await);
            let thread = Thread::create().by(&sam).members([&alex]).await?;
            let mut mine = thread.send(&alex, "I'll pay you back on Friday").await?;

            thread.remove_member(&alex).await?;

            assert!(matches!(
                error(mine.edit(&alex, "I never said that").await),
                Error::NotAMember { .. }
            ));
            assert!(matches!(
                error(mine.delete(&alex).await),
                Error::NotAMember { .. }
            ));
            let kept = thread.message(mine.id).await?.expect("the message");
            assert_eq!(kept.body.as_deref(), Some("I'll pay you back on Friday"));
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_removed_members_retry_reads_nothing_new() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (sam, alex) = (user("Sam").await, user("Alex").await);
            let thread = Thread::create().by(&sam).members([&alex]).await?;
            let id = laravel::str::uuid7();
            let mut mine = thread.send(&alex, "Mine").id(id).await?;

            thread.remove_member(&alex).await?;
            mine.react(&sam, "👎").await?;

            assert!(matches!(
                error(thread.send(&alex, "Mine").id(id).await),
                Error::NotAMember { .. }
            ));
            Ok(())
        })
        .await
        .unwrap();
}

/// A send's files go to the disk before its row, so someone who may not send must be refused
/// before a byte is written: here the disk doesn't exist, and the refusal must still be theirs.
#[tokio::test]
async fn a_non_member_never_gets_a_file_written() {
    let cluster = cluster_with(1, |url, _| {
        application(url)
            .with_env("CHAT_DISK", "nowhere")
            .with_providers(|providers| {
                providers.add(ChatServiceProvider::new());
            })
    })
    .await;
    cluster
        .on(0, async || {
            let (sam, rose) = (user("Sam").await, user("Rose").await);
            let thread = Thread::create().by(&sam).await?;

            let refused = thread
                .send(&rose, "")
                .attach(Attachment::make(
                    "big.bin",
                    "application/octet-stream",
                    vec![0; 1024],
                ))
                .await;

            assert!(matches!(error(refused), Error::NotAMember { .. }));
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn an_attachments_name_never_reaches_its_path() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let _disk = storage::fake("local")?;
            let sam = user("Sam").await;
            let thread = Thread::create().by(&sam).await?;

            let message = thread
                .send(&sam, "")
                .attach(Attachment::make(
                    "../../../../etc/passwd",
                    "text/plain",
                    b"root".to_vec(),
                ))
                .await?;

            let attachment = &message.attachments[0];
            assert_eq!(attachment.name, "../../../../etc/passwd");
            assert_eq!(
                attachment.path,
                format!("chat/{}/{}", thread.id, attachment.id)
            );
            assert_eq!(&attachment.contents().await?[..], b"root");
            Ok(())
        })
        .await
        .unwrap();
}

/// A string key that reads as JSON, such as `"kim@example.com"` with its quotes, names that
/// customer, not the one without them.
#[tokio::test]
async fn a_key_that_reads_as_json_is_still_its_own() {
    // Quotes can't name a channel, so without broadcasting...
    let cluster = cluster_with(1, |url, _| {
        application(url).with_providers(|providers| {
            providers.add(ChatServiceProvider::new());
        })
    })
    .await;
    cluster
        .on(0, async || {
            let kim = customer("kim@example.com").await;
            let impostor = customer("\"kim@example.com\"").await;
            let thread = Thread::create().by(&kim).member(&impostor).await?;

            let message = thread.send(&impostor, "It's me, Kim").await?;

            let author: Option<Customer> = message.author().await?;
            assert_eq!(
                author.map(|author| author.email),
                Some(impostor.email.clone())
            );
            let members = thread.members().await?;
            let models: Vec<Option<Customer>> =
                vec![members[0].model().await?, members[1].model().await?];
            let emails: Vec<_> = models
                .into_iter()
                .map(|model| model.map(|customer| customer.email))
                .collect();
            assert_eq!(emails, [Some(kim.email), Some(impostor.email)]);
            Ok(())
        })
        .await
        .unwrap();
}

/// Keys are compared as they are: on MySQL, whose default collation ignores case and accents, an
/// app with case-sensitive keys (nanoid, base62) would otherwise have `Kim` read `kim`'s threads.
#[tokio::test]
async fn keys_that_differ_only_in_case_or_accents_are_different_members() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (kim, jose) = (
                customer("kim@example.com").await,
                customer("jose@example.com").await,
            );
            let thread = Thread::create().by(&kim).member(&jose).await?;
            let mut message = thread.send(&kim, "Our secret").await?;
            // Models an app loaded with keys of their own, never stored here...
            let impostors = [
                Customer {
                    email: "KIM@example.com".into(),
                    ..kim.clone()
                },
                Customer {
                    email: "josé@example.com".into(),
                    ..jose.clone()
                },
            ];

            for impostor in &impostors {
                assert!(!thread.has_member(impostor).await?, "{}", impostor.email);
                assert!(impostor.threads().await?.is_empty(), "{}", impostor.email);
                assert!(matches!(
                    error(thread.send(impostor, "Hi").await),
                    Error::NotAMember { .. }
                ));
                assert!(matches!(
                    error(message.react(impostor, "👍").await),
                    Error::NotAMember { .. }
                ));
            }
            assert_eq!(thread.unread_count(&kim).await?, 0);
            assert!(!message.is_by(&impostors[0]));
            // Added, the impostor is a member of its own, and loads as no one: never as Kim...
            thread.add_member(&impostors[0]).await?;
            let added = thread.member(&impostors[0]).await?.expect("a member");
            assert!(added.model::<Customer>().await?.is_none());
            assert!(thread.has_member(&kim).await?);

            message.react(&jose, "thumbsup").await?;
            message.react(&jose, "ThumbsUp").await?;
            assert_eq!(message.reactions.len(), 2, "two reactions, as written");
            Ok(())
        })
        .await
        .unwrap();
}

/// A key no channel can be named after can't join, so it can't break the thread for the rest.
#[tokio::test]
async fn a_member_no_channel_can_name_cant_break_a_thread() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (sam, alex) = (user("Sam").await, user("Alex").await);
            let kim = customer("kim+orders@example.com").await;
            let thread = Thread::create().by(&sam).members([&alex]).await?;

            assert!(thread.add_member(&kim).await.is_err());

            assert!(!thread.has_member(&kim).await?);
            thread.send(&alex, "Still works").await?;
            Ok(())
        })
        .await
        .unwrap();
}

/// Every read of a message loads its reactions, so one member can't pile them up.
#[tokio::test]
async fn a_member_leaves_at_most_20_reactions_on_a_message() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (sam, alex) = (user("Sam").await, user("Alex").await);
            let thread = Thread::create().by(&sam).members([&alex]).await?;
            let mut message = thread.send(&sam, "React to this").await?;
            for n in 0..20 {
                message.react(&alex, &format!("r{n}")).await?;
            }

            assert_eq!(
                error(message.react(&alex, "r20").await),
                Error::TooManyReactions
            );
            message.react(&alex, "r0").await?;
            message.react(&sam, "r20").await?;
            message.unreact(&alex, "r0").await?;
            message.react(&alex, "r20").await?;
            assert_eq!(message.reactions.len(), 21);
            Ok(())
        })
        .await
        .unwrap();
}

/// A page, or an SVG, sent as an attachment downloads: it never runs as one of the app's pages.
#[tokio::test]
async fn a_download_never_serves_a_page() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let _disk = storage::fake("local")?;
            let sam = user("Sam").await;
            let thread = Thread::create().by(&sam).await?;
            let message = thread
                .send(&sam, "")
                .attach(Attachment::make(
                    "invoice.html",
                    "text/html",
                    b"<script>steal()</script>".to_vec(),
                ))
                .attach(Attachment::make(
                    "logo.svg",
                    "image/svg+xml",
                    b"<svg onload=\"steal()\"/>".to_vec(),
                ))
                .attach(Attachment::make(
                    "photo.jpg",
                    "image/jpeg",
                    b"jpeg".to_vec(),
                ))
                .await?;

            let mut types = Vec::new();
            for attachment in &message.attachments {
                let response = attachment.download().await?.into_response();
                let header = |name: &str| {
                    response.headers()[name]
                        .to_str()
                        .expect("a header")
                        .to_owned()
                };
                assert!(header("content-disposition").starts_with("attachment"));
                assert_eq!(header("x-content-type-options"), "nosniff");
                types.push(header("content-type"));
            }
            assert_eq!(
                types,
                [
                    "application/octet-stream",
                    "application/octet-stream",
                    "image/jpeg"
                ]
            );
            Ok(())
        })
        .await
        .unwrap();
}

/// Bodies and the names of threads and files are sealed: with the organization's key under the
/// feature, with `APP_KEY` without it.
#[tokio::test]
async fn bodies_and_names_are_sealed_at_rest() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let _disk = storage::fake("local")?;
            let sam = user("Sam").await;
            let thread = Thread::create().name("Custody").by(&sam).await?;
            let message = thread
                .send(&sam, "The door code is 4821")
                .attach(Attachment::make(
                    "court-order.pdf",
                    "application/pdf",
                    b"%PDF".to_vec(),
                ))
                .await?;

            let (organization, id) = (thread.organization_id, thread.id);
            let stored: Vec<Option<String>> = vec![
                db::query!("select name from chat_threads where organization_id = {organization} and id = {id}")
                    .scalar()
                    .await?,
                db::query!("select body from chat_messages where organization_id = {organization} and thread_id = {id}")
                    .scalar()
                    .await?,
                db::query!("select name from chat_attachments where organization_id = {organization}")
                    .scalar()
                    .await?,
            ];
            #[cfg(feature = "organization")]
            let encrypter = cluster.organization.encrypter().await?;
            let mut opened = Vec::new();
            for sealed in stored {
                let sealed = sealed.expect("a sealed value");
                assert!(
                    !sealed.contains("Custody") && !sealed.contains("4821") && !sealed.contains("court"),
                    "{sealed}"
                );
                #[cfg(feature = "organization")]
                opened.push(encrypter.decrypt_string(&sealed)?);
                #[cfg(not(feature = "organization"))]
                opened.push(laravel::crypt::decrypt_string(&sealed)?);
            }
            assert_eq!(opened, ["Custody", "The door code is 4821", "court-order.pdf"]);
            assert_eq!(thread.name.as_deref(), Some("Custody"));
            assert_eq!(message.attachments[0].name, "court-order.pdf");
            let found = Thread::find_in_organization(thread.id).await?.expect("the thread");
            assert_eq!(found.name.as_deref(), Some("Custody"));
            Ok(())
        })
        .await
        .unwrap();
}

/// A refusal's JSON tells a client what happened in a few words and a stable code; the
/// developer's hint, which names keys and the package's calls, is there in debug mode alone.
#[tokio::test]
async fn a_refusal_tells_a_client_little_and_the_developer_more() {
    let app = |debug: &str| {
        Application::configure()
            .for_testing(env!("CARGO_MANIFEST_DIR"))
            .with_env("APP_DEBUG", debug)
            .with_providers(|providers| {
                providers.add(ChatServiceProvider::new());
            })
            .with_routing(|routing, _| {
                routing.api(|route| {
                    route.get("/refused", async || -> laravel::Result<()> {
                        Err(Error::NotAMember {
                            thread: laravel::str::uuid7(),
                            participant: "customer kim@example.com".into(),
                        }
                        .into())
                    });
                });
            })
            .create()
    };

    let production = app("false");
    let refused = production
        .get("/api/refused")
        .header("accept", "application/json")
        .await;
    refused.assert_forbidden();
    assert_eq!(
        refused.json(),
        serde_json::json!({ "message": "Not a member of this thread", "code": "chat.not_a_member" })
    );
    let page = production.get("/api/refused").await;
    assert!(page.text().contains("Not a member of this thread"));
    assert!(!page.text().contains("kim@example.com"), "{}", page.text());

    let debug = app("true")
        .get("/api/refused")
        .header("accept", "application/json")
        .await;
    let hint = debug.json()["hint"].as_str().unwrap_or_default().to_owned();
    assert!(
        hint.contains("customer kim@example.com") && hint.contains("thread.add_member(..)"),
        "{hint}"
    );
}

/// A route may return `members()` as it is: no member learns how far another has read.
#[tokio::test]
async fn members_never_say_how_far_another_has_read() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (sam, alex) = (user("Sam").await, user("Alex").await);
            let thread = Thread::create().by(&sam).members([&alex]).await?;
            let message = thread.send(&sam, "Did you see this?").await?;
            thread.mark_read(&alex, message.seq).await?;

            let json = serde_json::to_value(thread.members().await?)?;

            assert!(
                json.as_array().is_some_and(|members| members
                    .iter()
                    .all(|member| member.get("read_seq").is_none())),
                "{json}"
            );
            assert_eq!(json[1]["participant_id"], alex.id.to_string());
            let own = thread.member(&alex).await?.expect("a member");
            assert_eq!(own.read_seq, message.seq, "the app still reads Alex's own");
            Ok(())
        })
        .await
        .unwrap();
}
