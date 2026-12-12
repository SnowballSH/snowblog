mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{TestApp, app_without_admin, get, send, send_raw};
use http_body_util::BodyExt;
use metrics::set_default_local_recorder;
use metrics_exporter_prometheus::PrometheusBuilder;
use snowblog_core::domain::{Language, PostStatus, Revision, Slug};
use snowblog_core::store::{AssetInput, NewPost, TranslationInput};

fn slug(s: &str) -> Slug {
    Slug::parse(s).unwrap()
}

fn lang(s: &str) -> Language {
    Language::parse(s).unwrap()
}

fn store_operations(exposition: &str, operation: &str) -> f64 {
    exposition
        .lines()
        .find(|line| {
            line.starts_with("snowblog_store_operations_total{")
                && line.contains(&format!("operation=\"{operation}\""))
                && line.contains("result=\"ok\"")
        })
        .map_or(0.0, |line| {
            line.rsplit_once(' ')
                .expect("Prometheus sample has a value")
                .1
                .parse()
                .expect("Prometheus sample value is numeric")
        })
}

async fn seed(app: &TestApp) {
    let service = app.service().await;
    for (name, tags, days_ago) in [
        ("alpha", vec!["typst".to_string()], 1),
        ("beta", vec!["typst".to_string(), "math".to_string()], 2),
    ] {
        service
            .store()
            .create_post(NewPost {
                slug: slug(name),
                default_language: lang("en"),
                tags,
                published_at: Some(
                    jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24 * days_ago),
                ),
            })
            .await
            .unwrap();
        service
            .save_translation(
                &slug(name),
                Revision(1),
                TranslationInput {
                    language: lang("en"),
                    title: format!("{name} title"),
                    description: format!("{name} description"),
                    source: format!("= {name} body"),
                },
            )
            .await
            .unwrap();
    }
    service
        .save_translation(
            &slug("alpha"),
            Revision(2),
            TranslationInput {
                language: lang("zh"),
                title: "阿尔法".to_string(),
                description: "中文描述".to_string(),
                source: "= 中文正文".to_string(),
            },
        )
        .await
        .unwrap();
    service
        .save_asset(
            &slug("alpha"),
            Revision(3),
            AssetInput {
                path: "assets/pic.png".to_string(),
                content: std::fs::read(common::package_root().join(
                    "../../crates/snowblog-core/tests/fixtures/blogs/assets/blue_square.png",
                ))
                .unwrap(),
                content_type: "image/png".to_string(),
            },
        )
        .await
        .unwrap();
    service.publish(&slug("alpha"), Revision(4)).await.unwrap();
    service.publish(&slug("beta"), Revision(2)).await.unwrap();

    service
        .store()
        .create_post(NewPost {
            slug: slug("hidden_draft"),
            default_language: lang("en"),
            tags: vec![],
            published_at: None,
        })
        .await
        .unwrap();
    service
        .save_translation(
            &slug("hidden_draft"),
            Revision(1),
            TranslationInput {
                language: lang("en"),
                title: "draft".into(),
                description: String::new(),
                source: "= draft".into(),
            },
        )
        .await
        .unwrap();

    service
        .store()
        .create_post(NewPost {
            slug: slug("archived_post"),
            default_language: lang("en"),
            tags: vec![],
            published_at: None,
        })
        .await
        .unwrap();
    service
        .store()
        .set_status(
            &slug("archived_post"),
            Revision(1),
            PostStatus::Archived,
            None,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn list_returns_published_only_ordered() {
    let app = app_without_admin().await;
    seed(&app).await;
    let (status, body) = send(&app, get("/api/v1/posts")).await;
    assert_eq!(status, StatusCode::OK);
    let slugs: Vec<&str> = body["posts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["slug"].as_str().unwrap())
        .collect();
    assert_eq!(slugs, vec!["alpha", "beta"]);
    let alpha = &body["posts"][0];
    assert_eq!(alpha["title"], "alpha title");
    assert_eq!(alpha["default_language"], "en");
    assert_eq!(
        alpha["languages"].as_array().unwrap().len(),
        2,
        "alpha should list en and zh"
    );
}

// Break caught: a listing that loads every post's sources and rendered HTML
// to emit titles and descriptions.
#[tokio::test(flavor = "current_thread")]
async fn list_reads_summaries_and_not_whole_published_copies() {
    let app = app_without_admin().await;
    seed(&app).await;
    let recorder = PrometheusBuilder::new().build_recorder();
    let handle = recorder.handle();
    let _recorder_guard = set_default_local_recorder(&recorder);

    let (status, body) = send(&app, get("/api/v1/posts")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["posts"].as_array().unwrap().len(), 2);

    let exposition = handle.render();
    assert_eq!(
        store_operations(&exposition, "list_published_summaries"),
        1.0
    );
    for whole_copy_read in ["list_published", "get_published", "list_posts", "get_post"] {
        assert_eq!(
            store_operations(&exposition, whole_copy_read),
            0.0,
            "the listing ran {whole_copy_read}"
        );
    }
}

#[tokio::test]
async fn list_entries_match_the_detail_summary() {
    let app = app_without_admin().await;
    seed(&app).await;
    for language in ["en", "zh"] {
        let (_, list) = send(&app, get(&format!("/api/v1/posts?language={language}"))).await;
        let (_, mut detail) = send(
            &app,
            get(&format!("/api/v1/posts/alpha?language={language}")),
        )
        .await;
        let summary = detail.as_object_mut().unwrap();
        for detail_only in ["language", "html", "rendered_with"] {
            assert!(summary.remove(detail_only).is_some());
        }
        assert_eq!(list["posts"][0], detail, "{language} entry differs");
    }
}

#[tokio::test]
async fn list_filters_by_tag_and_language() {
    let app = app_without_admin().await;
    seed(&app).await;
    let (_, body) = send(&app, get("/api/v1/posts?tag=math")).await;
    let posts = body["posts"].as_array().unwrap();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0]["slug"], "beta");

    let (_, body) = send(&app, get("/api/v1/posts?language=zh")).await;
    let posts = body["posts"].as_array().unwrap();
    assert_eq!(posts[0]["title"], "阿尔法", "zh title for alpha");
    assert_eq!(
        posts[1]["title"], "beta title",
        "beta falls back to default language"
    );
}

