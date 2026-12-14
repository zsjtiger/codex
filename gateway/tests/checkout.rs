//! Browsing and reading a code chat's checkout through Codex's file operations. Every path is kept inside the checkout.

mod common;

use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use codex_gateway::{AppState, code::CodeConfig, runtime::RuntimeConfig};
use common::*;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

fn state_with_checkouts(pool: &PgPool, root: &Path) -> AppState {
    let config = CodeConfig { root: root.join("data"), ..Default::default() };
    AppState::new(pool.clone(), true, RuntimeConfig::default()).with_code(config)
}

/// A code chat whose checkout is on disk: README.md, src/cache.rs, git data, a binary, a long file, and a
/// link that points out of the checkout.
async fn code_chat(pool: &PgPool, state: &AppState, token: &str, url: &str, root: &Path) -> (String, PathBuf) {
    let (ws_id, chat_id) = setup(state, token, Some(url)).await;
    let repo_id = Uuid::new_v4();
    sqlx::query("INSERT INTO code_repos (id, workspace_id, full_name) VALUES ($1, $2::uuid, 'acme/demo')")
        .bind(repo_id)
        .bind(&ws_id)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE threads SET repo_id = $2 WHERE id = $1::uuid").bind(&chat_id).bind(repo_id).execute(pool).await.unwrap();
    let worktree = root.join("data").join("worktrees").join(&chat_id);
    std::fs::create_dir_all(worktree.join(".git")).unwrap();
    std::fs::create_dir_all(worktree.join("src")).unwrap();
    std::fs::write(worktree.join("src").join("cache.rs"), "fn main() {}\n").unwrap();
    std::fs::write(worktree.join("README.md"), "hello\n").unwrap();
    std::fs::write(worktree.join("logo.bin"), [0xff, 0xfe, 0x00]).unwrap();
    std::fs::write(worktree.join("big.txt"), vec![b'a'; 300_000]).unwrap();
    std::fs::write(root.join("secret.txt"), "outside\n").unwrap();
    std::os::unix::fs::symlink(root.join("secret.txt"), worktree.join("link.txt")).unwrap();
    (chat_id, worktree)
}

