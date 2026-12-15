use codex_gateway::{
    AppState,
    repositories::{leases, turns, workers},
    runtime::{RuntimeConfig, executor},
};
use sqlx::PgPool;
use uuid::Uuid;

fn gateway(pool: &PgPool) -> AppState {
    AppState::new(pool.clone(), false, RuntimeConfig::default())
}

async fn queue(pool: &PgPool) -> Uuid {
    sqlx::query_scalar(
        "WITH ws AS (INSERT INTO workspaces(slug,name) VALUES('demo','Demo') RETURNING id),
        th AS (INSERT INTO threads(workspace_id) SELECT id FROM ws RETURNING id)
        INSERT INTO turns(thread_id,seq,input) SELECT id,1,'first' FROM th RETURNING thread_id",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn two_gateways_share_a_queue_and_settle_once(pool: PgPool) {
    let a = gateway(&pool);
    let b = gateway(&pool);
    let thread = queue(&pool).await;
    let (one, two) = tokio::join!(
        turns::claim_local(a.gateway_id, &pool, thread),
        turns::claim_local(b.gateway_id, &pool, thread)
    );
    let (leader, peer, id) = match (one.unwrap(), two.unwrap()) {
        (Some((id, _)), None) => (a, b, id),
        (None, Some((id, _))) => (b, a, id),
        other => panic!("expected one winner, got {other:?}"),
    };
    assert_eq!(executor::recover(&peer).await.unwrap(), 0);
    assert!(!leases::renew(&pool, peer.gateway_id, id).await.unwrap());
    assert!(leases::renew(&pool, leader.gateway_id, id).await.unwrap());
    leases::transition(
        &pool,
        leader.gateway_id,
        id,
        "running",
        None,
        Some("rpc-id"),
        (0, 0),
    )
    .await
    .unwrap();
    sqlx::query("INSERT INTO turns(thread_id,seq,input) VALUES($1,2,'second')")
        .bind(thread)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(executor::recover(&peer).await.unwrap(), 0);
    assert!(
        turns::claim_local(peer.gateway_id, &pool, thread)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        leases::transition(&pool, peer.gateway_id, id, "failed", None, None, (1, 1))
            .await
            .is_err()
    );
    leases::transition(
        &pool,
        leader.gateway_id,
        id,
        "completed",
        None,
        None,
        (2, 3),
    )
    .await
    .unwrap();
    assert!(
        leases::transition(
            &pool,
            leader.gateway_id,
            id,
            "completed",
            None,
            None,
            (2, 3)
        )
        .await
        .is_err()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM usage_records")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    assert!(
        turns::claim_local(peer.gateway_id, &pool, thread)
            .await
            .unwrap()
            .is_some()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn expired_owner_cannot_revive_or_overwrite_recovered_work(pool: PgPool) {
    let a = gateway(&pool);
    let b = gateway(&pool);
    let thread = queue(&pool).await;
    let (id, _) = turns::claim_local(a.gateway_id, &pool, thread)
        .await
        .unwrap()
        .unwrap();
    sqlx::query("UPDATE turns SET lease_until=now()-interval '1 minute'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(!leases::renew(&pool, a.gateway_id, id).await.unwrap());
    assert!(
        leases::transition(&pool, a.gateway_id, id, "running", None, None, (0, 0))
            .await
            .is_err()
    );
    let (one, two) = tokio::join!(executor::recover(&a), executor::recover(&b));
    assert_eq!(one.unwrap() + two.unwrap(), 1);
    assert!(
        leases::transition(&pool, a.gateway_id, id, "completed", None, None, (1, 1))
            .await
            .is_err()
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM turns")
            .fetch_one(&pool)
            .await
            .unwrap(),
        "failed"
    );
    assert!(
        turns::claim_local(b.gateway_id, &pool, thread)
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn only_current_worker_session_can_renew_claim_or_release(pool: PgPool) {
    let env:Uuid=sqlx::query_scalar("WITH ws AS (INSERT INTO workspaces(slug,name) VALUES('demo','Demo') RETURNING id)
        INSERT INTO environments(workspace_id,name,endpoint,executor_hash) SELECT id,'demo','worker://pool','test' FROM ws RETURNING id")
        .fetch_one(&pool).await.unwrap();
    let key = (env, "slot".to_string());
    let a = gateway(&pool);
    let b = gateway(&pool);
    let first = Uuid::new_v4();
    let next = Uuid::new_v4();
    assert!(
        workers::register(&pool, &key, a.gateway_id, first)
            .await
            .unwrap()
    );
    assert!(
        !workers::register(&pool, &key, b.gateway_id, next)
            .await
            .unwrap()
    );
    assert!(workers::heartbeat(&pool, &key, first).await.unwrap());
    sqlx::query("UPDATE worker_sessions SET lease_until=now()-interval '1 second'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(!workers::heartbeat(&pool, &key, first).await.unwrap());
    assert!(
        workers::register(&pool, &key, b.gateway_id, next)
            .await
            .unwrap()
    );
    workers::release(&pool, &key, first).await.unwrap();
    assert!(workers::claim(&pool, &key, "test", first).await.is_err());
    assert!(workers::heartbeat(&pool, &key, next).await.unwrap());
}
