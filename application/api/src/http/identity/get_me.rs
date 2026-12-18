//! Get current authenticated user endpoint.
//!
//! This module contains the HTTP handler for retrieving the current user's identity.

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use crate::http::identity::authenticate::AuthenticatedUser;

/// HTTP handler for the "get me" endpoint.
///
/// Returns the authenticated user's information as JSON.
///
/// # Request
///
/// - Method: GET
/// - Path: /me
/// - Headers: Requires `X-Identity-Token` header for authentication
///
/// # Responses
///
/// - `200 OK`: Authentication succeeded, returns user information as JSON
/// - `401 Unauthorized`: Authentication failed (handled by the `AuthenticatedUser` extractor)
/// - `502 Bad Gateway`: The identity validation service is unavailable
/// - `500 Internal Server Error`: An unexpected authentication error occurred
///
/// # Example
///
/// ```bash
/// curl -H "X-Identity-Token: eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9..." http://localhost:8080/me
/// ```
///
/// Response:
/// ```json
/// {
///   "username": "alice"
/// }
/// ```
///
/// # Design Rationale
///
/// This handler is intentionally simple because:
/// - Authentication is handled by the `AuthenticatedUser` extractor
/// - The domain `User` entity already guarantees valid data
/// - There's no additional business logic needed - just return what we have
pub async fn handle(AuthenticatedUser(user): AuthenticatedUser) -> impl IntoResponse {
    (StatusCode::OK, Json(user))
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use axum::Router;
    use std::sync::Arc;

    use crate::AppState;
    use domain::errors::{DomainError, DomainResult};
    use domain::health::check_health::CheckHealthUseCase;
    use domain::health::system_health::SystemHealth;
    use domain::identity::provider::ValidateIdentityUseCase;
    use domain::identity::User;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    /// Mock implementation of `CheckHealthUseCase` for testing.
    ///
    /// Returns a successful health check result with all systems operational.
    struct MockHealthUseCase;

    #[async_trait]
    impl CheckHealthUseCase for MockHealthUseCase {
        async fn execute(&self) -> DomainResult<SystemHealth> {
            Ok(SystemHealth::new("OK".to_string(), true, 0))
        }
    }

    /// Mock implementation of `IdentityProvider` for testing.
    ///
    /// Returns a mock user for any valid token.
    struct MockIdentityProvider;

    #[async_trait]
    impl domain::identity::provider::IdentityProvider for MockIdentityProvider {
        async fn validate_token(&self, _token: String) -> DomainResult<User> {
            // For testing, return a mock user
            User::new("testuser".to_string())
        }
    }

    struct ErrorIdentityProvider(DomainError);

    #[async_trait]
    impl domain::identity::provider::IdentityProvider for ErrorIdentityProvider {
        async fn validate_token(&self, _token: String) -> DomainResult<User> {
            Err(self.0.clone())
        }
    }

    /// Creates a test router with mock services.
    ///
    /// This is used to test HTTP handlers in isolation without requiring
    /// a real database connection or Vouch Proxy.
    fn test_router_with_identity_provider(
        identity_provider: ValidateIdentityUseCase,
    ) -> Router {
        let health_use_case = Arc::new(MockHealthUseCase);
        let app_state = AppState::new(health_use_case, identity_provider);
        crate::http::router(app_state)
    }

    fn test_router() -> Router {
        test_router_with_identity_provider(Arc::new(MockIdentityProvider))
    }

    /// Helper function to extract JSON body from a response.
    ///
    /// Collects the response body and parses it as JSON.
    async fn body_json(body: Body) -> serde_json::Value {
        let bytes = body.collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn get_me_response_with_error(error: DomainError) -> (StatusCode, serde_json::Value) {
        let response = test_router_with_identity_provider(Arc::new(ErrorIdentityProvider(error)))
            .oneshot(
                Request::builder()
                    .uri("/me")
                    .header("X-Identity-Token", "test-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let json = body_json(response.into_body()).await;
        (status, json)
    }

    #[tokio::test]
    async fn get_me_with_valid_header_returns_user() {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .uri("/me")
                    .header("X-Identity-Token", "valid-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response.into_body()).await;
        assert_eq!(json["username"], "testuser");
    }

    #[tokio::test]
    async fn get_me_without_header_returns_401() {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .uri("/me")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let json = body_json(response.into_body()).await;
        assert_eq!(json["error"], "missing_identity_token");
    }

    #[tokio::test]
    async fn get_me_with_blank_header_returns_401() {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .uri("/me")
                    .header("X-Identity-Token", "   ")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let json = body_json(response.into_body()).await;
        assert_eq!(json["error"], "missing_identity_token");
    }

    #[tokio::test]
    async fn get_me_with_invalid_token_returns_401() {
        let (status, json) = get_me_response_with_error(DomainError::Authentication(
            "invalid_identity_token".to_string(),
        ))
        .await;

        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(json["error"], "invalid_identity_token");
    }

    #[tokio::test]
    async fn get_me_with_unavailable_identity_provider_returns_502() {
        let (status, json) = get_me_response_with_error(DomainError::PartnerUnavailable(
            "auth_service_unavailable".to_string(),
        ))
        .await;

        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(json["error"], "auth_service_unavailable");
    }

    #[tokio::test]
    async fn get_me_with_internal_error_returns_500() {
        let (status, json) = get_me_response_with_error(DomainError::Internal(
            "internal_error".to_string(),
        ))
        .await;

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(json["error"], "internal_server_error");
    }

    #[tokio::test]
    async fn get_health_without_header_is_accessible() {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }
}