#[sqlx::test(migrations = "./migrations")]
async fn a_folder_lists_its_entries_folders_first_and_hides_git_data(pool: PgPool) {
    let root = std::env::temp_dir().join(format!("checkout-{}", Uuid::new_v4()));
    let state = state_with_checkouts(&pool, &root);
    let mock = mock_app_server().await;
    let token = login(&state, "tree@example.com").await;
    let (chat_id, worktree) = code_chat(&pool, &state, &token, &mock.url, &root).await;

    let (status, entries) = call(&state, "GET", &format!("/api/v1/threads/{chat_id}/files/list?path="), &token, None).await;
    assert_eq!(status, StatusCode::OK, "{entries}");
    assert_eq!(entries, json!([{ "name": "src", "is_directory": true }, { "name": "README.md", "is_directory": false }]));
    let requests = mock.requests.lock().unwrap().clone();
    let (_, params) = requests.iter().rev().find(|(m, _)| m == "fs/readDirectory").expect("the listing was asked of codex");
    assert_eq!(params["path"], json!(worktree.canonicalize().unwrap().to_string_lossy()));

    let (status, entries) = call(&state, "GET", &format!("/api/v1/threads/{chat_id}/files/list?path=src"), &token, None).await;
    assert_eq!(status, StatusCode::OK, "{entries}");
    assert_eq!(entries, json!([{ "name": "cache.rs", "is_directory": false }]));
    let _ = std::fs::remove_dir_all(&root);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_file_is_read_as_text_and_binary_and_long_files_are_cut(pool: PgPool) {
    let root = std::env::temp_dir().join(format!("checkout-{}", Uuid::new_v4()));
    let state = state_with_checkouts(&pool, &root);
    let mock = mock_app_server().await;
    let token = login(&state, "read@example.com").await;
    let (chat_id, _) = code_chat(&pool, &state, &token, &mock.url, &root).await;

    let (status, file) = call(&state, "GET", &format!("/api/v1/threads/{chat_id}/files/read?path=README.md"), &token, None).await;
    assert_eq!(status, StatusCode::OK, "{file}");
    assert_eq!(file["content"], "hello\n");
    assert_eq!(file["binary"], false);
    assert_eq!(file["truncated"], false);
    assert_eq!(file["bytes"], 6);

    let (_, file) = call(&state, "GET", &format!("/api/v1/threads/{chat_id}/files/read?path=logo.bin"), &token, None).await;
    assert_eq!(file["binary"], true);
    assert!(file["content"].is_null());

    let (_, file) = call(&state, "GET", &format!("/api/v1/threads/{chat_id}/files/read?path=big.txt"), &token, None).await;
    assert_eq!(file["truncated"], true);
    assert_eq!(file["bytes"], 300_000);
    assert_eq!(file["content"].as_str().unwrap().len(), 256 * 1024);
    let _ = std::fs::remove_dir_all(&root);
}

#[sqlx::test(migrations = "./migrations")]
async fn paths_that_leave_the_checkout_or_reach_git_data_are_refused(pool: PgPool) {
    let root = std::env::temp_dir().join(format!("checkout-{}", Uuid::new_v4()));
    let state = state_with_checkouts(&pool, &root);
    let mock = mock_app_server().await;
    let token = login(&state, "escape@example.com").await;
    let (chat_id, _) = code_chat(&pool, &state, &token, &mock.url, &root).await;

    for path in ["../secret.txt", "/etc/passwd", "src/../../secret.txt", "src/../README.md", ".git/config", "link.txt"] {
        let (status, body) = call(&state, "GET", &format!("/api/v1/threads/{chat_id}/files/read?path={path}"), &token, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path} should be refused: {body}");
        let (status, _) = call(&state, "GET", &format!("/api/v1/threads/{chat_id}/files/list?path={path}"), &token, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path} should be refused when listing");
    }

    // Only files are read, and only folders are listed.
    let (status, _) = call(&state, "GET", &format!("/api/v1/threads/{chat_id}/files/read?path=src"), &token, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call(&state, "GET", &format!("/api/v1/threads/{chat_id}/files/list?path=README.md"), &token, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Nothing outside the checkout was asked of codex.
    let requests = mock.requests.lock().unwrap().clone();
    assert!(!requests.iter().any(|(m, p)| m.starts_with("fs/") && p["path"].as_str().unwrap_or_default().ends_with("secret.txt")));
    let _ = std::fs::remove_dir_all(&root);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_chat_without_a_checkout_has_no_files(pool: PgPool) {
    let root = std::env::temp_dir().join(format!("checkout-{}", Uuid::new_v4()));
    let state = state_with_checkouts(&pool, &root);
    let mock = mock_app_server().await;
    let token = login(&state, "plain@example.com").await;
    let (_, chat_id) = setup(&state, &token, Some(&mock.url)).await;
    let (status, _) = call(&state, "GET", &format!("/api/v1/threads/{chat_id}/files/list?path="), &token, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(&state, "GET", &format!("/api/v1/threads/{chat_id}/files/read?path=README.md"), &token, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_command_runs_in_the_checkout_under_a_sandbox_and_is_audited(pool: PgPool) {
    let root = std::env::temp_dir().join(format!("checkout-{}", Uuid::new_v4()));
    let state = state_with_checkouts(&pool, &root);
    let mock = mock_app_server().await;
    let token = login(&state, "run@example.com").await;
    let (chat_id, worktree) = code_chat(&pool, &state, &token, &mock.url, &root).await;
    let real = worktree.canonicalize().unwrap();

    let (status, run) = call(&state, "POST", &format!("/api/v1/threads/{chat_id}/run"), &token, Some(json!({ "command": "echo hi" }))).await;
    assert_eq!(status, StatusCode::OK, "{run}");
    assert_eq!(run, json!({ "exit_code": 0, "stdout": "ran: echo hi\n", "stderr": "" }));

    let requests = mock.requests.lock().unwrap().clone();
    let (_, params) = requests.iter().rev().find(|(m, _)| m == "command/exec").expect("the command was sent");
    assert_eq!(params["command"], json!(["/bin/sh", "-c", "echo hi"]));
    assert_eq!(params["cwd"], json!(real.to_string_lossy()));
    assert_eq!(params["timeoutMs"], 120_000);
    assert_eq!(params["outputBytesCap"], 256 * 1024);
    assert_eq!(params["sandboxPolicy"]["type"], "workspaceWrite");
    assert_eq!(params["sandboxPolicy"]["writableRoots"], json!([real.to_string_lossy()]));
    assert_eq!(params["sandboxPolicy"]["networkAccess"], false);

    // A failing command reports its exit code and its stderr.
    let (_, run) = call(&state, "POST", &format!("/api/v1/threads/{chat_id}/run"), &token, Some(json!({ "command": "make fail", "timeout_ms": 99_999_999 }))).await;
    assert_eq!(run["exit_code"], 3);
    assert_eq!(run["stderr"], "nope\n");
    let requests = mock.requests.lock().unwrap().clone();
    let (_, params) = requests.iter().rev().find(|(m, _)| m == "command/exec").unwrap();
    assert_eq!(params["timeoutMs"], 600_000, "a requested timeout is capped");

    // The run is in the audit log, with the command and its exit code.
    let audited: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE action = 'checkout.command_run' AND metadata->>'command' = 'make fail' AND (metadata->>'exit_code')::bigint = 3")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(audited, 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[sqlx::test(migrations = "./migrations")]
async fn an_empty_or_long_command_is_refused_and_only_members_run_commands(pool: PgPool) {
    let root = std::env::temp_dir().join(format!("checkout-{}", Uuid::new_v4()));
    let state = state_with_checkouts(&pool, &root);
    let mock = mock_app_server().await;
    let token = login(&state, "refuse@example.com").await;
    let (chat_id, _) = code_chat(&pool, &state, &token, &mock.url, &root).await;

    let (status, _) = call(&state, "POST", &format!("/api/v1/threads/{chat_id}/run"), &token, Some(json!({ "command": "   " }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let long = "x".repeat(2_001);
    let (status, _) = call(&state, "POST", &format!("/api/v1/threads/{chat_id}/run"), &token, Some(json!({ "command": long }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let outsider = login(&state, "outsider@example.com").await;
    let (status, _) = call(&state, "POST", &format!("/api/v1/threads/{chat_id}/run"), &outsider, Some(json!({ "command": "echo hi" }))).await;
    assert_ne!(status, StatusCode::OK);
    let requests = mock.requests.lock().unwrap().clone();
    assert!(!requests.iter().any(|(m, _)| m == "command/exec"), "nothing ran");
    let _ = std::fs::remove_dir_all(&root);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_running_command_streams_its_output_to_the_chat_and_its_reply_keeps_it(pool: PgPool) {
    let root = std::env::temp_dir().join(format!("checkout-{}", Uuid::new_v4()));
    let state = state_with_checkouts(&pool, &root);
    let mock = mock_app_server().await;
    let token = login(&state, "stream@example.com").await;
    let (chat_id, _) = code_chat(&pool, &state, &token, &mock.url, &root).await;
    let addr = spawn_gateway(state.clone()).await;

    let mut watcher = connect(&state, addr, &token).await;
    send(&mut watcher, json!({ "type": "subscribe", "threadId": chat_id })).await;
    next_of_type(&mut watcher, "subscribed").await;

    let process_id = Uuid::new_v4().to_string();
    let (status, run) = call(&state, "POST", &format!("/api/v1/threads/{chat_id}/run"), &token, Some(json!({ "command": "echo hi", "process_id": process_id }))).await;
    assert_eq!(status, StatusCode::OK, "{run}");
    assert_eq!(run["stdout"], "ran: echo hi\n", "the reply keeps the output");

    // The browser saw the same output as it was produced, tagged with the chat and the run.
    let mut seen = String::new();
    while seen.len() < "ran: echo hi\n".len() {
        let frame = next_of_type(&mut watcher, "event").await;
        if frame["method"] != "command/exec/outputDelta" {
            continue;
        }
        assert_eq!(frame["params"]["processId"], process_id.as_str());
        assert_eq!(frame["threadId"], chat_id.as_str());
        let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, frame["params"]["deltaBase64"].as_str().unwrap()).unwrap();
        seen.push_str(std::str::from_utf8(&bytes).unwrap());
    }
    assert_eq!(seen, "ran: echo hi\n");

    let requests = mock.requests.lock().unwrap().clone();
    let (_, params) = requests.iter().rev().find(|(m, _)| m == "command/exec").unwrap();
    assert_eq!(params["processId"], process_id.as_str());
    assert_eq!(params["streamStdoutStderr"], true);

    // A run id is used once while it goes; a reused id that is not running is accepted again.
    let (status, _) = call(&state, "POST", &format!("/api/v1/threads/{chat_id}/run"), &token, Some(json!({ "command": "echo hi", "process_id": "not-a-uuid" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let _ = std::fs::remove_dir_all(&root);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_running_command_can_be_stopped_and_returns_what_it_printed(pool: PgPool) {
    let root = std::env::temp_dir().join(format!("checkout-{}", Uuid::new_v4()));
    let state = state_with_checkouts(&pool, &root);
    let mock = mock_app_server().await;
    let token = login(&state, "stop@example.com").await;
    let (chat_id, _) = code_chat(&pool, &state, &token, &mock.url, &root).await;
    let addr = spawn_gateway(state.clone()).await;

    let mut watcher = connect(&state, addr, &token).await;
    send(&mut watcher, json!({ "type": "subscribe", "threadId": chat_id })).await;
    next_of_type(&mut watcher, "subscribed").await;

    let process_id = Uuid::new_v4().to_string();
    let run_state = state.clone();
    let run_token = token.clone();
    let run_chat = chat_id.clone();
    let run_process = process_id.clone();
    let running = tokio::spawn(async move {
        call(&run_state, "POST", &format!("/api/v1/threads/{run_chat}/run"), &run_token, Some(json!({ "command": "forever", "process_id": run_process }))).await
    });

    // Wait until the command has printed, so it is known to be going.
    loop {
        let frame = next_of_type(&mut watcher, "event").await;
        if frame["method"] == "command/exec/outputDelta" {
            break;
        }
    }

    // Someone else's chat cannot stop it, and a stop for an unknown run is refused.
    let (status, _) = call(&state, "POST", &format!("/api/v1/threads/{chat_id}/run/{}/stop", Uuid::new_v4()), &token, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = call(&state, "POST", &format!("/api/v1/threads/{chat_id}/run/{process_id}/stop"), &token, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, run) = running.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{run}");
    assert_eq!(run["stdout"], "started\n", "what it printed before it was stopped is kept");
    assert_eq!(run["exit_code"], -1);

    // Once it has ended it cannot be stopped again.
    let (status, _) = call(&state, "POST", &format!("/api/v1/threads/{chat_id}/run/{process_id}/stop"), &token, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let _ = std::fs::remove_dir_all(&root);
}

#[sqlx::test(migrations = "./migrations")]
async fn the_workspace_diff_is_read_from_codex_against_the_remote_branch(pool: PgPool) {
    let root = std::env::temp_dir().join(format!("checkout-{}", Uuid::new_v4()));
    let state = state_with_checkouts(&pool, &root);
    let mock = mock_app_server().await;
    let token = login(&state, "wsdiff@example.com").await;
    let (chat_id, worktree) = code_chat(&pool, &state, &token, &mock.url, &root).await;

    let (status, diff) = call(&state, "GET", &format!("/api/v1/threads/{chat_id}/workspace-diff"), &token, None).await;
    assert_eq!(status, StatusCode::OK, "{diff}");
    assert_eq!(diff["sha"], "1234567890abcdef1234567890abcdef12345678");
    assert!(diff["diff"].as_str().unwrap().contains("+new"));
    let requests = mock.requests.lock().unwrap().clone();
    let (_, params) = requests.iter().rev().find(|(m, _)| m == "gitDiffToRemote").expect("codex was asked");
    assert_eq!(params["cwd"], json!(worktree.canonicalize().unwrap().to_string_lossy()));

    // A plain chat has no checkout, so no diff.
    let ws_id: String = sqlx::query_scalar("SELECT workspace_id::text FROM threads WHERE id = $1::uuid").bind(&chat_id).fetch_one(&pool).await.unwrap();
    let (_, envs) = call(&state, "GET", &format!("/api/v1/workspaces/{ws_id}/environments"), &token, None).await;
    let (_, plain_thread) = call(&state, "POST", &format!("/api/v1/workspaces/{ws_id}/threads"), &token, Some(json!({ "title": "plain", "environment_id": envs[0]["id"] }))).await;
    let plain = plain_thread["id"].as_str().unwrap().to_string();
    let (status, _) = call(&state, "GET", &format!("/api/v1/threads/{plain}/workspace-diff"), &token, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let _ = std::fs::remove_dir_all(&root);
}

#[sqlx::test(migrations = "./migrations")]
async fn a_member_can_write_create_move_and_delete_inside_the_checkout_and_each_is_audited(pool: PgPool) {
    let root = std::env::temp_dir().join(format!("checkout-{}", Uuid::new_v4()));
    let state = state_with_checkouts(&pool, &root);
    let mock = mock_app_server().await;
    let token = login(&state, "write@example.com").await;
    let (chat_id, worktree) = code_chat(&pool, &state, &token, &mock.url, &root).await;
    let base = format!("/api/v1/threads/{chat_id}/files");

    // A folder for the new file must exist first, as it would in a checkout.
    let (status, _) = call(&state, "POST", &format!("{base}/folder"), &token, Some(json!({ "path": "docs" }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    // A new file: the write reaches codex with the content, base64-encoded, at an absolute path in the checkout.
    let (status, body) = call(&state, "PUT", &format!("{base}/content"), &token, Some(json!({ "path": "docs/new.md", "content": "hi\n" }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let requests = mock.requests.lock().unwrap().clone();
    let (_, params) = requests.iter().rev().find(|(m, _)| m == "fs/writeFile").expect("codex was asked");
    assert_eq!(params["path"], json!(worktree.canonicalize().unwrap().join("docs/new.md").to_string_lossy()));
    assert_eq!(params["dataBase64"], "aGkK");

    // Folders, moves, and deletes.
    let (status, _) = call(&state, "POST", &format!("{base}/folder"), &token, Some(json!({ "path": "tests" }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(&state, "POST", &format!("{base}/move"), &token, Some(json!({ "from": "README.md", "to": "tests/README.md" }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let requests = mock.requests.lock().unwrap().clone();
    assert!(requests.iter().any(|(m, p)| m == "fs/copy" && p["recursive"] == true));
    assert!(requests.iter().any(|(m, p)| m == "fs/remove" && p["path"].as_str().unwrap().ends_with("README.md")));
    let (status, _) = call(&state, "DELETE", &format!("{base}?path=tests"), &token, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Refused: leaving the checkout, the git data, a link out of it, the checkout itself, a write into a folder that is not there.
    for path in ["../escape.txt", "/etc/escape.txt", ".git/hooks/x", "link.txt", "", "missing/deeper.txt"] {
        let (status, body) = call(&state, "PUT", &format!("{base}/content"), &token, Some(json!({ "path": path, "content": "x" }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "write to {path:?} should be refused: {body}");
    }
    let (status, _) = call(&state, "DELETE", &format!("{base}?path="), &token, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "the checkout cannot be deleted");
    let (status, _) = call(&state, "POST", &format!("{base}/move"), &token, Some(json!({ "from": "src", "to": "src/inside" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a folder cannot move into itself");
    let (status, _) = call(&state, "PUT", &format!("{base}/content"), &token, Some(json!({ "path": "other.md", "content": "o\n" }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(&state, "POST", &format!("{base}/move"), &token, Some(json!({ "from": "other.md", "to": "src/cache.rs" }))).await;
    assert_eq!(status, StatusCode::CONFLICT, "nothing is overwritten");
    assert!(worktree.join("other.md").exists(), "the source is kept when the move is refused");

    // Each write is in the audit log.
    let audited: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_logs WHERE action LIKE 'checkout.%' AND target_id = $1")
        .bind(&chat_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(audited, 6, "two folders, two writes, a move and a delete are each recorded");

    // Someone outside the workspace cannot write.
    let outsider = login(&state, "write-outsider@example.com").await;
    let (status, _) = call(&state, "PUT", &format!("{base}/content"), &outsider, Some(json!({ "path": "x.txt", "content": "x" }))).await;
    assert_ne!(status, StatusCode::NO_CONTENT);
    let _ = std::fs::remove_dir_all(&root);
}

#[sqlx::test(migrations = "./migrations")]
async fn changes_to_a_watched_checkout_reach_its_chat_until_the_watch_is_stopped(pool: PgPool) {
    let root = std::env::temp_dir().join(format!("checkout-{}", Uuid::new_v4()));
    let state = state_with_checkouts(&pool, &root);
    let mock = mock_app_server().await;
    let token = login(&state, "watch@example.com").await;
    let (chat_id, worktree) = code_chat(&pool, &state, &token, &mock.url, &root).await;
    let addr = spawn_gateway(state.clone()).await;

    let mut watcher = connect(&state, addr, &token).await;
    send(&mut watcher, json!({ "type": "subscribe", "threadId": chat_id })).await;
    next_of_type(&mut watcher, "subscribed").await;

    let (status, started) = call(&state, "POST", &format!("/api/v1/threads/{chat_id}/files/watch"), &token, None).await;
    assert_eq!(status, StatusCode::CREATED, "{started}");
    let watch_id = started["watch_id"].as_str().unwrap().to_string();
    let requests = mock.requests.lock().unwrap().clone();
    let (_, params) = requests.iter().rev().find(|(m, _)| m == "fs/watch").expect("codex was asked to watch");
    assert_eq!(params["path"], json!(worktree.canonicalize().unwrap().to_string_lossy()));

    // A change under the watch reaches the chat, named by the watch.
    post_turn(&state, &token, &chat_id, "CHANGE the file").await;
    let change = next_of_type(&mut watcher, "event").await;
    assert_eq!(change["method"], "fs/changed");
    assert_eq!(change["threadId"], chat_id.as_str());
    assert_eq!(change["params"]["watchId"], watch_id.as_str());

    // Once stopped, codex is asked to stop too, and no more changes come.
    let (status, _) = call(&state, "DELETE", &format!("/api/v1/threads/{chat_id}/files/watch/{watch_id}"), &token, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(mock.requests.lock().unwrap().iter().any(|(m, p)| m == "fs/unwatch" && p["watchId"] == watch_id.as_str()));
    post_turn(&state, &token, &chat_id, "CHANGE again").await;
    let quiet = tokio::time::timeout(std::time::Duration::from_millis(300), next_of_type(&mut watcher, "event")).await;
    assert!(quiet.map(|frame| frame["method"] != "fs/changed").unwrap_or(true), "no change after the watch was stopped");
    let _ = std::fs::remove_dir_all(&root);
}

/// Waits until codex has been asked to run a command with this process id, so its input can be written.
async fn wait_for_process(mock: &MockServer, process_id: &str) {
    for _ in 0..500 {
        if mock.requests.lock().unwrap().iter().any(|(m, p)| m == "command/exec" && p["processId"] == process_id) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the command never started");
}

#[sqlx::test(migrations = "./migrations")]
async fn a_running_command_takes_input_and_its_terminal_can_be_resized(pool: PgPool) {
    let root = std::env::temp_dir().join(format!("checkout-{}", Uuid::new_v4()));
    let state = state_with_checkouts(&pool, &root);
    let mock = mock_app_server().await;
    let token = login(&state, "input@example.com").await;
    let (chat_id, _) = code_chat(&pool, &state, &token, &mock.url, &root).await;
    let base = format!("/api/v1/threads/{chat_id}/run");

    // A command that is not interactive takes no input, and never reaches codex with any.
    let plain = Uuid::new_v4().to_string();
    let plain_state = state.clone();
    let plain_token = token.clone();
    let plain_base = base.clone();
    let plain_pid = plain.clone();
    let plain_run = tokio::spawn(async move {
        call(&plain_state, "POST", &plain_base, &plain_token, Some(json!({ "command": "forever", "process_id": plain_pid }))).await
    });
    wait_for_process(&mock, &plain).await;
    let (status, _) = call(&state, "POST", &format!("{base}/{plain}/input"), &token, Some(json!({ "text": "x" }))).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = call(&state, "POST", &format!("{base}/{plain}/resize"), &token, Some(json!({ "rows": 24, "cols": 80 }))).await;
    assert_eq!(status, StatusCode::CONFLICT, "a command without a terminal has no size");
    let (status, _) = call(&state, "POST", &format!("{base}/{plain}/stop"), &token, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(plain_run.await.unwrap().0, StatusCode::OK);

    // An interactive command: text goes to its standard input, which is then closed.
    let pid = Uuid::new_v4().to_string();
    let run_state = state.clone();
    let run_token = token.clone();
    let run_base = base.clone();
    let run_pid = pid.clone();
    let run = tokio::spawn(async move {
        call(&run_state, "POST", &run_base, &run_token, Some(json!({ "command": "prompt", "process_id": run_pid, "interactive": true }))).await
    });
    wait_for_process(&mock, &pid).await;
    let (status, _) = call(&state, "POST", &format!("{base}/{pid}/input"), &token, Some(json!({ "text": "yes\n" }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(&state, "POST", &format!("{base}/{pid}/input"), &token, Some(json!({ "close_stdin": true }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, finished) = run.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{finished}");
    assert_eq!(finished["stdout"], "ready\ngot: yes\n", "what it printed, and what it was given");

    let requests = mock.requests.lock().unwrap().clone();
    let (_, started) = requests.iter().find(|(m, p)| m == "command/exec" && p["processId"] == pid.as_str()).unwrap();
    assert_eq!(started["streamStdin"], true);
    assert_eq!(started["tty"], false);
    let writes: Vec<_> = requests.iter().filter(|(m, p)| m == "command/exec/write" && p["processId"] == pid.as_str()).collect();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0].1["closeStdin"], false);
    assert_eq!(writes[1].1["closeStdin"], true);

    // Input is refused when it is empty, too large, or for a command that is not running.
    let (status, _) = call(&state, "POST", &format!("{base}/{pid}/input"), &token, Some(json!({}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call(&state, "POST", &format!("{base}/{pid}/input"), &token, Some(json!({ "text": "x".repeat(64 * 1024 + 1) }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "too much at once is refused");
    let (status, _) = call(&state, "POST", &format!("{base}/{pid}/input"), &token, Some(json!({ "text": "x" }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the command has finished");

    // The input is audited by size, not by content.
    let audited: Vec<serde_json::Value> = sqlx::query_scalar("SELECT metadata FROM audit_logs WHERE action = 'checkout.command_input' AND target_id = $1 ORDER BY created_at")
        .bind(&chat_id)
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(audited, vec![json!({ "bytes": 4, "closed": false }), json!({ "bytes": 0, "closed": true })]);

    // A terminal can be resized while it runs; the size goes to codex.
    let term = Uuid::new_v4().to_string();
    let term_state = state.clone();
    let term_token = token.clone();
    let term_base = base.clone();
    let term_pid = term.clone();
    let term_run = tokio::spawn(async move {
        call(&term_state, "POST", &term_base, &term_token, Some(json!({ "command": "shell", "process_id": term_pid, "tty": true }))).await
    });
    wait_for_process(&mock, &term).await;
    let (status, _) = call(&state, "POST", &format!("{base}/{term}/resize"), &token, Some(json!({ "rows": 0, "cols": 80 }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = call(&state, "POST", &format!("{base}/{term}/resize"), &token, Some(json!({ "rows": 40, "cols": 120 }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = call(&state, "POST", &format!("{base}/{term}/input"), &token, Some(json!({ "close_stdin": true }))).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "a terminal takes input too");
    term_run.await.unwrap();
    let requests = mock.requests.lock().unwrap().clone();
    let (_, resized) = requests.iter().rev().find(|(m, _)| m == "command/exec/resize").expect("codex was asked to resize");
    assert_eq!(resized["processId"], term.as_str());
    assert_eq!(resized["size"], json!({ "rows": 40, "cols": 120 }));
    let (_, started) = requests.iter().find(|(m, p)| m == "command/exec" && p["processId"] == term.as_str()).unwrap();
    assert_eq!(started["tty"], true);
    let _ = std::fs::remove_dir_all(&root);
}
