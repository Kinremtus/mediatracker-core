use argon2::{
    Argon2,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng},
};
use chrono::{Duration, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::models::session::Session;
use crate::models::user::{CreateUser, User};

/// Hash a raw session token for storage and lookup (hex SHA-256).
///
/// Single source of truth: session creation, lookup and logout all call this
/// so a stored `token_hash` can never diverge from the lookup hash. The raw
/// token only ever lives in the client cookie.
pub fn hash_token(raw: &str) -> String {
    crate::utils::sha256_hex(raw)
}

#[derive(Clone)]
pub struct AuthService {
    db: PgPool,
}

/// Profile fields the settings screen edits. `password_hash` is never part of
/// it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct UserProfile {
    pub username: String,
    pub email: String,
    pub default_search_type: Option<String>,
    pub telegram_chat_id: Option<String>,
    pub telegram_notifications_enabled: bool,
}

impl AuthService {
    pub fn new(db: PgPool) -> Self {
        Self { db }
    }

    pub async fn register(&self, data: &CreateUser) -> Result<User, anyhow::Error> {
        // Check if user exists
        let existing =
            sqlx::query_as::<_, User>("SELECT * FROM users WHERE username = $1 OR email = $2")
                .bind(&data.username)
                .bind(&data.email)
                .fetch_optional(&self.db)
                .await?;

        if existing.is_some() {
            return Err(anyhow::anyhow!("Username or email already exists"));
        }

        // Argon2 is CPU-bound (~100 ms): hash on the blocking pool instead of
        // stalling the async executor under a login/registration burst.
        let password = data.password.clone();
        let password_hash = tokio::task::spawn_blocking(move || {
            let salt = SaltString::generate(&mut OsRng);
            Argon2::default()
                .hash_password(password.as_bytes(), &salt)
                .map(|hash| hash.to_string())
        })
        .await
        .map_err(|e| anyhow::anyhow!("Password hashing task failed: {}", e))?
        .map_err(|e| anyhow::anyhow!("Failed to hash password: {}", e))?;

        // Insert user
        let user = sqlx::query_as::<_, User>(
            "INSERT INTO users (username, email, password_hash) VALUES ($1, $2, $3) RETURNING *",
        )
        .bind(&data.username)
        .bind(&data.email)
        .bind(password_hash)
        .fetch_one(&self.db)
        .await?;

        Ok(user)
    }

    pub async fn find_by_email(&self, email: &str) -> Result<Option<User>, sqlx::Error> {
        sqlx::query_as::<_, User>("SELECT * FROM users WHERE email = $1")
            .bind(email)
            .fetch_optional(&self.db)
            .await
    }

    pub async fn login(
        &self,
        username: &str,
        password: &str,
        user_agent: Option<&str>,
        ip: Option<&str>,
    ) -> Result<String, anyhow::Error> {
        // Find user
        let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE username = $1")
            .bind(username)
            .fetch_optional(&self.db)
            .await?;

        let user = match user {
            Some(u) => u,
            None => return Err(anyhow::anyhow!("Invalid credentials")),
        };

        // Verify password (Argon2 is CPU-bound: keep it off the executor).
        let hash = user.password_hash.clone();
        let password = password.to_string();
        tokio::task::spawn_blocking(move || {
            let parsed = PasswordHash::new(&hash)
                .map_err(|e| anyhow::anyhow!("Failed to parse password hash: {}", e))?;
            Argon2::default()
                .verify_password(password.as_bytes(), &parsed)
                .map_err(|_| anyhow::anyhow!("Invalid credentials"))
        })
        .await
        .map_err(|e| anyhow::anyhow!("Password verify task failed: {}", e))??;

        // Create session
        let token = Uuid::new_v4().to_string();
        let token_hash = hash_token(&token);
        let expires_at = Utc::now() + Duration::days(30);

        sqlx::query(
            "INSERT INTO sessions (user_id, token_hash, user_agent, ip, expires_at) VALUES ($1, $2, $3, $4::inet, $5)",
        )
        .bind(user.id)
        .bind(&token_hash)
        .bind(user_agent)
        .bind(ip)
        .bind(expires_at)
        .execute(&self.db)
        .await?;

        Ok(token)
    }

    pub async fn get_session(&self, token: &str) -> Result<Session, anyhow::Error> {
        let token_hash = hash_token(token);
        // Fetch by hash only; expiry is evaluated in-process so an expired
        // row can be deleted on read instead of lingering until a sweep.
        let session = sqlx::query_as::<_, Session>(
            "SELECT id, user_id, token_hash, device_name, user_agent, ip::text as ip, expires_at, created_at, last_seen_at FROM sessions WHERE token_hash = $1",
        )
        .bind(&token_hash)
        .fetch_optional(&self.db)
        .await?;

        match session {
            Some(s) if s.expires_at > Utc::now() => {
                // Touch last_seen_at at most once per 5 minutes: writing on
                // every request would be pure overhead. A failure here must
                // not invalidate an otherwise valid session.
                if let Err(error) = sqlx::query(
                    "UPDATE sessions SET last_seen_at = NOW() \
                     WHERE id = $1 \
                       AND (last_seen_at IS NULL OR last_seen_at < NOW() - INTERVAL '5 minutes')",
                )
                .bind(s.id)
                .execute(&self.db)
                .await
                {
                    tracing::warn!(error = %error, "failed to update session last_seen_at");
                }
                Ok(s)
            }
            Some(_) => {
                // Expired session: remove it so it can never authenticate.
                let _ = sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
                    .bind(&token_hash)
                    .execute(&self.db)
                    .await;
                Err(anyhow::anyhow!("Session not found or expired"))
            }
            None => Err(anyhow::anyhow!("Session not found or expired")),
        }
    }

