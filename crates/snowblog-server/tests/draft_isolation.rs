mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{TEST_TOKEN, TestApp, admin_json, app_with_admin, get, send, send_raw, with_if_match};
use http_body_util::BodyExt;
use serde_json::{Value, json};

const PUBLIC_READS: [&str; 7] = [
    "/api/v1/posts",
    "/api/v1/posts?tag=typst",
    "/api/v1/posts?language=zh",
    "/api/v1/posts/essay",
    "/api/v1/posts/essay?language=zh",
    "/api/v1/posts/essay/assets/figure.png",
    "/api/v1/posts/essay/assets/data/notes.txt",
];

#[derive(Debug, PartialEq)]
struct PublicResponse {
    status: StatusCode,
    etag: Option<String>,
    content_type: Option<String>,
    body: Vec<u8>,
}

async fn public_read(app: &TestApp, uri: &str) -> PublicResponse {
    let response = send_raw(app, get(uri)).await;
    let header_text = |name: header::HeaderName| {
        response
            .headers()
            .get(name)
            .map(|value| value.to_str().unwrap().to_string())
    };
    PublicResponse {
        status: response.status(),
        etag: header_text(header::ETAG),
        content_type: header_text(header::CONTENT_TYPE),
        body: response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    }
}

async fn public_surface(app: &TestApp) -> Vec<(&'static str, PublicResponse)> {
    let mut surface = Vec::new();
    for uri in PUBLIC_READS {
        surface.push((uri, public_read(app, uri).await));
    }
    surface
}

fn put_asset(path: &str, content: &'static [u8], content_type: &str) -> Request<Body> {
    Request::builder()
        .method("PUT")
        .uri(format!("/api/v1/admin/posts/essay/assets/{path}"))
        .header(header::AUTHORIZATION, format!("Bearer {TEST_TOKEN}"))
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(content))
        .unwrap()
}

fn put_translation(language: &str, title: &str, source: &str) -> Request<Body> {
    admin_json(
        "PUT",
        &format!("/api/v1/admin/posts/essay/translations/{language}"),
        json!({"title": title, "description": format!("About {title}"), "source": source}),
    )
}

