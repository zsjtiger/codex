//! Transaction and execution boundaries shared by chat and the local queue.
use codex_gateway::repositories::turns::{self, NewTurn};
use sqlx::PgPool;
use uuid::Uuid;

#[sqlx::test(migrations = "./migrations")]
async fn only_committed_turns_can_be_claimed(pool: PgPool) {
    let user_id: Uuid = sqlx::query_scalar(
        "INSERT INTO users(email,display_name) VALUES('author@example.test','Author') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let workspace: Uuid = sqlx::query_scalar(
        "INSERT INTO workspaces(slug,name) VALUES('turns','Turns') RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let thread: Uuid =
        sqlx::query_scalar("INSERT INTO threads(workspace_id) VALUES($1) RETURNING id")
            .bind(workspace)
            .fetch_one(&pool)
            .await
            .unwrap();
    let row = || NewTurn {
        input: "hello",
        model: Some("test"),
        effort: Some("low"),
        user_id,
        skills: &[],
        attachments: &[],
    };
    let mut tx = pool.begin().await.unwrap();
    turns::insert(&mut tx, thread, row()).await.unwrap();
    assert!(
        turns::claim_local(Uuid::new_v4(), &pool, thread)
            .await
            .unwrap()
            .is_none()
    );
    tx.rollback().await.unwrap();

    let mut tx = pool.begin().await.unwrap();
    let turn = turns::insert(&mut tx, thread, row()).await.unwrap();
    assert_eq!(turn.seq, 1);
    tx.commit().await.unwrap();
    assert_eq!(
        turns::claim_local(Uuid::new_v4(), &pool, thread)
            .await
            .unwrap(),
        Some((turn.id, false))
    );
    assert!(
        turns::claim_local(Uuid::new_v4(), &pool, thread)
            .await
            .unwrap()
            .is_none()
    );

    let loaded = turns::load_for_execution(&pool, turn.id).await.unwrap();
    assert_eq!(loaded.thread_id, thread);
    assert_eq!(loaded.workspace_id, workspace);
    assert_eq!(loaded.created_by, Some(user_id));
    assert_eq!(loaded.input, "hello");
    assert_eq!(loaded.model.as_deref(), Some("test"));
    assert_eq!(loaded.effort.as_deref(), Some("low"));
}