    pub async fn get_user_by_id(&self, user_id: Uuid) -> Result<User, anyhow::Error> {
        let user = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(&self.db)
            .await?;

        user.ok_or_else(|| anyhow::anyhow!("User not found"))
    }

    pub async fn logout(&self, token: &str) -> Result<(), anyhow::Error> {
        let token_hash = hash_token(token);
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
            .bind(token_hash)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// Delete all of a user's sessions except the one whose hash is
    /// `keep_token_hash`.
    ///
    /// Called after a password change so every other (possibly stolen) cookie
    /// is invalidated while the current, legitimate session keeps working.
    /// Returns the number of sessions removed.
    pub async fn delete_other_sessions(
        &self,
        user_id: Uuid,
        keep_token_hash: &str,
    ) -> Result<u64, anyhow::Error> {
        let result = sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND token_hash <> $2")
            .bind(user_id)
            .bind(keep_token_hash)
            .execute(&self.db)
            .await?;
        Ok(result.rows_affected())
    }

    /// Profile fields the settings screen edits. `password_hash` is never part
    /// of it.
    pub async fn get_profile(&self, user_id: Uuid) -> Result<Option<UserProfile>, anyhow::Error> {
        let row = sqlx::query_as::<_, UserProfile>(
            "SELECT username, email, default_search_type, telegram_chat_id, \
                    telegram_notifications_enabled \
             FROM users WHERE id = $1",
        )
        .bind(user_id)
        .fetch_optional(&self.db)
        .await?;
        Ok(row)
    }

    /// Update the three editable profile columns. A unique-constraint hit is
    /// returned as the raw `sqlx::Error` so the caller can name the field.
    pub async fn update_profile(
        &self,
        user_id: Uuid,
        username: &str,
        email: &str,
        default_search_type: Option<&str>,
    ) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE users SET username = $1, email = $2, default_search_type = $3, \
                    updated_at = NOW() WHERE id = $4",
        )
        .bind(username)
        .bind(email)
        .bind(default_search_type)
        .bind(user_id)
        .execute(&self.db)
        .await?;
        Ok(())
    }

    /// Verify a user's current password without creating a session.
    pub async fn verify_password(
        &self,
        user_id: Uuid,
        password: &str,
    ) -> Result<bool, anyhow::Error> {
        let hash: Option<String> =
            sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
                .bind(user_id)
                .fetch_optional(&self.db)
                .await?;
        let Some(hash) = hash else {
            return Ok(false);
        };
        let password = password.to_string();
        let valid = tokio::task::spawn_blocking(move || {
            let parsed = PasswordHash::new(&hash)
                .map_err(|e| anyhow::anyhow!("Failed to parse password hash: {}", e))?;
            Ok::<bool, anyhow::Error>(
                Argon2::default()
                    .verify_password(password.as_bytes(), &parsed)
                    .is_ok(),
            )
        })
        .await
        .map_err(|e| anyhow::anyhow!("Password verify task failed: {}", e))??;
        Ok(valid)
    }

    /// Delete a user and everything owned by them, in one transaction.
    pub async fn delete_account(&self, user_id: Uuid) -> Result<(), sqlx::Error> {
        let mut tx = self.db.begin().await?;
        sqlx::query("DELETE FROM activity_log WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM tracking_entries WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Hash and store a new password (caller has already checked the current
    /// one and the length policy).
    pub async fn set_password(
        &self,
        user_id: Uuid,
        new_password: &str,
    ) -> Result<(), anyhow::Error> {
        let password = new_password.to_string();
        let password_hash = tokio::task::spawn_blocking(move || {
            let salt = SaltString::generate(&mut OsRng);
            Argon2::default()
                .hash_password(password.as_bytes(), &salt)
                .map(|hash| hash.to_string())
        })
        .await
        .map_err(|e| anyhow::anyhow!("Password hashing task failed: {}", e))?
        .map_err(|e| anyhow::anyhow!("Failed to hash password: {}", e))?;

        sqlx::query("UPDATE users SET password_hash = $1, updated_at = NOW() WHERE id = $2")
            .bind(password_hash)
            .bind(user_id)
            .execute(&self.db)
            .await?;
        Ok(())
    }

    /// Save the Telegram chat id; notifications are enabled exactly when a
    /// non-empty id is set (same rule as the settings form). An empty id is
    /// stored as NULL.
    pub async fn set_telegram_chat_id(
        &self,
        user_id: Uuid,
        chat_id: &str,
    ) -> Result<(), sqlx::Error> {
        let value = (!chat_id.is_empty()).then_some(chat_id);
        sqlx::query(
            "UPDATE users SET telegram_chat_id = $1, \
                    telegram_notifications_enabled = ($1 IS NOT NULL), \
                    updated_at = NOW() WHERE id = $2",
        )
        .bind(value)
        .bind(user_id)
        .execute(&self.db)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::hash_token;

    #[test]
    fn hash_token_is_deterministic() {
        let a = hash_token("raw-session-token");
        let b = hash_token("raw-session-token");
        assert_eq!(a, b);
    }

    #[test]
    fn hash_token_is_sha256_hex_and_differs_per_input() {
        let h = hash_token("raw-session-token");
        // SHA-256 hex is always 64 lowercase hex chars.
        assert_eq!(h.len(), 64);
        assert!(h.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(h, h.to_lowercase());
        assert_ne!(h, hash_token("another-token"));
        // Raw token must never be recoverable from the stored value.
        assert_ne!(h, "raw-session-token");
    }
}
