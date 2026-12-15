//! Administration of Responses-compatible models. Only operator-approved destinations.
use super::admin::Admin;
use crate::{AppState, code, error::ApiError};
use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

pub fn routes() -> Router<AppState> {
    Router::new().route("/admin/models", get(list).post(change))
}

pub fn providers() -> Vec<String> {
    std::env::var("GATEWAY_MODEL_BASES")
        .unwrap_or_else(|_| "https://api.openai.com/v1".into())
        .split(',')
        .map(|s| s.trim().trim_end_matches('/'))
        .filter(|s| {
            reqwest::Url::parse(s).is_ok_and(|u| {
                u.scheme() == "https"
                    && u.username().is_empty()
                    && u.password().is_none()
                    && u.query().is_none()
                    && u.fragment().is_none()
            })
        })
        .map(String::from)
        .collect()
}

async fn list(State(state): State<AppState>, _: Admin) -> Result<Json<Value>, ApiError> {
    let models: Vec<Value> = sqlx::query_scalar(
 "SELECT to_jsonb(m) || jsonb_build_object(
 'keys', coalesce((SELECT jsonb_agg(jsonb_build_object('id',id,'label',label,'provider',provider) ORDER BY created_at,id)
 FROM model_keys k WHERE k.model=m.model),'[]'::jsonb),
 'cost',coalesce((SELECT sum(estimated_usd) FROM usage_records WHERE managed_model=m.model AND recorded_at>=now()-interval '30 days'),0))
 FROM managed_models m ORDER BY model",
    )
    .fetch_all(&state.pool)
    .await?;
    Ok(Json(
        json!({"managed":crate::models::enabled(),"configured":state.code.key.is_some(),"providers":providers(),"models":models}),
    ))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    SaveModel {
        model: String,
        enabled: bool,
        admins_only: bool,
        input_price: f64,
        output_price: f64,
    },
    AddKey {
        model: String,
        label: String,
        provider: String,
        key: String,
    },
    RemoveKey {
        id: Uuid,
    },
}
async fn change(
    State(state): State<AppState>,
    Admin(actor): Admin,
    Json(change): Json<Change>,
) -> Result<StatusCode, ApiError> {
    let mut tx = state.pool.begin().await?;
    let details = match change {
        Change::SaveModel {
            model,
            enabled,
            admins_only,
            input_price,
            output_price,
        } => {
            if model.is_empty()
                || model.len() > 100
                || !model
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._:/".contains(&b))
                || ![input_price, output_price]
                    .iter()
                    .all(|v| (0.0..=1e9).contains(v))
            {
                return Err(ApiError::BadRequest("Invalid model or price".into()));
            }
            sqlx::query(
                "INSERT INTO managed_models(model,enabled,admins_only,input_price,output_price)
                 VALUES($1,$2,$3,$4,$5)
                 ON CONFLICT(model) DO UPDATE SET enabled=$2,admins_only=$3,input_price=$4,output_price=$5",
            )
 .bind(&model).bind(enabled).bind(admins_only).bind(input_price).bind(output_price).execute(&mut *tx).await?;
            json!({"model":model,"operation":"save_model","enabled":enabled,"admins_only":admins_only,"input_price":input_price,"output_price":output_price})
        }
        Change::AddKey {
            model,
            label,
            provider,
            key,
        } => {
            if !providers().contains(&provider)
                || label.trim().is_empty()
                || label.len() > 80
                || key.len() > 4096
                || key.is_empty()
                || !key.bytes().all(|b| b.is_ascii_graphic())
                || label.contains(&key)
            {
                return Err(ApiError::BadRequest(
                    "Invalid provider, key or label".into(),
                ));
            }
            let id = Uuid::new_v4();
            let (encrypted, nonce) =
                code::encrypt_token(&state.code, &json!([id, model, provider, key]).to_string())
                    .map_err(|_| {
                        ApiError::BadRequest("Configure GATEWAY_SECRET_KEY first".into())
                    })?;
            let added = sqlx::query(
                "INSERT INTO model_keys(id,model,label,provider,encrypted,nonce)
                 SELECT $1,model,$3,$4,$5,$6 FROM managed_models WHERE model=$2 ON CONFLICT DO NOTHING",
            )
 .bind(id).bind(&model).bind(&label).bind(&provider).bind(encrypted).bind(nonce).execute(&mut *tx).await?;
            if added.rows_affected() == 0 {
                return Err(ApiError::Conflict(
                    "Unknown model or duplicate label".into(),
                ));
            }
            json!({"model":model,"operation":"add_key","label":label,"id":id})
        }
        Change::RemoveKey { id } => {
            let (model, label): (String, String) =
                sqlx::query_as("DELETE FROM model_keys WHERE id=$1 RETURNING model,label")
                    .bind(id)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or(ApiError::NotFound)?;
            json!({"model":model,"operation":"remove_key","label":label,"id":id})
        }
    };
    sqlx::query(
        "INSERT INTO platform_audit(actor_id,target_id,action,details) VALUES($1,$1,'model_change',$2)",
    ).bind(actor).bind(details).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn available(pool: &sqlx::PgPool, user: Uuid) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT model FROM managed_models m WHERE enabled
 AND EXISTS(SELECT FROM users WHERE id=$1 AND NOT disabled AND (NOT m.admins_only OR platform_admin))
 AND EXISTS(SELECT FROM model_keys k WHERE k.model=m.model AND provider=ANY($2)) ORDER BY model",
    )
    .bind(user)
    .bind(providers())
    .fetch_all(pool)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[sqlx::test(migrations = "./migrations")]
    async fn permissions_filter_disabled_private_and_keyless_models(pool: sqlx::PgPool) {
        let user:Uuid=sqlx::query_scalar("INSERT INTO users(email,display_name) VALUES('member@example.test','Member') RETURNING id").fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO managed_models VALUES ('private',true,true,1,2),('off',false,false,1,2),('public',true,false,1,2),('empty',true,false,1,2)").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO model_keys(id,model,provider,label,encrypted,nonce) SELECT gen_random_uuid(),model,$1,'test','','' FROM managed_models WHERE model!='empty'").bind(&providers()[0]).execute(&pool).await.unwrap();
        assert_eq!(available(&pool, user).await.unwrap(), ["public"]);
        sqlx::query("UPDATE users SET platform_admin=true")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(available(&pool, user).await.unwrap(), ["private", "public"]);
        sqlx::query("UPDATE users SET disabled=true")
            .execute(&pool)
            .await
            .unwrap();
        assert!(available(&pool, user).await.unwrap().is_empty());
    }
}
