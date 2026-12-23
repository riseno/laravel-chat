//! The `organization` feature: each organization has threads of its own, behind
//! laravel-organization's guard and, on PostgreSQL, its row-level security, and bodies and files
//! are sealed with the organization's key.

#![cfg(feature = "organization")]

mod common;

use std::sync::Mutex;

use common::{User, application, base, cluster, cluster_with, error, organization, postgres, user};
use laravel::db;
use laravel::event::{Event, listener};
use laravel::storage;
use laravel_chat::events::ThreadUpdated;
use laravel_chat::prelude::*;
use laravel_chat::{MessageRow, ThreadRow};
use laravel_organization::{
    InOrganization, Organization, OrganizationServiceProvider, without_organization_scope,
};

laravel::db::migrations!(fn rls_migrations = "tests/rls-migrations");

#[tokio::test]
async fn each_organization_has_threads_of_its_own() {
    let cluster = cluster(1).await;
    let (thread, sam) = cluster
        .on(0, async || {
            let sam = user("Sam").await;
            let thread = Thread::create().by(&sam).await?;
            thread.send(&sam, "In Acme").await?;
            Ok((thread, sam))
        })
        .await
        .unwrap();
    let globex = cluster
        .app()
        .scope(async || organization("Globex").await)
        .await;

    cluster
        .app()
        .scope(async || {
            globex
                .execute(async || {
                    assert!(Thread::find_in_organization(thread.id).await?.is_none());
                    assert!(sam.threads().await?.is_empty());
                    assert_eq!(
                        error(thread.send(&sam, "In Globex?").await),
                        Error::ThreadNotFound { thread: thread.id }
                    );
                    assert_eq!(
                        error(Thread::create().id(thread.id).by(&sam).await),
                        Error::IdTaken { id: thread.id },
                        "Acme's ID, refused without saying whose it is"
                    );
                    Ok(())
                })
                .await
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn outside_an_organization_chat_fails_closed() {
    let cluster = cluster(1).await;
    cluster
        .app()
        .scope(async || {
            let sam = user("Sam").await;

            let refused = Thread::create().by(&sam).await.expect_err("refused");

            assert!(
                refused.to_string().contains("No organization is current"),
                "{refused}"
            );
        })
        .await;
}

#[tokio::test]
async fn bodies_are_sealed_with_the_organizations_key() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (sam, alex) = (user("Sam").await, user("Alex").await);
            let thread = Thread::create().by(&sam).members([&alex]).await?;
            let mut message = thread.send(&sam, "The door code is 4821").await?;
            message.edit(&sam, "The door code is 7350").await?;

            let organization = cluster.organization.id;
            let stored: Option<String> =
                db::query!("select body from chat_messages where organization_id = {organization}")
                    .scalar()
                    .await?;
            let stored = stored.expect("a sealed body");
            assert!(
                !stored.contains("7350") && !stored.contains("door"),
                "{stored}"
            );
            let encrypter = cluster.organization.encrypter().await?;
            assert_eq!(encrypter.decrypt_string(&stored)?, "The door code is 7350");
            assert_eq!(message.body.as_deref(), Some("The door code is 7350"));
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn files_are_sealed_with_the_organizations_key() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let _disk = storage::fake("local")?;
            let sam = user("Sam").await;
            let thread = Thread::create().by(&sam).await?;
            let photo = b"a photo of the school letter".to_vec();
            let message = thread
                .send(&sam, "")
                .attach(Attachment::make("letter.jpg", "image/jpeg", photo.clone()))
                .await?;

            let attachment = &message.attachments[0];
            let stored = storage::default_disk()?
                .get(&cluster.organization.storage().path(&attachment.path))
                .await?;
            assert!(
                stored.starts_with(b"LOFILE"),
                "sealed by laravel-organization"
            );
            assert!(!stored.windows(6).any(|window| window == b"school"));
            assert_eq!(attachment.contents().await?.to_vec(), photo);
            Ok(())
        })
        .await
        .unwrap();
}

