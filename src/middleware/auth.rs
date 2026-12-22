use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use uuid::Uuid;

/// Authenticated user injected by `api::api_auth_middleware` after a valid
/// `session_id` cookie lookup.
#[derive(Clone)]
pub struct CurrentUser {
    pub id: Uuid,
    pub username: String,
    pub role: String,
    /// Media type preselected in the header search selector; `None` = none.
    pub default_search_type: Option<String>,
}

impl<S> FromRequestParts<S> for CurrentUser
where
    S: Send + Sync,
{
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<CurrentUser>()
            .cloned()
            .ok_or((axum::http::StatusCode::UNAUTHORIZED, "Missing user session"))
    }
}
