//! Two independent Gateways share only PostgreSQL and a mock execution endpoint.
mod common;
use codex_gateway::{
    AppState,
    runtime::{RuntimeConfig, relay},
};
use common::*;
use serde_json::json;
use sqlx::PgPool;
use std::time::Duration;
use uuid::Uuid;

async fn pair(pool: &PgPool) -> (AppState, AppState, relay::Relay, relay::Relay) {
    let a = AppState::new(pool.clone(), true, RuntimeConfig::default());
    let b = AppState::new(pool.clone(), true, RuntimeConfig::default());
    let first = relay::start(&a).await.unwrap();
    let second = relay::start(&b).await.unwrap();
    (a, b, first, second)
}

#[sqlx::test(migrations = "./migrations")]
async fn tickets_are_atomic_across_gateways(pool: PgPool) {
    let (a, b, _one, _two) = pair(&pool).await;
    let token = login(&a, "owner@example.com").await;
    let (_, body) = call(&a, "POST", "/api/v1/ws-tickets", &token, None).await;
    let ticket = body["ticket"].as_str().unwrap();
    let (one, two) = tokio::join!(a.tickets.redeem(ticket), b.tickets.redeem(ticket));
    assert_ne!(one.unwrap().is_some(), two.unwrap().is_some());
}

#[sqlx::test(migrations = "./migrations")]
async fn cross_gateway_stream_workspace_and_approval(pool: PgPool) {
    let (a, b, _one, _two) = pair(&pool).await;
    let mock = mock_app_server().await;
    let token = login(&a, "owner@example.com").await;
    let (workspace, thread) = setup(&a, &token, Some(&mock.url)).await;
    let addr = spawn_gateway(b.clone()).await;
    let mut browser = connect(&a, addr, &token).await;
    let mut other = connect(&a, addr, &token).await;
    send(&mut browser, json!({"type":"subscribe","threadId":thread})).await;
    next_of_type(&mut browser, "subscribed").await;
    assert!(b.runtime.connected().await.is_empty());
    send(
        &mut browser,
        json!({"type":"subscribeWorkspace","workspaceId":workspace}),
    )
    .await;
    next_of_type(&mut browser, "subscribedWorkspace").await;
    let thread_id = Uuid::parse_str(&thread).unwrap();
    a.runtime
        .hub()
        .notify_workspace(workspace.parse().unwrap(), thread_id, "title");
    assert_eq!(
        next_of_type(&mut browser, "workspaceChanged").await["threadId"],
        thread
    );
    let large = "文".repeat(10000);
    a.runtime.hub().notify_thread(thread_id, &large);
    assert_eq!(
        next_of_type(&mut browser, "event").await["params"]["change"],
        large
    );
    post_turn(&a, &token, &thread, "APPROVAL from another node").await;
    let frame = next_of_type(&mut browser, "approvalRequest").await;
    let reply = json!({"type":"approvalResponse","requestId":frame["requestId"],"result":{"decision":"accept"}});
    send(&mut other, reply.clone()).await;
    assert!(
        next_of_type(&mut other, "error").await["message"]
            .as_str()
            .unwrap()
            .contains("not subscribed")
    );
    send(&mut browser, reply.clone()).await;
    next_of_type(&mut browser, "approvalAccepted").await;
    assert_eq!(
        next_of_type(&mut browser, "event").await["method"],
        "thread/tokenUsage/updated"
    );
    assert_eq!(
        next_of_type(&mut browser, "event").await["method"],
        "turn/completed"
    );
    send(&mut browser, reply).await;
    next_of_type(&mut browser, "error").await;
    assert_eq!(
        wait_for_turn(&a, &token, &thread, 0).await["status"],
        "completed"
    );
    assert_eq!(
        mock.responses
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r["id"] == APPROVAL_ID)
            .count(),
        1
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn stop_reaches_owner_only_for_members(pool: PgPool) {
    let (a, b, _one, _two) = pair(&pool).await;
    let mock = mock_app_server().await;
    let token = login(&a, "owner@example.com").await;
    let outsider = login(&b, "other@example.com").await;
    let (_, thread) = setup(&a, &token, Some(&mock.url)).await;
    post_turn(&a, &token, &thread, "SLOW task").await;
    let id: Uuid = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(id) = sqlx::query_scalar("SELECT id FROM turns WHERE status='running'")
                .fetch_optional(&pool)
                .await
                .unwrap()
            {
                break id;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let path = format!("/api/v1/turns/{id}/interrupt");
    assert_eq!(call(&b, "POST", &path, &outsider, None).await.0, 404);
    assert_eq!(call(&b, "POST", &path, &token, None).await.0, 202);
    assert_eq!(
        mock.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == "turn/interrupt")
            .count(),
        1
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn remote_watch_without_local_executor_is_removed_on_unsubscribe(pool: PgPool) {
    let (a, b, _one, _two) = pair(&pool).await;
    let token = login(&a, "member@example.com").await;
    let (_, thread) = setup(&a, &token, None).await;
    let mut browser = connect(&a, spawn_gateway(b.clone()).await, &token).await;
    send(&mut browser, json!({"type":"subscribe","threadId":thread})).await;
    next_of_type(&mut browser, "subscribed").await;
    assert!(b.runtime.connected().await.is_empty());
    send(
        &mut browser,
        json!({"type":"unsubscribe","threadId":thread}),
    )
    .await;
    next_of_type(&mut browser, "unsubscribed").await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM gateway_watches WHERE gateway=$1")
            .bind(b.gateway_id)
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn membership_is_checked_again_before_remote_approval(pool: PgPool) {
    let (a, b, _one, _two) = pair(&pool).await;
    let mock = mock_app_server().await;
    let token = login(&a, "owner@example.com").await;
    let (_, thread) = setup(&a, &token, Some(&mock.url)).await;
    let mut browser = connect(&a, spawn_gateway(b).await, &token).await;
    send(&mut browser, json!({"type":"subscribe","threadId":thread})).await;
    next_of_type(&mut browser, "subscribed").await;
    post_turn(&a, &token, &thread, "APPROVAL check access").await;
    let request = next_of_type(&mut browser, "approvalRequest").await;
    sqlx::query("DELETE FROM workspace_members")
        .execute(&pool)
        .await
        .unwrap();
    send(&mut browser,json!({"type":"approvalResponse","requestId":request["requestId"],"result":{"decision":"accept"}})).await;
    next_of_type(&mut browser, "error").await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM gateway_commands")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
}
