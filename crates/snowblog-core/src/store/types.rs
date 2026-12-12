use jiff::Timestamp;
use serde::Serialize;

use crate::domain::{Diagnostic, Language, PostId, PostStatus, Revision, Slug};

#[derive(Clone, Debug)]
pub struct NewPost {
    pub slug: Slug,
    pub default_language: Language,
    pub tags: Vec<String>,
    pub published_at: Option<Timestamp>,
}

#[derive(Clone, Debug, Default)]
pub struct PostPatch {
    pub slug: Option<Slug>,
    pub default_language: Option<Language>,
    pub tags: Option<Vec<String>>,
    pub published_at: Option<Option<Timestamp>>,
}

#[derive(Clone, Debug)]
pub struct TranslationInput {
    pub language: Language,
    pub title: String,
    pub description: String,
    pub source: String,
}

#[derive(Clone, Debug)]
pub struct AssetInput {
    pub path: String,
    pub content: Vec<u8>,
    pub content_type: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Post {
    pub id: PostId,
    pub slug: Slug,
    pub status: PostStatus,
    pub default_language: Language,
    pub revision: Revision,
    pub tags: Vec<String>,
    pub published_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Clone, Debug, Serialize)]
pub struct Translation {
    pub language: Language,
    pub title: String,
    pub description: String,
    pub source: String,
    pub updated_at: Timestamp,
}

#[derive(Clone, Debug, Serialize)]
pub struct StoredRender {
    pub language: Language,
    pub html: String,
    pub renderer_version: String,
    pub input_hash: String,
    pub warnings: Vec<Diagnostic>,
    pub rendered_at: Timestamp,
}

#[derive(Clone, Debug)]
pub struct RenderArtifact {
    pub html: String,
    pub renderer_version: String,
    pub input_hash: String,
    pub warnings: Vec<Diagnostic>,
    pub rendered_at: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AssetRef {
    pub path: String,
    pub content_type: String,
    pub content_hash: String,
}

#[derive(Clone, Debug)]
pub struct Asset {
    pub path: String,
    pub content: Vec<u8>,
    pub content_type: String,
    pub content_hash: String,
    pub updated_at: Timestamp,
}

/// The working copy of a post, plus the published copy when one exists.
#[derive(Clone, Debug)]
pub struct PostRecord {
    pub post: Post,
    pub translations: Vec<Translation>,
    pub renders: Vec<StoredRender>,
    pub asset_manifest: Vec<AssetRef>,
    pub published: Option<PublishedCopy>,
}

impl PostRecord {
    pub fn translation(&self, language: &Language) -> Option<&Translation> {
        self.translations.iter().find(|t| &t.language == language)
    }

    pub fn render(&self, language: &Language) -> Option<&StoredRender> {
        self.renders.iter().find(|r| &r.language == language)
    }

    /// What the working copy would change if it were published now; `None`
    /// when the post has no published copy to compare against.
    pub fn unpublished_changes(&self) -> Option<DraftChanges> {
        let published = self.published.as_ref()?;
        let metadata = self.post.default_language != published.default_language
            || self.post.tags != published.tags
            || self.post.published_at != published.published_at;
        let same_content = |draft: &Translation, live: &Translation| {
            draft.title == live.title
                && draft.description == live.description
                && draft.source == live.source
        };
        let edited = self.translations.iter().filter(|draft| {
            published
                .translation(&draft.language)
                .is_none_or(|live| !same_content(draft, live))
        });
        let removed = published
            .translations
            .iter()
            .filter(|live| self.translation(&live.language).is_none());
        let mut translations: Vec<Language> = edited
            .chain(removed)
            .map(|translation| translation.language.clone())
            .collect();
        translations.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        Some(DraftChanges {
            metadata,
            translations,
            assets: self.asset_manifest != published.asset_manifest,
        })
    }
}

/// The snapshot public reads serve: promoted from the working copy on
/// publish and untouched by saves until the next publish.
#[derive(Clone, Debug)]
pub struct PublishedCopy {
    /// The post revision this copy was promoted at; the public ETag basis.
    pub revision: Revision,
    pub promoted_at: Timestamp,
    pub default_language: Language,
    pub tags: Vec<String>,
    pub published_at: Option<Timestamp>,
    pub translations: Vec<Translation>,
    pub renders: Vec<StoredRender>,
    pub asset_manifest: Vec<AssetRef>,
}

impl PublishedCopy {
    pub fn translation(&self, language: &Language) -> Option<&Translation> {
        self.translations.iter().find(|t| &t.language == language)
    }

    pub fn render(&self, language: &Language) -> Option<&StoredRender> {
        self.renders.iter().find(|r| &r.language == language)
    }
}

#[derive(Clone, Debug)]
pub struct PublishedPost {
    pub id: PostId,
    pub slug: Slug,
    pub copy: PublishedCopy,
}

/// A published post as listings show it: metadata and translation titles,
/// without sources, renders or assets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishedSummary {
    pub id: PostId,
    pub slug: Slug,
    pub default_language: Language,
    pub tags: Vec<String>,
    pub published_at: Option<Timestamp>,
    pub translations: Vec<TranslationSummary>,
}

impl PublishedSummary {
    pub fn translation(&self, language: &Language) -> Option<&TranslationSummary> {
        self.translations.iter().find(|t| &t.language == language)
    }
}

impl From<&PublishedPost> for PublishedSummary {
    fn from(post: &PublishedPost) -> Self {
        Self {
            id: post.id,
            slug: post.slug.clone(),
            default_language: post.copy.default_language.clone(),
            tags: post.copy.tags.clone(),
            published_at: post.copy.published_at,
            translations: post
                .copy
                .translations
                .iter()
                .map(TranslationSummary::from)
                .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranslationSummary {
    pub language: Language,
    pub title: String,
    pub description: String,
}

impl From<&Translation> for TranslationSummary {
    fn from(translation: &Translation) -> Self {
        Self {
            language: translation.language.clone(),
            title: translation.title.clone(),
            description: translation.description.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DraftChanges {
    pub metadata: bool,
    pub translations: Vec<Language>,
    pub assets: bool,
}

impl DraftChanges {
    pub fn is_empty(&self) -> bool {
        !self.metadata && self.translations.is_empty() && !self.assets
    }
}

#[derive(Clone, Debug)]
pub struct PublishedFilter {
    pub tag: Option<String>,
    pub limit: u32,
    pub offset: u32,
}

impl Default for PublishedFilter {
    fn default() -> Self {
        Self {
            tag: None,
            limit: 20,
            offset: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PostFilter {
    pub status: Option<PostStatus>,
    pub tag: Option<String>,
    pub limit: u32,
    pub offset: u32,
}

impl Default for PostFilter {
    fn default() -> Self {
        Self {
            status: None,
            tag: None,
            limit: 20,
            offset: 0,
        }
    }
}