/// PostgreSQL's row-level security, as a role that it holds, keeps one organization's rows from
/// another's even where the guard is off. Elsewhere there's nothing to prove.
#[tokio::test]
async fn row_level_security_keeps_organizations_apart() {
    if !postgres() {
        return;
    }
    let cluster = cluster_with(1, |url, _| {
        base(url)
            .with_migrations(rls_migrations())
            .with_providers(|providers| {
                providers.add(OrganizationServiceProvider::<User>::new().row_level_security());
                providers.add(ChatServiceProvider::new());
            })
    })
    .await;
    let globex = cluster
        .app()
        .scope(async || organization("Globex").await)
        .await;
    cluster
        .on(0, async || {
            let bypasses: Option<bool> = db::query!(
                "select rolsuper or rolbypassrls from pg_roles where rolname = current_user"
            )
            .scalar()
            .await?;
            assert_eq!(
                bypasses,
                Some(false),
                "connect as a role row-level security holds"
            );
            let _disk = storage::fake("local")?;
            let sam = user("Sam").await;
            let thread = Thread::create().by(&sam).await?;
            let mut message = thread
                .send(&sam, "Acme only")
                .attach(Attachment::make("a.txt", "text/plain", b"acme".to_vec()))
                .await?;
            message.react(&sam, "👍").await?;
            Ok(())
        })
        .await
        .unwrap();

    // Every table's rows, as a raw query of each would read them...
    let counts = async || {
        let mut counts = Vec::new();
        for table in laravel_chat::TABLES {
            counts.push(without_organization_scope(db::table(table).count()).await?);
        }
        Ok::<_, laravel::Error>(counts)
    };
    let acme = cluster.on(0, counts).await.unwrap();
    let theirs = cluster
        .app()
        .scope(async || globex.execute(counts).await)
        .await
        .unwrap();

    assert_eq!(acme, [1, 1, 1, 1, 1]);
    assert_eq!(
        theirs,
        [0, 0, 0, 0, 0],
        "the guard is off, and the policy still hides Acme's rows"
    );
}

#[tokio::test]
async fn an_export_opens_the_bodies_and_a_purge_leaves_nothing() {
    let cluster = cluster(1).await;
    let acme = cluster.organization.clone();
    cluster
        .on(0, async || {
            let _disk = storage::fake("local")?;
            let (sam, alex) = (user("Sam").await, user("Alex").await);
            let thread = Thread::create()
                .name("School run")
                .by(&sam)
                .members([&alex])
                .await?;
            let mut message = thread
                .send(&sam, "Bring the permission slip")
                .attach(Attachment::make(
                    "slip.pdf",
                    "application/pdf",
                    b"%PDF slip".to_vec(),
                ))
                .await?;
            message.react(&alex, "👍").await?;

            let export = acme
                .export()
                .decrypting(MessageRow::body)
                .decrypting(ThreadRow::name)
                .decrypting(Attachment::name)
                .await?;
            for (table, rows) in laravel_chat::TABLES.into_iter().zip([1, 2, 1, 1, 1]) {
                assert_eq!(
                    export[table].as_array().map(Vec::len),
                    Some(rows),
                    "{table}"
                );
            }
            let export = export.to_string();
            for opened in ["Bring the permission slip", "School run", "slip.pdf"] {
                assert!(export.contains(opened), "{opened} in {export}");
            }

            acme.clone().purge().await?;

            let left = without_organization_scope(async {
                Ok::<_, laravel::Error>((
                    ThreadRow::query().count().await?,
                    MessageRow::query().count().await?,
                    Attachment::query().count().await?,
                ))
            })
            .await?;
            assert_eq!(left, (0, 0, 0));
            assert!(
                storage::default_disk()?
                    .missing(&acme.storage().path(&message.attachments[0].path))
                    .await?
            );
            Ok(())
        })
        .await
        .unwrap();
}