#[tokio::test]
async fn list_clamps_limit_and_paginates() {
    let app = app_without_admin().await;
    seed(&app).await;
    let (_, body) = send(&app, get("/api/v1/posts?limit=1&offset=1")).await;
    let posts = body["posts"].as_array().unwrap();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0]["slug"], "beta");

    let (status, _) = send(&app, get("/api/v1/posts?limit=1000")).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn detail_serves_html_with_language_fallback() {
    let app = app_without_admin().await;
    seed(&app).await;
    let (status, body) = send(&app, get("/api/v1/posts/alpha")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["language"], "en");
    assert!(body["html"].as_str().unwrap().contains("alpha body"));
    assert_eq!(body["rendered_with"]["renderer_version"], "0.15.1");

    let (_, body) = send(&app, get("/api/v1/posts/alpha?language=zh")).await;
    assert_eq!(body["language"], "zh");
    assert!(body["html"].as_str().unwrap().contains("中文正文"));
}

#[tokio::test]
async fn detail_hides_unpublished_posts() {
    let app = app_without_admin().await;
    seed(&app).await;
    for name in ["hidden_draft", "archived_post", "never_existed"] {
        let (status, body) = send(&app, get(&format!("/api/v1/posts/{name}"))).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{name} leaked");
        assert_eq!(body["code"], "not_found", "{name} distinguishable");
    }
}

#[tokio::test]
async fn detail_unavailable_language_404s() {
    let app = app_without_admin().await;
    seed(&app).await;
    let (status, body) = send(&app, get("/api/v1/posts/beta?language=zh")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "language_not_available");

    let (status, body) = send(&app, get("/api/v1/posts/beta?language=not%20a%20tag")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "invalid_language");
}

