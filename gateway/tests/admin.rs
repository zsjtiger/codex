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

#[sqlx::test(migrations = "./migrations")]
async fn plan_inheritance_and_dashboard(pool: PgPool) {
    let state = AppState::new(pool.clone(), false, RuntimeConfig::default());
    let (admin, id) = register(&state, "manager").await;
    let (token, user) = register(&state, "member").await;
    sqlx::query("UPDATE users SET platform_admin=true WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let plans = "/api/v1/admin/plans";
    let dashboard = "/api/v1/admin/dashboard?days=7";
    let account = format!("/api/v1/admin/users/{user}");
    let assign = format!("{account}/plan");
    for path in [plans, dashboard] {
        assert_eq!(
            call(&state, "GET", path, &token, None).await.0,
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        call(&state, "GET", plans, &admin, None)
            .await
            .1
            .as_array()
            .unwrap()
            .len(),
        3
    );
    for (actor, plan, status) in [
        (&token, "free", 403),
        (&admin, "unknown", 400),
        (&admin, "free", 204),
    ] {
        assert_eq!(
            call(
                &state,
                "PATCH",
                &assign,
                actor,
                Some(json!({"plan_id":plan}))
            )
            .await
            .0
            .as_u16(),
            status
        );
    }
    assert_eq!(
        call(
            &state,
            "PATCH",
            &format!("/api/v1/admin/users/{id}/plan"),
            &admin,
            Some(json!({"plan_id":"pro"}))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let update = format!("{plans}/free");
    let limits =
        json!({"daily_tokens":100,"monthly_tokens":null,"turns_per_minute":5,"max_active":1,"max_sandboxes":2,"daily_sandbox_seconds":3600,"storage_mib":100});
    assert_eq!(
        call(&state, "PATCH", &update, &token, Some(limits.clone()))
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&state, "PATCH", &update, &admin, Some(limits)).await.0,
        StatusCode::NO_CONTENT
    );
    let (ws, _) = setup(&state, &token, None).await;
    sqlx::query("INSERT INTO usage_records(workspace_id,user_id,input_tokens,output_tokens,estimated_usd,managed_model) VALUES($1::uuid,$2,90,10,0.012,'demo')").bind(&ws).bind(user).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO usage_records(workspace_id,user_id,input_tokens,recorded_at) VALUES($1::uuid,$2,1,now()-interval '8 days')").bind(&ws).bind(user).execute(&pool).await.unwrap();
    assert!(codex_gateway::ratelimit::begin(&state, user).await.is_err());
    let personal =
        json!({"action":"set_quotas","daily_tokens":101,"monthly_tokens":null,"max_active":null,"max_sandboxes":0,"storage_mib":50});
    assert_eq!(
        call(&state, "PATCH", &account, &admin, Some(personal))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    codex_gateway::ratelimit::begin(&state, user)
        .await
        .unwrap()
        .rollback()
        .await
        .unwrap();
    let (_, users) = call(&state, "GET", "/api/v1/admin/users?q=member", &admin, None).await;
    assert_eq!(users["plans"]["free"]["daily_tokens"], 100);
    assert_eq!(users["plans"]["free"]["max_sandboxes"], 2);
    assert_eq!(users["plans"]["free"]["daily_sandbox_seconds"], 3600);
    assert_eq!(users["plans"]["free"]["storage_mib"], 100);
    assert_eq!(users["users"][0]["max_sandboxes"], 0);
    assert_eq!(users["users"][0]["storage_mib"], 50);
    assert_eq!(users["users"][0]["sandbox_active"], 0);
    assert_eq!(users["users"][0]["plan_id"], "free");
    assert_eq!(
        call(
            &state,
            "PATCH",
            &assign,
            &admin,
            Some(json!({"plan_id":null}))
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    let (_, audit) = call(&state, "GET", "/api/v1/admin/audit", &admin, None).await;
    assert_eq!(audit[0]["details"]["old_plan"], "free");
    assert_eq!(audit[2]["details"]["current"]["daily_tokens"], 100);
    let (status, data) = call(&state, "GET", dashboard, &admin, None).await;
    assert_eq!(status, StatusCode::OK, "{data}");
    assert_eq!(data["trend"].as_array().unwrap().len(), 7);
    assert_eq!(data["trend"][0]["input"], 0);
    assert_eq!(data["trend"][6]["signups"], 2);
    assert_eq!(data["trend"][6]["input"], 90);
    assert_eq!(data["active"], 1);
    assert_eq!(data["models"][0]["cost"], 0.012);
    assert_eq!(
        call(
            &state,
            "GET",
            "/api/v1/admin/dashboard?days=999",
            &admin,
            None
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn execution_controls_and_heartbeat(pool: PgPool) {
    let mock = mock_app_server().await;
    let state = AppState::new(pool.clone(), false, RuntimeConfig::default());
    let (admin, id) = register(&state, "manager").await;
    let (member, _) = register(&state, "member").await;
    sqlx::query("UPDATE users SET platform_admin=true WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let (_, thread) = setup(&state, &member, Some(&mock.url)).await;
    let list = "/api/v1/admin/runtimes";
    let jobs = "/api/v1/admin/jobs";
    let beat = "/api/v1/workers/heartbeat";
    for path in [list, jobs] {
        assert_eq!(
            call(&state, "GET", path, &member, None).await.0,
            StatusCode::FORBIDDEN
        );
    }
    let (status, rows) = call(&state, "GET", list, &admin, None).await;
    assert_eq!(status, StatusCode::OK, "{rows}");
    assert!(!rows.to_string().contains(&mock.url));
    let control = format!("{list}/{}", rows[0]["id"].as_str().unwrap());
    let action = |a: &str| call(&state, "POST", &control, &admin, Some(json!({"action":a})));
    assert_eq!(
        call(
            &state,
            "POST",
            &control,
            &member,
            Some(json!({"action":"pause"}))
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(action("pause").await.0, StatusCode::OK);
    let path = format!("/api/v1/threads/{thread}/turns");
    for _ in 0..2 {
        let (status, _) = call(
            &state,
            "POST",
            &path,
            &member,
            Some(json!({"input":"sensitive message"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }
    let (_, tasks) = call(&state, "GET", jobs, &admin, None).await;
    assert_eq!(tasks[0]["status"], "queued");
    assert!(!tasks.to_string().contains("sensitive message"));
    let stop = format!("{jobs}/{}/stop", tasks[1]["id"].as_str().unwrap());
    assert_eq!(
        call(&state, "POST", &stop, &member, None).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(&state, "POST", &stop, &admin, None).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&state, "POST", &stop, &admin, None).await.0,
        StatusCode::CONFLICT
    );
    assert!(mock.requests.lock().unwrap().is_empty());
    assert_eq!(action("read_only").await.0, StatusCode::OK);
    assert_eq!(action("resume").await.0, StatusCode::OK);
    assert_eq!(
        wait_for_turn(&state, &member, &thread, 1).await["status"],
        "completed"
    );
    let requests = mock.requests.lock().unwrap().clone();
    let starts: Vec<_> = requests
        .iter()
        .filter(|(name, _)| name == "turn/start")
        .collect();
    assert_eq!(starts.len(), 1);
    assert_eq!(
        starts[0].1["sandboxPolicy"],
        json!({"type":"readOnly","networkAccess":false})
    );
    let (_, running) = call(
        &state,
        "POST",
        &path,
        &member,
        Some(json!({"input":"SLOW interrupt me"})),
    )
    .await;
    let running_id = running["id"].as_str().unwrap();
    for _ in 0..100 {
        let (_, rows) = call(&state, "GET", jobs, &admin, None).await;
        if rows[0]["status"] == "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert_eq!(
        call(
            &state,
            "POST",
            &format!("{jobs}/{running_id}/stop"),
            &admin,
            None
        )
        .await
        .0,
        StatusCode::NO_CONTENT
    );
    assert!(
        mock.requests
            .lock()
            .unwrap()
            .iter()
            .any(|(method, _)| method == "turn/interrupt")
    );
    wait_for_turn(&state, &member, &thread, 2).await;
    let (_, issued) = action("issue_monitor").await;
    let token = issued["token"].as_str().unwrap();
    let metrics = json!({"cores":4,"load_one":0.4,"memory_total_mb":8000,"memory_available_mb":5000,"disk_free_mb":2000,"service_reachable":true});
    assert_eq!(
        call(&state, "POST", beat, &admin, Some(metrics.clone()))
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(&state, "POST", beat, token, Some(metrics.clone()))
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let (_, rows) = call(&state, "GET", list, &admin, None).await;
    assert_eq!(rows[0]["online"], true);
    assert_eq!(rows[0]["connected"], true);
    assert_eq!(rows[0]["cores"], 4);
    assert!(!rows.to_string().contains(token));
    sqlx::query("UPDATE worker_monitors SET last_seen=now()-interval '91 seconds'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        call(&state, "GET", list, &admin, None).await.1[0]["online"],
        false
    );
    assert_eq!(action("revoke_monitor").await.0, StatusCode::OK);
    assert_eq!(
        call(&state, "POST", beat, token, Some(metrics)).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (_, audit) = call(&state, "GET", "/api/v1/admin/audit", &admin, None).await;
    assert!(!audit.to_string().contains(token));
    assert_eq!(audit[0]["details"]["operation"], "revoke_monitor");
}

#[sqlx::test(migrations = "./migrations")]
async fn pool_requires_dedicated_credentials_and_never_falls_back(pool: PgPool) {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{Message, client::IntoClientRequest},
    };
    let state = AppState::new(pool.clone(), false, RuntimeConfig::default());
    let (admin, id) = register(&state, "manager").await;
    let (member, _) = register(&state, "member").await;
    sqlx::query("UPDATE users SET platform_admin=true WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let (ws, _) = setup(&state, &member, None).await;
    let list = "/api/v1/admin/runtimes";
    let (_, rows) = call(&state, "GET", list, &admin, None).await;
    let env = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["workspace"] == "Runtime")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let create = format!("{list}/{env}");
    let action = Some(json!({"action":"create_pool"}));
    assert_eq!(
        call(&state, "POST", &create, &member, action.clone())
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let (_, created) = call(&state, "POST", &create, &admin, action).await;
    let token = created["token"].as_str().unwrap();
    let pool_id = created["id"].as_str().unwrap();
    let (_, thread) = call(
        &state,
        "POST",
        &format!("/api/v1/workspaces/{ws}/threads"),
        &member,
        Some(json!({"environment_id":pool_id})),
    )
    .await;
    let path = format!("/api/v1/threads/{}/turns", thread["id"].as_str().unwrap());
    let (_, job) = call(
        &state,
        "POST",
        &path,
        &member,
        Some(json!({"input":"test"})),
    )
    .await;
    let server = spawn_gateway(state.clone()).await;
    let request = |credential: &str| {
        let mut req = format!("ws://{server}/api/v1/workers/execute/{pool_id}/node-1")
            .into_client_request()
            .unwrap();
        req.headers_mut().insert(
            "authorization",
            format!("Bearer {credential}").parse().unwrap(),
        );
        req
    };
    assert!(connect_async(request(&admin)).await.is_err());
    assert_eq!(
        call(&state, "GET", &path, &member, None).await.1[0]["status"],
        "queued"
    );
    assert!(connect_async(request(token)).await.is_err());
    let mut isolated = request(token);
    isolated.headers_mut().insert("x-baize-sandbox", "turn-v1".parse().unwrap());
    let (mut socket, _) = connect_async(isolated.clone()).await.unwrap();
    let frame = socket.next().await.unwrap().unwrap();
    let assignment: serde_json::Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
    assert_eq!(assignment["thread"], thread["id"]);
    assert!(job["created_by"].is_string());
    assert_eq!(assignment["owner"], job["created_by"]);
    // The second gateway has no local worker connection, but sees the active slot.
    let peer = AppState::new(pool.clone(), false, RuntimeConfig::default());
    assert_eq!(codex_gateway::runtime::executor::recover(&peer).await.unwrap(), 0);
    let (_, rows) = call(&peer, "GET", list, &admin, None).await;
    let remote = rows.as_array().unwrap().iter().find(|row| row["id"] == pool_id).unwrap();
    assert_eq!(remote["connected"], true);
    assert_eq!(remote["slots"][0]["name"], "node-1");
    assert_eq!(remote["slots"][0]["job"], job["id"]);
    assert_eq!(remote["slots"][0]["gateway_id"], state.gateway_id.to_string());
    let mut started = false;
    for _ in 0..8 {
        let msg = tokio::time::timeout(std::time::Duration::from_secs(4), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
        if value["method"] == "initialized" {
            continue;
        }
        let result = match value["method"].as_str().unwrap() {
            "initialize" => json!({}),
            "thread/start" => json!({"thread":{"id":"worker-thread"}}),
            "turn/start" => {
                started = true;
                break;
            }
            method => panic!("unexpected {method}"),
        };
        socket
            .send(Message::Text(
                json!({"id":value["id"],"result":result}).to_string().into(),
            ))
            .await
            .unwrap();
    }
    assert!(started);
    socket.close(None).await.unwrap();
    let failed = wait_for_turn(&state, &member, thread["id"].as_str().unwrap(), 0).await;
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["id"], job["id"]);
    let (_, jobs) = call(&state, "GET", "/api/v1/admin/jobs", &admin, None).await;
    assert_eq!(jobs[0]["executor"], "node-1");
    assert!(jobs[0]["elapsed_ms"].is_number());
    let (_, audit) = call(&state, "GET", "/api/v1/admin/audit", &admin, None).await;
    assert!(!audit.to_string().contains(token));
    let rotate = format!("{list}/{pool_id}");
    assert_eq!(
        call(
            &state,
            "POST",
            &rotate,
            &admin,
            Some(json!({"action":"rotate_pool"}))
        )
        .await
        .0,
        StatusCode::OK
    );
    assert!(connect_async(isolated).await.is_err());
}

#[sqlx::test(migrations = "./migrations")]
async fn cluster_reports_live_slots_and_only_moves_fresh_jobs(pool: PgPool) {
    use codex_gateway::{repositories::workers, runtime::cluster};
    use futures_util::SinkExt;
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{Message, client::IntoClientRequest},
    };
    let state = AppState::new(pool.clone(), false, RuntimeConfig::default());
    let (admin, actor) = register(&state, "ops").await;
    let (member, user) = register(&state, "writer").await;
    sqlx::query("UPDATE users SET platform_admin=true WHERE id=$1")
        .bind(actor)
        .execute(&pool)
        .await
        .unwrap();
    let (ws, _) = setup(&state, &member, None).await;
    let path = "/api/v1/admin/cluster";
    assert_eq!(
        call(&state, "GET", path, &member, None).await.0,
        StatusCode::FORBIDDEN
    );
    cluster::heartbeat(&state).await.unwrap();
    sqlx::query("INSERT INTO gateway_nodes(id,last_seen) VALUES(gen_random_uuid(),now()-interval '2 minutes')").execute(&pool).await.unwrap();
    let hash = codex_gateway::auth::hash_token("exec_cluster_test");
    let env:Uuid=sqlx::query_scalar("INSERT INTO environments(workspace_id,name,endpoint,executor_hash,private_sandboxes,dispatch_paused)
        VALUES($1::uuid,'Private','worker://pool',$2,true,true) RETURNING id")
        .bind(ws).bind(&hash).fetch_one(&pool).await.unwrap();
    let job:Uuid=sqlx::query_scalar("WITH th AS (INSERT INTO threads(environment_id,workspace_id,created_by)
        SELECT id,workspace_id,$2 FROM environments WHERE id=$1 RETURNING id)
        INSERT INTO turns(thread_id,created_by,seq,input) SELECT id,$2,1,'PRIVATE_TEST_MESSAGE' FROM th RETURNING id")
        .bind(env).bind(user).fetch_one(&pool).await.unwrap();
    let server = spawn_gateway(state.clone()).await;
    let mut req = format!("ws://{server}/api/v1/workers/execute/{env}/alpha")
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("authorization", "Bearer exec_cluster_test".parse().unwrap());
    req.headers_mut()
        .insert("x-baize-sandbox", "turn-v1".parse().unwrap());
    let (mut sock, _) = connect_async(req).await.unwrap();
    sock.send(Message::Ping(b"bz1:[4,1.2,4096,2048,8000]".to_vec().into()))
        .await
        .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(4), async {
        loop {
            let count: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM worker_sessions WHERE metrics IS NOT NULL",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            if count == 1 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let (status, view) = call(&state, "GET", path, &admin, None).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["nodes"][1]["online"], false);
    assert_eq!(view["workers"][0]["metrics"]["available"], 2048);
    assert_eq!(view["jobs"][0]["movable"], true);
    assert!(!view.to_string().contains("PRIVATE_TEST_MESSAGE"));
    assert!(!view.to_string().contains(&hash));
    let assign = format!("/api/v1/admin/jobs/{job}/assign");
    let pin = Some(json!({"worker":"alpha","expected":""}));
    assert_eq!(
        call(&state, "POST", &assign, &member, pin.clone()).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        call(
            &state,
            "POST",
            &assign,
            &admin,
            Some(json!({"worker":"missing","expected":""}))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        call(&state, "POST", &assign, &admin, pin.clone()).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(&state, "POST", &assign, &admin, pin).await.0,
        StatusCode::CONFLICT
    );
    let key = (env, "beta".to_string());
    let session = Uuid::new_v4();
    workers::register(&pool, &key, state.gateway_id, session)
        .await
        .unwrap();
    let move_to = Some(json!({"worker":"beta","expected":"alpha"}));
    assert_eq!(
        call(&state, "POST", &assign, &admin, move_to).await.0,
        StatusCode::NO_CONTENT
    );
    sqlx::query("UPDATE environments SET dispatch_paused=false WHERE id=$1")
        .bind(env)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        workers::claim(&pool, &key, &hash, session)
            .await
            .unwrap()
            .unwrap()
            .0,
        job
    );
    assert_eq!(
        call(
            &state,
            "POST",
            &assign,
            &admin,
            Some(json!({"worker":"","expected":"beta"}))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM platform_audit WHERE action='assign_job'"
        )
        .fetch_one(&pool)
        .await
        .unwrap(),
        2
    );
}
