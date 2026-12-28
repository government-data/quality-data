//! The language of each request: the one the web sends in
//! `Accept-Language` (the one the person chose, or the browser's).
//! Everything that runs inside answers in it: the server's messages
//! (`texts::tr!`) and the map form's catalog texts
//! (`quality::map_form::language`). Without it every answer was Spanish.

use axum::extract::Request;
use axum::http::header;
use axum::middleware::Next;
use axum::response::Response;
use texts::Language;

pub(crate) async fn per_request(request: Request, next: Next) -> Response {
    let language = request
        .headers()
        .get(header::ACCEPT_LANGUAGE)
        .and_then(|v| v.to_str().ok())
        .map(Language::from_accept_language)
        .unwrap_or_default();
    texts::within(language, next.run(request)).await
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::Request;
    use axum::routing::get;
    use axum::Router;
    use tower::ServiceExt;

    async fn answer(app: &Router, language: Option<&str>) -> String {
        let mut req = Request::builder().uri("/");
        if let Some(l) = language {
            req = req.header("accept-language", l);
        }
        let res = app
            .clone()
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(res.into_body(), 1024).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn answers_in_the_language_the_web_asks_for() {
        let app = Router::new()
            .route(
                "/",
                get(|| async { format!("{:?}", quality::map_form::language()) }),
            )
            .layer(axum::middleware::from_fn(super::per_request));
        assert_eq!(answer(&app, None).await, "Es");
        assert_eq!(answer(&app, Some("en-US,en;q=0.9")).await, "En");
        assert_eq!(answer(&app, Some("es-CO")).await, "Es");
    }
}