#[tokio::test]
async fn detail_etag_round_trip() {
    let app = app_without_admin().await;
    seed(&app).await;
    let first = send_raw(&app, get("/api/v1/posts/alpha")).await;
    assert_eq!(first.status(), StatusCode::OK);
    let etag = first.headers()[header::ETAG].to_str().unwrap().to_string();

    let request = Request::builder()
        .uri("/api/v1/posts/alpha")
        .header(header::IF_NONE_MATCH, &etag)
        .body(Body::empty())
        .unwrap();
    let cached = send_raw(&app, request).await;
    assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);

    let service = app.service().await;
    service
        .save_translation(
            &slug("alpha"),
            Revision(5),
            TranslationInput {
                language: lang("en"),
                title: "alpha title".into(),
                description: "alpha description".into(),
                source: "= alpha body edited".into(),
            },
        )
        .await
        .unwrap();
    let request = Request::builder()
        .uri("/api/v1/posts/alpha")
        .header(header::IF_NONE_MATCH, &etag)
        .body(Body::empty())
        .unwrap();
    let unpublished = send_raw(&app, request).await;
    assert_eq!(
        unpublished.status(),
        StatusCode::NOT_MODIFIED,
        "a draft save must not invalidate the published representation"
    );

    service.publish(&slug("alpha"), Revision(6)).await.unwrap();
    let request = Request::builder()
        .uri("/api/v1/posts/alpha")
        .header(header::IF_NONE_MATCH, &etag)
        .body(Body::empty())
        .unwrap();
    let fresh = send_raw(&app, request).await;
    assert_eq!(
        fresh.status(),
        StatusCode::OK,
        "etag must change on publish"
    );
    assert_ne!(fresh.headers()[header::ETAG].to_str().unwrap(), etag);
}

#[tokio::test]
async fn asset_served_with_content_type_and_etag() {
    let app = app_without_admin().await;
    seed(&app).await;
    let response = send_raw(&app, get("/api/v1/posts/alpha/assets/assets/pic.png")).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
    let etag = response.headers()[header::ETAG]
        .to_str()
        .unwrap()
        .to_string();

    let request = Request::builder()
        .uri("/api/v1/posts/alpha/assets/assets/pic.png")
        .header(header::IF_NONE_MATCH, &etag)
        .body(Body::empty())
        .unwrap();
    let cached = send_raw(&app, request).await;
    assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);
}

// Break caught: a conditional asset request that reads the blob before it
// can answer 304, so revalidation costs as much as a download.
#[tokio::test(flavor = "current_thread")]
async fn asset_revalidation_reads_metadata_and_not_the_blob() {
    let app = app_without_admin().await;
    seed(&app).await;
    let recorder = PrometheusBuilder::new().build_recorder();
    let handle = recorder.handle();
    let _recorder_guard = set_default_local_recorder(&recorder);
    let uri = "/api/v1/posts/alpha/assets/assets/pic.png";
    let conditional = |etag: &str| {
        Request::builder()
            .uri(uri)
            .header(header::IF_NONE_MATCH, etag)
            .body(Body::empty())
            .unwrap()
    };
    let reads = || {
        let exposition = handle.render();
        (
            store_operations(&exposition, "get_published_asset_ref"),
            store_operations(&exposition, "get_published_asset"),
        )
    };

    let full = send_raw(&app, get(uri)).await;
    assert_eq!(full.status(), StatusCode::OK);
    let etag = full.headers()[header::ETAG].to_str().unwrap().to_string();
    let content = full.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(reads(), (0.0, 1.0));

    let cached = send_raw(&app, conditional(&etag)).await;
    assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(cached.headers()[header::ETAG].to_str().unwrap(), etag);
    assert!(
        cached
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .is_empty()
    );
    assert_eq!(reads(), (1.0, 1.0), "a 304 read the blob");

    let changed = send_raw(&app, conditional("\"stale\"")).await;
    assert_eq!(changed.status(), StatusCode::OK);
    assert_eq!(changed.headers()[header::ETAG].to_str().unwrap(), etag);
    assert_eq!(
        changed.into_body().collect().await.unwrap().to_bytes(),
        content
    );
    assert_eq!(reads(), (2.0, 2.0));
}

