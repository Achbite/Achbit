//! Metadata-only browsing for the public directory and its signed superset.
//! The executing Host picks the source. Search never returns install inputs.
//! The desktop reads the same validated catalog with its author details and
//! Host-eligible versions, so changing a filter needs no extra requests.
use super::{catalog, respond, watching_catalog, ApiResponse, NativePlugin, ReadyState};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

// Derived structs also accept positional JSON arrays. Require named fields
// without first collecting the request into a map that drops duplicate keys.
#[derive(Serialize)]
#[serde(transparent)]
pub(crate) struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        struct Fields<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Fields<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a marketplace object with named fields")
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                map: M,
            ) -> Result<Self::Value, M::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        input.deserialize_map(Fields(std::marker::PhantomData))
    }
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Search {
    query: String,
    kind: Option<String>,
    tags: Vec<String>,
    limit: Option<usize>,
    offset: usize,
    revision: Option<String>,
    // Only the desktop GET route can request details and an unpaged result.
    #[serde(skip)]
    desktop: bool,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Tag {
    id: String,
    name: String,
    #[serde(rename = "nameZhCN")]
    localized: String,
}

#[derive(Deserialize, Serialize)]
struct Listing {
    id: String,
    kind: String,
    name: String,
    description: String,
    #[serde(rename = "descriptionZhCN", skip_serializing_if = "Option::is_none")]
    localized: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    author: Option<String>,
    version: Option<String>,
    #[serde(default)]
    tags: Vec<Object<Tag>>,
    #[serde(
        skip_deserializing,
        rename = "registrationId",
        skip_serializing_if = "Option::is_none"
    )]
    registration: Option<&'static str>,
    #[serde(flatten, skip_serializing)]
    details: serde_json::Map<String, Value>,
    #[serde(skip)]
    versions: Vec<Value>,
}

#[derive(Serialize)]
struct Count<'a> {
    #[serde(flatten)]
    tag: &'a Tag,
    count: usize,
}

