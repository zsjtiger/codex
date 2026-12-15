use uuid::Uuid;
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

pub async fn available(pool: &sqlx::PgPool, user: Uuid) -> Result<Vec<String>, sqlx::Error> {
    crate::repositories::models::available(pool, user, &providers()).await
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
