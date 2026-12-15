//! One-time tickets can be issued and redeemed on different Gateways.
use crate::auth::{self, CurrentUser};
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use std::time::Duration;
use uuid::Uuid;

pub const TICKET_TTL: Duration = Duration::from_secs(60);

pub struct Tickets(pub PgPool);

impl Tickets {
    pub async fn issue(&self, user: CurrentUser) -> Result<(String, DateTime<Utc>), sqlx::Error> {
        let ticket = format!("wst_{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let expires = sqlx::query_scalar(
            "INSERT INTO ws_tickets(digest,session_id,expires_at)
            VALUES($1,$2,now()+make_interval(secs=>$3)) RETURNING expires_at",
        )
        .bind(auth::hash_token(&ticket))
        .bind(user.session_id)
        .bind(TICKET_TTL.as_secs_f64())
        .fetch_one(&self.0)
        .await?;
        Ok((ticket, expires))
    }

    pub async fn redeem(&self, ticket: &str) -> Result<Option<CurrentUser>, sqlx::Error> {
        let row: Option<(Uuid, String, String, Uuid)> = sqlx::query_as(
            "DELETE FROM ws_tickets t USING sessions s,users u
             WHERE t.digest=$1 AND t.expires_at>now() AND t.session_id=s.id AND s.user_id=u.id
             AND NOT u.disabled AND s.revoked_at IS NULL AND s.expires_at>now()
             RETURNING u.id,u.email,u.display_name,s.id",
        )
        .bind(auth::hash_token(ticket))
        .fetch_optional(&self.0)
        .await?;
        Ok(
            row.map(|(id, email, display_name, session_id)| CurrentUser {
                id,
                email,
                display_name,
                session_id,
            }),
        )
    }
}