fn valid_id(id: &str) -> bool {
    id.len() <= 32
        && id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && id.split('-').all(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

fn valid_title(title: &str) -> bool {
    !title.is_empty()
        && title.trim() == title
        && title.chars().count() <= 64
        && !title.contains(char::is_control)
}

fn valid_kind(kind: &str) -> bool {
    matches!(kind, "cli" | "guidance" | "ui" | "service")
}

impl Search {
    fn validate(&self) -> Result<(), String> {
        if self.query.chars().count() > 240
            || self.kind.as_deref().is_some_and(|k| !valid_kind(k))
            || self.tags.len() > 12
            || self.tags.iter().any(|id| !valid_id(id))
            || self.tags.iter().collect::<BTreeSet<_>>().len() != self.tags.len()
            || self.limit.is_some_and(|n| !(1..=100).contains(&n))
            || self
                .revision
                .as_ref()
                .is_some_and(|r| r.is_empty() || r.len() > 80)
        {
            return Err("Invalid market query. Use a plugin kind, up to 12 distinct tag IDs and a limit of 1 to 100.".into());
        }
        Ok(())
    }

    fn page(&self, revision: String, listings: &[Object<Listing>]) -> Result<Value, String> {
        if self.revision.as_ref().is_some_and(|r| r != &revision) {
            return Err("The marketplace changed. Restart the search from the first page.".into());
        }
        let text = self.query.to_lowercase();
        let terms: Vec<_> = text.split_whitespace().collect();
        let mut ids = BTreeSet::new();
        let mut counts = BTreeMap::new();
        let mut plugins = Vec::new();
        let mut native = Vec::new();
        let mut total = 0;
        for Object(row) in listings {
            if row.id.trim().is_empty()
                || !ids.insert(&row.id)
                || !valid_kind(&row.kind)
                || row.name.trim().is_empty()
                || row.tags.len() > 12
            {
                return Err("Invalid or duplicate marketplace listing".into());
            }
            let mut tags = BTreeSet::new();
            for Object(tag) in &row.tags {
                if !valid_id(&tag.id)
                    || !valid_title(&tag.name)
                    || !valid_title(&tag.localized)
                    || !tags.insert(&tag.id)
                    || counts.entry(&tag.id).or_insert(Count { tag, count: 0 }).tag != tag
                {
                    return Err("Invalid, conflicting or duplicate marketplace tag".into());
                }
            }
            if self.desktop {
                let destination = if row.registration.is_some() {
                    &mut native
                } else {
                    &mut plugins
                };
                destination.push(row.desktop_item()?);
                continue;
            }
            if self.kind.as_ref().is_some_and(|kind| kind != &row.kind)
                || !self.tags.iter().all(|id| tags.contains(id))
                || !row.matches(&terms)
            {
                continue;
            }
            for id in tags {
                counts.get_mut(id).expect("declared tag").count += 1;
            }
            if total >= self.offset && plugins.len() < self.limit.unwrap_or(20) {
                plugins.push(serde_json::to_value(row).map_err(|e| e.to_string())?);
            }
            total += 1;
        }
        if self.desktop {
            return Ok(json!({"revision": revision, "target": super::target()?,
                "entries": plugins, "native": native}));
        }
        let end = self.offset.saturating_add(plugins.len());
        let tags: Vec<_> = counts.into_values().filter(|tag| tag.count > 0).collect();
        Ok(
            json!({"revision":revision,"plugins":plugins,"tags":tags,"total":total,"nextOffset":(end<total).then_some(end)}),
        )
    }

    fn public_page(&self, mut directory: Value) -> Result<Value, String> {
        if directory["schemaVersion"] != 1 {
            return Err("Unsupported public plugin directory format".into());
        }
        let rows = directory["plugins"].take();
        let digest = Sha256::digest(serde_json::to_vec(&rows).map_err(|e| e.to_string())?);
        let listings: Vec<Object<Listing>> =
            serde_json::from_value(rows).map_err(|e| e.to_string())?;
        self.page(format!("v1:{digest:x}"), &listings)
    }

    fn signed_page(&self, mut index: catalog::Catalog) -> Result<Value, String> {
        let mut listings = Vec::new();
        for row in std::mem::take(&mut index.rows) {
            let Object(mut listing) =
                serde_json::from_value::<Object<Listing>>(row).map_err(|e| e.to_string())?;
            // A publisher string or tag can never qualify a directory entry as native.
            if let Some(plugin) = NativePlugin::from_id(&listing.id) {
                listing.registration = Some(plugin.registration_id());
                listing.version = index.releases(plugin).first().map(|r| r.version.clone());
                if self.desktop {
                    listing.versions = super::market_versions(&index, plugin);
                }
            } else if self.desktop && listing.details.contains_key("versions") {
                // A new native type unknown to this Host has no local binding.
                // Do not interpret its metadata as an ordinary install offer.
                continue;
            }
            listings.push(Object(listing));
        }
        self.page(format!("v2:{}", index.revision), &listings)
    }
}

impl Listing {
    fn desktop_item(&self) -> Result<Value, String> {
        let mut item = serde_json::to_value(self).map_err(|e| e.to_string())?;
        if self.registration.is_some() {
            item["versions"] = json!(self.versions);
        } else {
            // Keep only the ordinary listing contract. A directory cannot
            // promote an entry via registrationId, publisherId or versions.
            for key in [
                "sourceCommit",
                "sourceUrl",
                "repositoryUrl",
                "licenseKind",
                "licenseName",
                "licenseUrl",
                "downloadUrl",
                "verification",
                "install",
            ] {
                if let Some(value) = self.details.get(key) {
                    item[key] = value.clone();
                }
            }
        }
        Ok(item)
    }

    fn matches(&self, terms: &[&str]) -> bool {
        if terms.is_empty() {
            return true;
        }
        let mut text = format!(
            "{} {} {} {} {}",
            self.id,
            self.name,
            self.description,
            self.localized.as_deref().unwrap_or(""),
            self.author.as_deref().unwrap_or("")
        );
        for Object(tag) in &self.tags {
            text.push_str(&format!(" {} {} {}", tag.id, tag.name, tag.localized));
        }
        let text = text.to_lowercase();
        terms.iter().all(|term| text.contains(term))
    }
}

pub(crate) async fn search(
    ReadyState(state): ReadyState,
    Json(Object(query)): Json<Object<Search>>,
) -> Json<ApiResponse> {
    if let Err(e) = query.validate() {
        return ApiResponse::error("plugin_market_invalid_query", e);
    }
    load(state, query).await
}

pub(crate) async fn desktop(ReadyState(state): ReadyState) -> Json<ApiResponse> {
    load(
        state,
        Search {
            desktop: true,
            ..Search::default()
        },
    )
    .await
}

async fn load(state: crate::AppState, query: Search) -> Json<ApiResponse> {
    if catalog::signed_source_requested() {
        return respond("plugin_market_failed", move || {
            query.signed_page(watching_catalog(&state, catalog::fetch)?)
        })
        .await;
    }
    let (_, directory) = match crate::plugin_installation::public_catalog().await {
        Ok(result) => result,
        Err(e) => return ApiResponse::error("plugin_market_failed", e),
    };
    respond("plugin_market_failed", move || query.public_page(directory)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Value {
        let shared = json!({"id":"text-tools","name":"Text tools","nameZhCN":"文字工具"});
        let second = json!({"id":"format","name":"Format","nameZhCN":"格式化"});
        json!({"schemaVersion":1, "plugins":[
            {"id":"legacy","name":"Legacy","description":"Older","kind":"cli","version":"1.0.0"},
            {"id":"echo","name":"Echo","description":"Repeat","kind":"guidance","tags":[shared]},
            {"id":"achbit-pdf","kind":"ui","name":"Renderer","description":"Plugin","author":"Me",
            "registrationId":"native:achbit-pdf","publisherId":"achbite","install":{"manifestId":"pdf"},
            "downloadUrl":"https://example.org/other","tags":[second,shared]}
        ]})
    }

    #[test]
    fn desktop_native_listing_only_uses_host_selected_versions() {
        let mut raw = fixture()["plugins"][2].take();
        raw["kind"] = json!("cli");
        raw["versions"] = json!([{"version":"8.0.0","manifest":"hidden","downloadUrl":"other"}]);
        let Object(mut row): Object<Listing> = serde_json::from_value(raw).unwrap();
        assert!(row.registration.is_none());
        assert!(row.desktop_item().unwrap().get("versions").is_none());
        row.registration = Some(NativePlugin::Pdf.registration_id());
        let item = row.desktop_item().unwrap();
        assert_eq!(item["versions"], json!([]));
        assert!(item.get("downloadUrl").is_none());
        assert!(item.get("install").is_none());
        row.versions
            .push(json!({"version":"1.0.0","bytes":45,"sha256":"f".repeat(64)}));
        assert_eq!(row.desktop_item().unwrap()["versions"], json!(row.versions));
    }

    #[test]
    fn desktop_catalog_is_complete_but_keeps_public_entries_ordinary() {
        let mut directory = fixture();
        for i in 0..110 {
            directory["plugins"].as_array_mut().unwrap().push(json!({
                "id":format!("more-{i}"),"name":"Demo","kind":"ui","description":"Example"
            }));
        }
        let view = Search {
            desktop: true,
            ..Search::default()
        };
        assert!(serde_json::from_value::<Search>(json!({"desktop":true})).is_err());
        let response = view.public_page(directory.clone()).unwrap();
        assert_eq!(response["entries"].as_array().unwrap().len(), 113);
        assert_eq!(response["native"], json!([]));
        assert!(response["target"].is_string());
        let row = &response["entries"][2];
        assert_eq!(row["tags"], directory["plugins"][2]["tags"]);
        assert_eq!(row["install"], directory["plugins"][2]["install"]);
        assert_eq!(row["downloadUrl"], "https://example.org/other");
        for field in ["registrationId", "publisherId", "versions"] {
            assert!(row.get(field).is_none());
        }
        directory["plugins"][1]["tags"][0]["name"] = json!("Alias");
        assert!(view.public_page(directory).is_err());
    }

    #[test]
    fn untagged_rows_are_browsable_and_tag_counts_precede_paging() {
        let original = Search::default().public_page(fixture()).unwrap();
        assert_eq!(original["total"], 3);
        assert_eq!(original["plugins"][0]["tags"], json!([]));
        assert_eq!(original["tags"][1]["count"], 2);
        let mut q = Search {
            tags: vec!["text-tools".into()],
            limit: Some(1),
            ..Default::default()
        };
        let page = q.public_page(fixture()).unwrap();
        assert_eq!(page["total"], 2);
        assert_eq!(page["plugins"][0]["id"], "echo");
        assert_eq!(page["nextOffset"], 1);
        assert_eq!(page["tags"], original["tags"]);
        q.offset = 1;
        q.revision = Some(page["revision"].as_str().unwrap().into());
        let next = q.public_page(fixture()).unwrap();
        assert_eq!(next["plugins"][0]["id"], "achbit-pdf");
        for field in ["registrationId", "install", "downloadUrl", "publisherId"] {
            assert!(next["plugins"][0].get(field).is_none());
        }
        assert!(next["nextOffset"].is_null());
        q.offset = usize::MAX;
        assert_eq!(q.public_page(fixture()).unwrap()["plugins"], json!([]));
        let mut changed = fixture();
        changed["plugins"][0]["name"] = json!("Changed");
        assert!(q.public_page(changed).is_err());
    }

    #[test]
    fn text_kind_and_bilingual_tag_filters_intersect_without_reordering() {
        let mut q = Search {
            tags: vec!["format".into(), "text-tools".into()],
            query: "文字 FoRmAt me".into(),
            kind: Some("ui".into()),
            ..Default::default()
        };
        let page = q.public_page(fixture()).unwrap();
        assert_eq!(page["total"], 1);
        assert_eq!(page["tags"][1]["count"], 1);
        q.kind = Some("cli".into());
        assert_eq!(q.public_page(fixture()).unwrap()["total"], 0);
        q.kind = None;
        q.tags = vec!["unknown".into()];
        assert_eq!(q.public_page(fixture()).unwrap()["tags"], json!([]));
    }

    #[test]
    fn a_browse_request_must_be_an_object() {
        assert!(serde_json::from_value::<Object<Search>>(json!([])).is_err());
        assert!(
            serde_json::from_str::<Object<Search>>(r#"{"tags":[],"tags":["reading"]}"#).is_err()
        );
        assert!(serde_json::from_str::<Object<Search>>("{}").is_ok());
    }

    #[test]
    fn positional_arrays_cannot_impersonate_listings_or_tags() {
        let mut dir = fixture();
        dir["plugins"][1]["tags"] = json!([["text-tools", "Text tools", "文字工具"]]);
        assert!(Search::default().public_page(dir).is_err());
        let positional = json!({"schemaVersion":1, "plugins":[["id","cli","title","description",null,null,"1.0.0",[]]]});
        assert!(Search::default().public_page(positional).is_err());
    }

    #[test]
    fn invalid_queries_and_ambiguous_tag_definitions_are_rejected() {
        for bad in [
            json!({"tags":["read","read"]}),
            json!({"tags":[""]}),
            json!({"tags":["0pdf"]}),
            json!({"tags":["read--pdf"]}),
            json!({"tags":["x".repeat(33)]}),
            json!({"tags":["read-"]}),
            json!({"kind":"other"}),
            json!({"query":"问".repeat(241)}),
            json!({"tags":(0..13).map(|i|format!("x{i}")).collect::<Vec<_>>()}),
            json!({"limit":0}),
            json!({"limit":101}),
        ] {
            assert!(serde_json::from_value::<Search>(bad)
                .unwrap()
                .validate()
                .is_err());
        }
        assert!(serde_json::from_value::<Search>(json!({"index":"https://example.org"})).is_err());
        for invalid in [
            json!(""),
            json!(" title"),
            json!("bad\ntext"),
            json!("字".repeat(65)),
            json!("Different"),
        ] {
            let mut dir = fixture();
            dir["plugins"][2]["tags"][1]["name"] = invalid;
            assert!(Search::default().public_page(dir).is_err());
        }
        let mut dir = fixture();
        dir["plugins"][2]["tags"][0] = dir["plugins"][2]["tags"][1].clone();
        assert!(Search::default().public_page(dir).is_err());
    }
}
