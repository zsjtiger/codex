mod common;
use axum::http::StatusCode;
use codex_gateway::{AppState, runtime::RuntimeConfig};
use common::*;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

async fn register(state: &AppState, name: &str) -> (String, Uuid) {
    let (status, data) = call(
        state,
        "POST",
        "/api/v1/auth/users",
        "",
        Some(json!({
            "username":name,"password":"test-account-123","email":format!("{name}@example.test")
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{data}");
    (
        data["token"].as_str().unwrap().into(),
        data["user"]["id"].as_str().unwrap().parse().unwrap(),
    )
}

#[sqlx::test(migrations = "./migrations")]
async fn platform_access_is_separate_from_workspace_roles(pool: PgPool) {
    let state = AppState::new(pool.clone(), true, RuntimeConfig::default());
    let (token, id) = register(&state, "manager").await;
    let (member, other) = register(&state, "member").await;
    setup(&state, &member, None).await;
    let path = "/api/v1/admin/users";
    let audit = "/api/v1/admin/audit";
    let target = format!("{path}/{other}");
    sqlx::query("UPDATE users SET platform_admin=true WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    for url in [path, audit] {
        assert_eq!(
            call(&state, "GET", url, "", None).await.0,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            call(&state, "GET", url, &member, None).await.0,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        call(
            &state,
            "POST",
            "/api/v1/auth/sessions",
            "",
            Some(json!({"email":"manager@example.test"}))
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    let disable = Some(json!({"action":"disable"}));
    assert_eq!(
        call(&state, "PATCH", &target, &member, disable.clone())
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &state,
            "PATCH",
            &format!("{path}/{id}"),
            &token,
            disable.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (status, list) = call(&state, "GET", "/api/v1/admin/users?q=mem", &token, None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["matched"], 1);
    assert_eq!(list["users"][0]["id"], other.to_string());
    assert!(!list.to_string().contains("password"));
    assert_eq!(
        call(&state, "PATCH", &target, &token, disable).await.0,
        StatusCode::NO_CONTENT
    );
    let login = Some(json!({"username":"member","password":"test-account-123"}));
    let sessions = "/api/v1/auth/sessions";
    assert_eq!(
        call(&state, "POST", sessions, "", login.clone()).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(
            &state,
            "PATCH",
            &target,
            &token,
            Some(json!({"action":"enable"}))
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&state, "GET", "/api/v1/me", &member, None).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, session) = call(&state, "POST", sessions, "", login).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(
        call(
            &state,
            "PATCH",
            &target,
            &token,
            Some(json!({"action":"revoke"}))
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(
            &state,
            "GET",
            "/api/v1/me",
            session["token"].as_str().unwrap(),
            None
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&state, "GET", audit, &token, None)
            .await
            .1
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn limits_are_shared_and_resettable(pool: PgPool) {
    let a = AppState::new(pool.clone(), false, RuntimeConfig::default());
    let b = AppState::new(pool.clone(), false, RuntimeConfig::default());
    let (token, id) = register(&a, "manager").await;
    let (_, target) = register(&a, "member").await;
    sqlx::query("UPDATE users SET platform_admin=true WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let path = format!("/api/v1/admin/users/{target}");
    for limit in [-1, 10001] {
        assert_eq!(
            call(
                &a,
                "PATCH",
                &path,
                &token,
                Some(json!({"action":"set_limit","limit":limit}))
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        call(
            &a,
            "PATCH",
            &path,
            &token,
            Some(json!({"action":"set_limit","limit":1}))
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    async fn allow(state: &AppState, user: Uuid) -> Result<bool, sqlx::Error> {
        let mut tx = state.pool.begin().await?;
        let allowed = codex_gateway::ratelimit::admit(state, &mut tx, user).await?;
        tx.commit().await?;
        Ok(allowed)
    }
    let (first, second) = tokio::join!(allow(&a, target), allow(&b, target));
    assert_ne!(first.unwrap(), second.unwrap());
    assert_eq!(
        call(
            &a,
            "PATCH",
            &path,
            &token,
            Some(json!({"action":"reset_limit"}))
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert!(allow(&b, target).await.unwrap());
}

#[sqlx::test(migrations = "./migrations")]
async fn quotas_cover_memory_and_scheduled_jobs(pool: PgPool) {
    let state = AppState::new(pool.clone(), false, RuntimeConfig::default());
    let (admin, id) = register(&state, "manager").await;
    let (token, member) = register(&state, "member").await;
    sqlx::query("UPDATE users SET platform_admin=true WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let (ws, thread) = setup(&state, &token, None).await;
    let path = format!("/api/v1/admin/users/{member}");
    let (_, task) = call(
        &state,
        "POST",
        &format!("/api/v1/workspaces/{ws}/scheduled-tasks"),
        &token,
        Some(json!({"name":"Check","prompt":"Hello","frequency":"hourly","time_of_day":"00:30"})),
    )
    .await;
    let run = format!(
        "/api/v1/scheduled-tasks/{}/run",
        task["id"].as_str().unwrap()
    );
    sqlx::query("INSERT INTO turns(thread_id,seq,input,created_by) VALUES($1::uuid,1,'Hi',$2)")
        .bind(&thread)
        .bind(member)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO usage_records(workspace_id,user_id,input_tokens,output_tokens) VALUES($1::uuid,$2,8,2)").bind(&ws).bind(member).execute(&pool).await.unwrap();
    for (daily, monthly, active, expected) in [
        (-1, 11, 2, 400),
        (11, 11, 1, 429),
        (10, 11, 2, 429),
        (11, 10, 2, 429),
        (11, 11, 2, 200),
    ] {
        let (status,body) = call(&state,"PATCH",&path,&admin,Some(json!({"action":"set_quotas","daily_tokens":daily,"monthly_tokens":monthly,"max_active":active}))).await;
        if expected == 400 {
            assert_eq!(status, StatusCode::BAD_REQUEST);
            continue;
        }
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        if expected == 200 {
            let tx = codex_gateway::ratelimit::begin(&state, member)
                .await
                .unwrap();
            tx.rollback().await.unwrap();
            continue;
        }
        assert_eq!(
            call(&state, "POST", &run, &token, None).await.0,
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(
            call(
                &state,
                "POST",
                "/api/v1/me/memory/from-chat",
                &token,
                Some(json!({"thread_id":thread}))
            )
            .await
            .0,
            StatusCode::TOO_MANY_REQUESTS
        );
    }
    let (_, audit) = call(&state, "GET", "/api/v1/admin/audit", &admin, None).await;
    assert_eq!(audit[0]["details"]["previous"]["monthly_tokens"], 10);
    assert_eq!(audit[0]["details"]["current"]["monthly_tokens"], 11);
    assert_eq!(
        call(
            &state,
            "PATCH",
            &path,
            &admin,
            Some(json!({"action":"disable"}))
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    sqlx::query("UPDATE scheduled_tasks SET next_run_at=now()-interval '1 minute'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        codex_gateway::runtime::schedule::run_due(&state)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM threads")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn model_keys_are_write_only_and_audited(pool: PgPool) {
    let state = AppState::new(pool.clone(), false, RuntimeConfig::default()).with_code(
        codex_gateway::code::CodeConfig {
            key: Some([5; 32]),
            ..Default::default()
        },
    );
    let (token, id) = register(&state, "manager").await;
    let (member, _) = register(&state, "member").await;
    sqlx::query("UPDATE users SET platform_admin=true WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let path = "/api/v1/admin/models";
    let model = json!({"action":"save_model","model":"demo","input_price":1.2,"output_price":3,"enabled":true,"admins_only":false});
    assert_eq!(
        call(&state, "POST", path, &member, Some(model.clone()))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&state, "POST", path, &token, Some(model)).await.0,
        StatusCode::NO_CONTENT
    );
    let (_, data) = call(&state, "GET", path, &token, None).await;
    let secret = "dummy-api-key";
    let mut key = json!({"action":"add_key","model":"demo","label":"primary","provider":"http://invalid","key":secret});
    assert_eq!(
        call(&state, "POST", path, &token, Some(key.clone()))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    key["provider"] = data["providers"][0].clone();
    assert_eq!(
        call(&state, "POST", path, &token, Some(key)).await.0,
        StatusCode::NO_CONTENT
    );
    let (_, data) = call(&state, "GET", path, &token, None).await;
    assert!(!data.to_string().contains(secret));
    let key = &data["models"][0]["keys"][0];
    assert_eq!(key["label"], "primary");
    assert_eq!(
        call(
            &state,
            "POST",
            path,
            &token,
            Some(json!({"action":"remove_key","id":key["id"]}))
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let (_, audit) = call(&state, "GET", "/api/v1/admin/audit", &token, None).await;
    assert!(!audit.to_string().contains(secret));
    assert_eq!(audit[0]["details"]["operation"], "remove_key");
}