/// With another organization's thread and message in hand, every call finds nothing and changes
/// nothing.
#[tokio::test]
async fn another_organizations_thread_and_messages_are_out_of_reach() {
    let cluster = cluster(1).await;
    let acme = cluster.organization.clone();
    cluster
        .app()
        .scope(async || {
            let _disk = storage::fake("local")?;
            let globex = organization("Globex").await;
            let sam = user("Sam").await;
            let (thread, mut message) = acme
                .execute(async || {
                    let thread = Thread::create().by(&sam).await?;
                    let message = thread
                        .send(&sam, "Acme only")
                        .attach(Attachment::make("a.txt", "text/plain", b"acme".to_vec()))
                        .await?;
                    Ok::<_, laravel::Error>((thread, message))
                })
                .await?;

            globex
                .execute(async || {
                    let missing = Error::ThreadNotFound { thread: thread.id };
                    assert_eq!(error(thread.send(&sam, "In Globex").await), missing);
                    assert_eq!(error(thread.add_member(&sam).await), missing);
                    assert_eq!(error(thread.mark_read(&sam, 1).await), missing);
                    assert_eq!(error(message.react(&sam, "👍").await), missing);
                    assert_eq!(error(message.edit(&sam, "Rewritten").await), missing);
                    assert_eq!(error(message.delete(&sam).await), missing);
                    assert_eq!(error(thread.remove_member(&sam).await), missing);
                    assert!(Thread::find_in_organization(thread.id).await?.is_none());
                    assert!(Message::find_in_organization(message.id).await?.is_none());
                    assert!(thread.message(message.id).await?.is_none());
                    assert!(thread.messages().get().await?.is_empty());
                    assert!(thread.members().await?.is_empty());
                    assert!(!thread.has_member(&sam).await?);
                    assert_eq!(thread.unread_count(&sam).await?, 0);
                    assert!(sam.threads().await?.is_empty());
                    assert!(message.attachments[0].contents().await.is_err());
                    Ok::<_, laravel::Error>(())
                })
                .await?;

            acme.execute(async || {
                let kept = Message::find_in_organization(message.id)
                    .await?
                    .expect("Acme's message");
                assert_eq!(kept.body.as_deref(), Some("Acme only"));
                assert_eq!(&kept.attachments[0].contents().await?[..], b"acme");
                assert!(thread.has_member(&sam).await?);
                Ok(())
            })
            .await
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn outside_an_organization_every_call_fails_closed() {
    let cluster = cluster(1).await;
    let (thread, message, sam) = cluster
        .on(0, async || {
            let sam = user("Sam").await;
            let thread = Thread::create().by(&sam).await?;
            let message = thread.send(&sam, "In Acme").await?;
            Ok((thread, message, sam))
        })
        .await
        .unwrap();

    cluster
        .app()
        .scope(async || {
            let mut message = message.clone();
            let refusals = [
                Thread::find_in_organization(thread.id).await.map(drop),
                thread.send(&sam, "Outside").await.map(drop),
                thread.messages().get().await.map(drop),
                thread.message(message.id).await.map(drop),
                thread.members().await.map(drop),
                thread.has_member(&sam).await.map(drop),
                thread.add_member(&sam).await,
                thread.remove_member(&sam).await,
                thread.mark_read(&sam, 1).await,
                thread.unread_count(&sam).await.map(drop),
                sam.threads().await.map(drop),
                Message::find_in_organization(message.id).await.map(drop),
                message.seen().await.map(drop),
                message.seen_by().await.map(drop),
                message.react(&sam, "👍").await,
                message.edit(&sam, "Outside").await,
                message.delete(&sam).await,
            ];
            for (i, refused) in refusals.into_iter().enumerate() {
                let refused = refused.expect_err("fails closed");
                assert!(
                    refused.to_string().contains("No organization is current"),
                    "call {i}: {refused}"
                );
            }
        })
        .await;
}

#[tokio::test]
async fn another_organizations_message_id_is_taken_and_left_alone() {
    let cluster = cluster(1).await;
    let id = laravel::str::uuid7();
    let sam = cluster
        .on(0, async || {
            let sam = user("Sam").await;
            Thread::create()
                .by(&sam)
                .await?
                .send(&sam, "Acme's")
                .id(id)
                .await?;
            Ok(sam)
        })
        .await
        .unwrap();
    let globex = cluster
        .app()
        .scope(async || organization("Globex").await)
        .await;

    cluster
        .app()
        .scope(async || {
            globex
                .execute(async || {
                    let thread = Thread::create().by(&sam).await?;
                    assert_eq!(
                        error(thread.send(&sam, "Globex's").id(id).await),
                        Error::IdTaken { id }
                    );
                    Ok(())
                })
                .await
        })
        .await
        .unwrap();
    cluster
        .on(0, async || {
            let kept = Message::find_in_organization(id)
                .await?
                .expect("Acme's message");
            assert_eq!(kept.body.as_deref(), Some("Acme's"));
            Ok(())
        })
        .await
        .unwrap();
}

/// What [`Renamed`] found, in the organization it ran in.
static FOUND: Mutex<Vec<(Option<i64>, Option<String>)>> = Mutex::new(Vec::new());

/// A queued listener as an app writes one: it loads the thread its event names.
pub struct Renamed;

#[listener(queued)]
impl Renamed {
    fn middleware(_: &ThreadUpdated) -> InOrganization {
        InOrganization
    }

    async fn handle(event: Event<ThreadUpdated>) -> laravel::Result<()> {
        let thread = Thread::find_in_organization(event.thread_id).await?;
        let organization = Organization::current().map(|organization| organization.id);
        FOUND
            .lock()
            .unwrap()
            .push((organization, thread.and_then(|thread| thread.name)));
        Ok(())
    }
}

/// A chat event's queued listener, discovered as an app's is, runs in its thread's organization
/// with `InOrganization`: chat's events run their listeners as they're dispatched, inside
/// `organization.execute(..)`, so the job is made there. Held until the commit, it would run in
/// none, or in the outer organization when an outer transaction holds it, as Acme's holds
/// Globex's here. On PostgreSQL, with row-level security.
#[tokio::test]
async fn a_queued_listener_runs_in_its_threads_organization_wherever_it_was_dispatched() {
    let cluster = cluster_with(1, |url, _| {
        let app = if postgres() {
            base(url)
                .with_migrations(rls_migrations())
                .with_providers(|providers| {
                    providers.add(OrganizationServiceProvider::<User>::new().row_level_security());
                })
        } else {
            application(url)
        };
        app.with_providers(|providers| {
            providers.add(ChatServiceProvider::new());
        })
        .with_events(|events, _| {
            events.discover(env!("CARGO_CRATE_NAME"));
        })
    })
    .await;
    let acme = cluster.organization.clone();
    let globex = cluster
        .app()
        .scope(async || organization("Globex").await)
        .await;

    cluster
        .on(0, async || {
            let sam = user("Sam").await;
            let mut thread = Thread::create().by(&sam).await?;
            thread.rename(&sam, "School run").await
        })
        .await
        .unwrap();
    cluster
        .app()
        .scope(async || {
            let sam = user("Sam").await;
            let thread = globex
                .execute(async || Thread::create().by(&sam).await)
                .await?;
            acme.make_current();
            db::transaction(async |_| {
                globex
                    .execute(async || thread.clone().rename(&sam, "Globex's").await)
                    .await
            })
            .await
        })
        .await
        .unwrap();

    assert_eq!(
        *FOUND.lock().unwrap(),
        [
            (Some(acme.id), Some("School run".to_owned())),
            (Some(globex.id), Some("Globex's".to_owned())),
        ]
    );
}