/// Sends an admin mutation with the post's current revision and returns the
/// updated post, so a sequence of edits never hard-codes revisions.
async fn mutate(app: &TestApp, revision: &mut i64, request: Request<Body>) -> Value {
    let (status, body) = send(app, with_if_match(request, *revision)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let post = if body.get("post").is_some() {
        body["post"].clone()
    } else {
        body
    };
    *revision = post["revision"].as_i64().unwrap();
    post
}

/// Creates and publishes `essay`: two translations, two tags, two assets.
async fn publish_essay(app: &TestApp) -> i64 {
    let (status, body) = send(
        app,
        admin_json(
            "POST",
            "/api/v1/admin/posts",
            json!({"slug": "essay", "default_language": "en", "tags": ["typst", "math"]}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut revision = 1;
    mutate(
        app,
        &mut revision,
        put_asset("figure.png", b"published figure", "image/png"),
    )
    .await;
    mutate(
        app,
        &mut revision,
        put_asset("data/notes.txt", b"published notes", "text/plain"),
    )
    .await;
    mutate(
        app,
        &mut revision,
        put_translation("en", "Essay", "= Published essay"),
    )
    .await;
    mutate(
        app,
        &mut revision,
        put_translation("zh", "文章", "= 已发布"),
    )
    .await;
    let published = mutate(
        app,
        &mut revision,
        admin_json("POST", "/api/v1/admin/posts/essay/publish", json!(null)),
    )
    .await;
    assert_eq!(published["status"], "published");
    assert_eq!(published["has_unpublished_changes"], false);
    revision
}

/// Changes every part of the working copy an author can save.
async fn rework_draft(app: &TestApp, revision: &mut i64) -> Value {
    mutate(
        app,
        revision,
        put_translation("en", "Rewritten", "= Rewritten essay"),
    )
    .await;
    mutate(app, revision, put_translation("fr", "Essai", "= Brouillon")).await;
    mutate(
        app,
        revision,
        admin_json(
            "DELETE",
            "/api/v1/admin/posts/essay/translations/zh",
            json!(null),
        ),
    )
    .await;
    mutate(
        app,
        revision,
        admin_json(
            "PATCH",
            "/api/v1/admin/posts/essay",
            json!({
                "default_language": "fr",
                "tags": ["rewritten"],
                "published_at": "2001-01-01T00:00:00Z",
            }),
        ),
    )
    .await;
    mutate(
        app,
        revision,
        put_asset("figure.png", b"draft figure", "image/png"),
    )
    .await;
    mutate(
        app,
        revision,
        put_asset("draft_only.png", b"draft only", "image/png"),
    )
    .await;
    mutate(
        app,
        revision,
        admin_json(
            "DELETE",
            "/api/v1/admin/posts/essay/assets/data/notes.txt",
            json!(null),
        ),
    )
    .await
}

#[tokio::test]
async fn saving_a_published_post_changes_no_public_response_until_publish() {
    let app = app_with_admin().await;
    let mut revision = publish_essay(&app).await;
    let before = public_surface(&app).await;
    for (uri, response) in &before {
        assert_eq!(response.status, StatusCode::OK, "{uri} is not served");
    }

    let draft = rework_draft(&app, &mut revision).await;
    let (status, preview) = send(
        &app,
        admin_json(
            "POST",
            "/api/v1/admin/posts/essay/preview",
            json!({"source": "= Previewed draft"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        preview["html"]
            .as_str()
            .unwrap()
            .contains("Previewed draft")
    );

    assert_eq!(
        public_surface(&app).await,
        before,
        "a draft save changed a public response"
    );
    let draft_only = public_read(&app, "/api/v1/posts/essay/assets/draft_only.png").await;
    assert_eq!(draft_only.status, StatusCode::NOT_FOUND);
    let (status, _) = send(&app, get("/api/v1/posts/essay?language=fr")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a draft translation leaked");
    for (uri, response) in &before {
        let revalidation = Request::builder()
            .uri(*uri)
            .header(
                header::IF_NONE_MATCH,
                response.etag.as_deref().unwrap_or("\"none\""),
            )
            .body(Body::empty())
            .unwrap();
        let revalidated = send_raw(&app, revalidation).await;
        if response.etag.is_some() {
            assert_eq!(revalidated.status(), StatusCode::NOT_MODIFIED, "{uri}");
        }
    }

    assert_eq!(draft["has_unpublished_changes"], true);
    assert_eq!(
        draft["unpublished_changes"],
        json!({"metadata": true, "translations": ["en", "fr", "zh"], "assets": true})
    );
    assert_eq!(draft["published"]["default_language"], "en");
    assert_eq!(draft["published"]["tags"], json!(["math", "typst"]));
    assert_eq!(draft["published"]["translations"][0]["title"], "Essay");
    assert_eq!(draft["translations"][0]["title"], "Rewritten");

    let published = mutate(
        &app,
        &mut revision,
        admin_json("POST", "/api/v1/admin/posts/essay/publish", json!(null)),
    )
    .await;
    assert_eq!(published["has_unpublished_changes"], false);
    assert_eq!(published["published"]["revision"], revision);

    let detail = public_read(&app, "/api/v1/posts/essay").await;
    let body: Value = serde_json::from_slice(&detail.body).unwrap();
    assert_eq!(body["language"], "fr");
    assert_eq!(body["tags"], json!(["rewritten"]));
    assert_eq!(body["published_at"], "2001-01-01T00:00:00Z");
    assert_eq!(body["languages"], json!(["en", "fr"]));
    assert!(body["html"].as_str().unwrap().contains("Brouillon"));
    assert_ne!(detail.etag, before[3].1.etag);
    let english = public_read(&app, "/api/v1/posts/essay?language=en").await;
    assert!(
        String::from_utf8(english.body)
            .unwrap()
            .contains("Rewritten essay")
    );
    assert_eq!(
        public_read(&app, "/api/v1/posts/essay/assets/figure.png")
            .await
            .body,
        b"draft figure"
    );
    assert_eq!(
        public_read(&app, "/api/v1/posts/essay/assets/draft_only.png")
            .await
            .status,
        StatusCode::OK
    );
    for removed in [
        "/api/v1/posts/essay/assets/data/notes.txt",
        "/api/v1/posts/essay?language=zh",
    ] {
        assert_eq!(
            public_read(&app, removed).await.status,
            StatusCode::NOT_FOUND
        );
    }
}

#[tokio::test]
async fn discard_returns_the_draft_to_the_published_copy() {
    let app = app_with_admin().await;
    let mut revision = publish_essay(&app).await;
    let (_, published_view) = send(
        &app,
        admin_json("GET", "/api/v1/admin/posts/essay", json!(null)),
    )
    .await;
    let before = public_surface(&app).await;
    rework_draft(&app, &mut revision).await;

    let restored = mutate(
        &app,
        &mut revision,
        admin_json("POST", "/api/v1/admin/posts/essay/discard", json!(null)),
    )
    .await;

    assert_eq!(restored["has_unpublished_changes"], false);
    assert_eq!(restored["status"], "published");
    for field in [
        "default_language",
        "tags",
        "published_at",
        "translations",
        "renders",
        "assets",
        "freshness",
        "published",
    ] {
        assert_eq!(
            restored[field], published_view[field],
            "{field} not restored"
        );
    }
    assert_eq!(public_surface(&app).await, before);
}

#[tokio::test]
async fn discard_is_refused_without_a_published_copy_or_precondition() {
    let app = app_with_admin().await;
    let (status, body) = send(
        &app,
        admin_json(
            "POST",
            "/api/v1/admin/posts",
            json!({"slug": "essay", "default_language": "en"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["published"], Value::Null);
    assert_eq!(body["has_unpublished_changes"], false);
    assert_eq!(body["unpublished_changes"], Value::Null);

    let discard = || admin_json("POST", "/api/v1/admin/posts/essay/discard", json!(null));
    let (status, body) = send(&app, discard()).await;
    assert_eq!(status, StatusCode::PRECONDITION_REQUIRED, "{body}");
    let (status, body) = send(&app, with_if_match(discard(), 1)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "not_published");
    let (status, body) = send(&app, with_if_match(discard(), 9)).await;
    assert_eq!(status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(body["code"], "revision_mismatch");
}

#[tokio::test]
async fn unpublish_hides_the_post_and_keeps_the_working_copy() {
    let app = app_with_admin().await;
    let mut revision = publish_essay(&app).await;
    mutate(
        &app,
        &mut revision,
        put_translation("en", "Rewritten", "= Rewritten essay"),
    )
    .await;

    let unpublished = mutate(
        &app,
        &mut revision,
        admin_json("POST", "/api/v1/admin/posts/essay/unpublish", json!(null)),
    )
    .await;

    assert_eq!(unpublished["status"], "draft");
    assert_eq!(unpublished["published"], Value::Null);
    assert_eq!(unpublished["has_unpublished_changes"], false);
    assert_eq!(unpublished["translations"][0]["title"], "Rewritten");
    for uri in PUBLIC_READS.iter().skip(3) {
        assert_eq!(
            public_read(&app, uri).await.status,
            StatusCode::NOT_FOUND,
            "{uri}"
        );
    }
    let list = public_read(&app, "/api/v1/posts").await;
    assert_eq!(String::from_utf8(list.body).unwrap(), r#"{"posts":[]}"#);

    mutate(
        &app,
        &mut revision,
        admin_json("POST", "/api/v1/admin/posts/essay/publish", json!(null)),
    )
    .await;
    let detail = public_read(&app, "/api/v1/posts/essay").await;
    assert!(
        String::from_utf8(detail.body)
            .unwrap()
            .contains("Rewritten essay")
    );
}
