//! Threads with their own members: made once however often a client retries, joined and left,
//! listed by activity, with members of any key type.

mod common;

use common::{Agent, User, agent, cluster, customer, error, user};
use laravel::str::Uuid;
use laravel::testing::prelude::*;
use laravel_chat::prelude::*;

#[tokio::test]
async fn a_thread_has_its_own_members_and_its_creator() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (sam, alex, rose) = (user("Sam").await, user("Alex").await, user("Rose").await);

            let thread = Thread::create()
                .name("Parents")
                .by(&sam)
                .members([&alex, &sam])
                .await?;

            let members = thread.members().await?;
            assert_eq!(members.len(), 2, "the creator once, and Alex");
            assert!(members[0].is_model(&sam) && members[1].is_model(&alex));
            assert_eq!(thread.name.as_deref(), Some("Parents"));
            assert_eq!(thread.created_by_type.as_deref(), Some("user"));
            assert_eq!(thread.created_by_id, Some(sam.id.to_string()));
            assert!(thread.has_member(&alex).await? && !thread.has_member(&rose).await?);
            assert_eq!(
                Thread::find(thread.id).await?.map(|found| found.id),
                Some(thread.id)
            );
            assert!(matches!(
                error(Thread::find_or_fail(laravel::str::uuid7()).await),
                Error::ThreadNotFound { .. }
            ));
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_retried_create_makes_one_thread_on_any_server_and_anothers_id_is_refused() {
    let cluster = cluster(4).await;
    let (sam, alex) = cluster
        .on(0, async || Ok((user("Sam").await, user("Alex").await)))
        .await
        .unwrap();
    let id = laravel::str::uuid7();

    let made = cluster
        .race(12, |_| {
            let (sam, alex) = (sam.clone(), alex.clone());
            Box::pin(async move {
                Thread::create()
                    .id(id)
                    .by(&sam)
                    .members([&alex])
                    .await
                    .map(|thread| thread.id)
            })
        })
        .await;

    assert!(
        made.iter().all(|made| made.as_ref().ok() == Some(&id)),
        "{made:?}"
    );
    cluster
        .on(0, async || {
            let thread = Thread::find_or_fail(id).await?;
            assert_eq!(thread.members().await?.len(), 2);
            assert_eq!(
                error(Thread::create().id(id).by(&alex).await),
                Error::IdTaken { id }
            );
            assert_eq!(error(Thread::create().id(id).await), Error::IdTaken { id });
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn members_join_leave_and_come_back() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let (sam, rose) = (user("Sam").await, user("Rose").await);
            let thread = Thread::create().by(&sam).await?;

            thread.add_member(&rose).await?;
            thread.add_member(&rose).await?;
            assert_eq!(thread.members().await?.len(), 2);

            thread.send(&rose, "Hello").await?;
            thread.remove_member(&rose).await?;
            assert!(!thread.has_member(&rose).await?);
            assert!(rose.threads().await?.is_empty());
            assert!(matches!(
                error(thread.send(&rose, "Still here?").await),
                Error::NotAMember { .. }
            ));
            assert_eq!(thread.messages().get().await?.len(), 1, "her message stays");

            thread.add_member(&rose).await?;
            assert!(thread.has_member(&rose).await?);
            assert_eq!(rose.threads().await?.len(), 1);
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_participants_threads_come_latest_active_first() {
    let cluster = cluster(1).await;
    let (sam, alex, first) = cluster
        .on(0, async || {
            let (sam, alex) = (user("Sam").await, user("Alex").await);
            let first = Thread::create()
                .name("First")
                .by(&sam)
                .members([&alex])
                .await?;
            cluster.app().travel(1.minutes());
            Thread::create().name("Second").by(&sam).await?;
            assert_eq!(names(&sam).await?, ["Second", "First"]);
            Ok((sam, alex, first))
        })
        .await
        .unwrap();

    cluster.app().travel(1.minutes());
    cluster
        .on(0, async || {
            first.send(&sam, "Bump").await?;

            assert_eq!(names(&sam).await?, ["First", "Second"]);
            assert_eq!(names(&alex).await?, ["First"]);
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_big_inbox_comes_a_page_at_a_time() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let sam = user("Sam").await;
            for n in 1..=5 {
                Thread::create()
                    .name(format!("Thread {n}"))
                    .by(&sam)
                    .await?;
                cluster.app().travel(1.minutes());
            }

            let latest: Vec<_> = sam
                .threads()
                .limit(2)
                .await?
                .into_iter()
                .filter_map(|thread| thread.name)
                .collect();
            assert_eq!(latest, ["Thread 5", "Thread 4"]);
            let page = sam.threads().paginate(2).await?;
            assert_eq!((page.total(), page.last_page()), (5, 3));
            assert_eq!(page.items()[1].name.as_deref(), Some("Thread 4"));
            Ok(())
        })
        .await
        .unwrap();
}

async fn names(user: &User) -> laravel::Result<Vec<String>> {
    Ok(user
        .threads()
        .await?
        .into_iter()
        .filter_map(|thread| thread.name)
        .collect())
}

#[tokio::test]
async fn participants_may_have_uuid_and_string_keys() {
    let cluster = cluster(1).await;
    cluster
        .on(0, async || {
            let agent = agent("Dana").await;
            let customer = customer("kim@example.com").await;
            let sam = user("Sam").await;
            let thread = Thread::create()
                .by(&customer)
                .member(&agent)
                .member(&sam)
                .await?;

            let mut question = thread.send(&customer, "Where's my order?").await?;
            let answer = thread
                .send(&agent, "On its way")
                .reply_to(&question)
                .await?;
            question.react(&agent, "👀").await?;
            thread.mark_read(&agent, answer.seq).await?;

            assert_eq!(question.author_type, "customer");
            assert_eq!(question.author_id, "kim@example.com");
            assert_eq!(answer.author_id, agent.id.to_string());
            assert!(question.reactions[0].is_by(&agent));
            let author: Option<Agent> = answer.author().await?;
            assert_eq!(author.map(|author| author.id), Some(agent.id));
            assert_eq!(
                question
                    .author::<common::Customer>()
                    .await?
                    .map(|customer| customer.email),
                Some("kim@example.com".to_owned())
            );
            assert!(
                question.author::<Agent>().await?.is_none(),
                "another kind of model"
            );
            let members = thread.members().await?;
            let agents: Vec<Uuid> = members
                .iter()
                .filter(|member| member.is_model(&agent))
                .map(|member| member.participant_id.parse().unwrap())
                .collect();
            assert_eq!(agents, [agent.id]);
            assert_eq!(customer.threads().await?.len(), 1);
            Ok(())
        })
        .await
        .unwrap();
}