#[tokio::test]
async fn asset_traversal_and_missing_404() {
    let app = app_without_admin().await;
    seed(&app).await;
    for path in [
        "/api/v1/posts/alpha/assets/assets/../../secret",
        "/api/v1/posts/alpha/assets/nope.png",
        "/api/v1/posts/hidden_draft/assets/assets/pic.png",
    ] {
        let response = send_raw(&app, get(path)).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path} leaked");
    }
}

#[tokio::test]
async fn etag_distinguishes_languages_with_identical_sources() {
    let app = app_without_admin().await;
    let service = app.service().await;
    service
        .store()
        .create_post(snowblog_core::store::NewPost {
            slug: slug("twins"),
            default_language: lang("en"),
            tags: vec![],
            published_at: Some(jiff::Timestamp::now()),
        })
        .await
        .unwrap();
    for (language, revision) in [("en", 1), ("zh", 2)] {
        service
            .save_translation(
                &slug("twins"),
                Revision(revision),
                TranslationInput {
                    language: lang(language),
                    title: format!("{language} twin"),
                    description: String::new(),
                    source: "= same body".into(),
                },
            )
            .await
            .unwrap();
    }
    service.publish(&slug("twins"), Revision(3)).await.unwrap();

    let en = send_raw(&app, get("/api/v1/posts/twins?language=en")).await;
    let zh = send_raw(&app, get("/api/v1/posts/twins?language=zh")).await;
    let en_etag = en.headers()[header::ETAG].to_str().unwrap().to_string();
    let zh_etag = zh.headers()[header::ETAG].to_str().unwrap().to_string();
    assert_ne!(en_etag, zh_etag, "etags must differ per language");
}

#[tokio::test]
async fn translation_without_render_is_language_not_available() {
    let app = app_without_admin().await;
    seed(&app).await;
    let service = app.service().await;
    let record = service
        .store()
        .get_post(&slug("beta"))
        .await
        .unwrap()
        .unwrap();
    service
        .save_translation(
            &slug("beta"),
            record.post.revision,
            TranslationInput {
                language: lang("fr"),
                title: "Cassé".into(),
                description: String::new(),
                source: "#undefined_fn()".into(),
            },
        )
        .await
        .unwrap();
    let (status, body) = send(&app, get("/api/v1/posts/beta?language=fr")).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "broken translation leaked: {body}"
    );
    assert_eq!(body["code"], "language_not_available");
}

#[tokio::test]
async fn etag_changes_when_renderer_version_changes() {
    let app = app_without_admin().await;
    seed(&app).await;
    let before = send_raw(&app, get("/api/v1/posts/beta")).await;
    let old_etag = before.headers()[header::ETAG].to_str().unwrap().to_string();

    let service = app.service().await;
    let record = service
        .store()
        .get_post(&slug("beta"))
        .await
        .unwrap()
        .unwrap();
    let copy = record.published.as_ref().unwrap();
    let render = copy.render(&lang("en")).unwrap();
    let stored = service
        .store()
        .replace_published_render(
            &record.post.id,
            &lang("en"),
            copy.revision,
            snowblog_core::store::RenderArtifact {
                html: render.html.clone(),
                renderer_version: "9.9.9".into(),
                input_hash: render.input_hash.clone(),
                warnings: vec![],
                rendered_at: jiff::Timestamp::now(),
            },
        )
        .await
        .unwrap();
    assert!(stored);

    let request = Request::builder()
        .uri("/api/v1/posts/beta")
        .header(header::IF_NONE_MATCH, &old_etag)
        .body(Body::empty())
        .unwrap();
    let after = send_raw(&app, request).await;
    assert_eq!(
        after.status(),
        StatusCode::OK,
        "a renderer upgrade must invalidate cached representations"
    );
    assert_ne!(after.headers()[header::ETAG].to_str().unwrap(), old_etag);
}
