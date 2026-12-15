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
    use codex_gateway::ratelimit::allow;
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
