pub(super) fn router() -> axum::Router<std::sync::Arc<super::AppState>> {
    axum::Router::new()
}
