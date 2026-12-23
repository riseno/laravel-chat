//! The `organization` feature: each organization has threads of its own, behind
//! laravel-organization's guard and, on PostgreSQL, its row-level security, and bodies and files
//! are sealed with the organization's key.

#![cfg(feature = "organization")]

mod common;

use common::{User, base, cluster, cluster_with, error, organization, postgres, user};
use laravel::db;
use laravel::storage;
use laravel_chat::prelude::*;
use laravel_chat::{MessageRow, ThreadRow};
use laravel_organization::{OrganizationServiceProvider, without_organization_scope};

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
                    assert!(Thread::find(thread.id).await?.is_none());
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
            let sam = user("Sam").await;
            let thread = Thread::create().by(&sam).await?;
            let mut message = thread.send(&sam, "Acme only").await?;
            message.react(&sam, "👍").await?;
            Ok(())
        })
        .await
        .unwrap();

    let counts = async || {
        Ok::<_, laravel::Error>((
            without_organization_scope(ThreadRow::query().count()).await?,
            without_organization_scope(MessageRow::query().count()).await?,
        ))
    };
    let acme = cluster.on(0, counts).await.unwrap();
    let theirs = cluster
        .app()
        .scope(async || globex.execute(counts).await)
        .await
        .unwrap();

    assert_eq!(acme, (1, 1));
    assert_eq!(
        theirs,
        (0, 0),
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
            let thread = Thread::create().by(&sam).members([&alex]).await?;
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
                .await?
                .to_string();
            assert!(export.contains("Bring the permission slip"), "{export}");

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
