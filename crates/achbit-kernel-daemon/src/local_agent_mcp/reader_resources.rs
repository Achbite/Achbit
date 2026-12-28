//! Only an opted-in native network reader can reuse private source files.
//! The plugin resolves version identity, locks and atomically writes each source.
//! The Host never caches an execution, a grant, or an executable lease.
use super::{sources::McpServerContract, McpRuntime, McpRuntimeError};
use crate::{local_agent_first_party_plugins::ReaderStorage, local_agent_kernel::PermissionMode};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tempfile::TempDir;

const LIFETIME: Duration = Duration::from_secs(300);
const MAX_DIRECTORIES: usize = 8;
const MAX_FILES: usize = 32;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
struct Scope {
    session: String,
    target: Value,
    network: PermissionMode,
    plugin: &'static str,
    operation: String,
    digest: String,
    generation: u64,
}

#[derive(Debug, Clone)]
pub(super) struct Reader {
    storage: ReaderStorage,
    scope: Scope,
    resources: ReaderResources,
}

impl Reader {
    pub(super) fn from_contract(contract: &McpServerContract, name: &str) -> Option<Self> {
        let McpServerContract::FirstParty {
            tools,
            reader: Some(binding),
        } = contract
        else {
            return None;
        };
        let storage = tools
            .iter()
            .find(|t| t.remote_name == name)?
            .reader_storage
            .clone()?;
        Some(Self {
            storage,
            scope: Scope {
                session: String::new(),
                target: Value::Null,
                network: PermissionMode::Deny,
                plugin: binding.plugin.slug(),
                operation: name.to_owned(),
                digest: binding.sha256.clone(),
                generation: binding.generation,
            },
            resources: ReaderResources::default(),
        })
    }

    pub(super) fn prepare(
        &self,
        input: &mut Value,
        metadata: &mut Value,
    ) -> Result<Option<Resource>, McpRuntimeError> {
        let dirs = achbit_host_connection::UserDirectories::resolve()
            .map_err(|e| McpRuntimeError::new("plugin_directory_unavailable", e.to_string()))?;
        let private = &mut metadata["achbit"];
        private[&self.storage.rate_field] = json!(dirs.cache_dir.join(self.scope.plugin));
        let Some(field) = &self.storage.cache_field else {
            return Ok(None);
        };
        // Host option only. Older signed readers still receive their original arguments.
        let refresh = input
            .as_object_mut()
            .and_then(|args| args.remove("refresh"));
        let force = match refresh {
            Some(Value::Bool(value)) => value,
            None => false,
            _ => {
                return Err(McpRuntimeError::new(
                    "tool_input_invalid",
                    "refresh must be boolean",
                ))
            }
        };
        let resource = self.resources.acquire(&self.scope, force, Instant::now())?;
        private[field] = json!(resource.dir.path());
        Ok(Some(resource))
    }
}

impl McpRuntime {
    pub(crate) fn bind_reader_resources(
        &mut self,
        resources: &ReaderResources,
        session: &str,
        target: &Value,
        network: PermissionMode,
    ) {
        if self.tools.values().all(|tool| tool.reader.is_none()) {
            return;
        }
        for reader in Arc::make_mut(&mut self.tools)
            .values_mut()
            .filter_map(|tool| tool.reader.as_mut())
        {
            reader.scope.session = session.to_owned();
            reader.scope.target = target.clone();
            reader.scope.network = network;
            reader.resources = resources.clone();
        }
    }
}

#[derive(Debug)]
struct Entry {
    scope: Scope,
    expires: Instant,
    dir: Arc<TempDir>,
}

#[derive(Clone, Debug)]
pub(crate) struct ReaderResources {
    entries: Arc<Mutex<VecDeque<Entry>>>,
    runtime: Option<tokio::runtime::Handle>,
}

impl Default for ReaderResources {
    fn default() -> Self {
        Self {
            entries: Arc::default(),
            runtime: tokio::runtime::Handle::try_current().ok(),
        }
    }
}

impl ReaderResources {
    fn acquire(
        &self,
        scope: &Scope,
        force: bool,
        now: Instant,
    ) -> Result<Resource, McpRuntimeError> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let mut retired = Vec::new();
        let mut hit = None;
        for index in (0..entries.len()).rev() {
            let entry = &entries[index];
            let same_reader = entry.scope.session == scope.session
                && entry.scope.plugin == scope.plugin
                && entry.scope.operation == scope.operation;
            if entry.expires <= now || same_reader && (force || &entry.scope != scope) {
                retired.push(entries.remove(index).unwrap());
            } else if &entry.scope == scope {
                hit = entries.remove(index);
            }
        }
        let entry = match hit {
            Some(entry) => entry,
            None => {
                let mut builder = tempfile::Builder::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    builder.permissions(std::fs::Permissions::from_mode(0o700));
                }
                let dir = builder
                    .tempdir()
                    .map_err(|e| McpRuntimeError::new("reader_cache_unavailable", e.to_string()))?;
                if entries.len() >= MAX_DIRECTORIES {
                    retired.extend(entries.pop_front());
                }
                let dir = Arc::new(dir);
                if let Some(runtime) = &self.runtime {
                    let weak = Arc::downgrade(&self.entries);
                    let resource = Arc::downgrade(&dir);
                    runtime.spawn(async move {
                        tokio::time::sleep(LIFETIME).await;
                        if let (Some(entries), Some(dir)) = (weak.upgrade(), resource.upgrade()) {
                            entries
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .retain(|e| !Arc::ptr_eq(&e.dir, &dir));
                        }
                    });
                }
                Entry {
                    scope: scope.clone(),
                    expires: now + LIFETIME,
                    dir,
                }
            }
        };
        let dir = entry.dir.clone();
        entries.push_back(entry);
        drop(entries);
        drop(retired);
        Ok(Resource {
            dir,
            resources: self.clone(),
        })
    }

    pub(crate) fn remove_session(&self, session: &str) {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|entry| entry.scope.session != session);
    }

    pub(crate) fn clear(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

pub(super) struct Resource {
    dir: Arc<TempDir>,
    resources: ReaderResources,
}

impl Resource {
    pub(super) fn finish(self, success: bool) {
        if !success || !within_budget(self.dir.path()).unwrap_or(false) {
            self.resources
                .entries
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|e| !Arc::ptr_eq(&e.dir, &self.dir));
        }
    }
}

fn within_budget(path: &Path) -> std::io::Result<bool> {
    let mut remaining = MAX_BYTES;
    for (index, file) in std::fs::read_dir(path)?.enumerate() {
        let metadata = file?.metadata()?;
        if index >= MAX_FILES || !metadata.is_file() || metadata.len() > remaining {
            return Ok(false);
        }
        remaining -= metadata.len();
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> Scope {
        Scope {
            session: "a".into(),
            target: json!("native"),
            network: PermissionMode::Ask,
            plugin: "sample",
            operation: "read".into(),
            digest: "image".into(),
            generation: 1,
        }
    }

    #[test]
    fn private_storage_and_host_refresh_are_opt_in() {
        let tools = crate::local_agent_first_party_plugins::descriptors()
            .unwrap()
            .into_iter()
            .flat_map(|d| d.tools)
            .collect::<Vec<_>>();
        let storage = |name: &str| {
            tools
                .iter()
                .find(|t| t.canonical_name == name)
                .unwrap()
                .reader_storage
                .clone()
        };
        assert!(storage("pdf.read").is_none());
        assert!(Reader::from_contract(&McpServerContract::External, "read").is_none());
        let mut reader = Reader {
            storage: storage("arxiv.search").unwrap(),
            scope: scope(),
            resources: ReaderResources::default(),
        };
        let mut meta = json!({});
        assert!(reader.prepare(&mut json!({}), &mut meta).unwrap().is_none());
        assert_eq!(meta["achbit"].as_object().unwrap().len(), 1);
        let rate = meta["achbit"]["arxivRateDirectory"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(rate.ends_with("sample"));
        reader.storage = storage("arxiv.read").unwrap();
        let mut input = json!({"id":"v1","refresh":false});
        let first = reader.prepare(&mut input, &mut meta).unwrap().unwrap();
        assert_eq!(input, json!({"id":"v1"}));
        assert_eq!(meta["achbit"]["arxivPaperCache"], json!(first.dir.path()));
        assert_eq!(meta["achbit"]["arxivRateDirectory"], rate);
        let same = reader.prepare(&mut input, &mut meta).unwrap().unwrap();
        assert!(Arc::ptr_eq(&same.dir, &first.dir));
        input["refresh"] = json!(true);
        let fresh = reader.prepare(&mut input, &mut meta).unwrap().unwrap();
        assert_eq!(input, json!({"id":"v1"}));
        assert!(!Arc::ptr_eq(&fresh.dir, &first.dir));
        assert!(first.dir.path().is_dir());
        first.finish(false);
        same.finish(true);
        let next = reader.prepare(&mut input, &mut meta).unwrap().unwrap();
        assert!(Arc::ptr_eq(&next.dir, &fresh.dir));
        assert!(reader
            .prepare(&mut json!({"refresh":"true"}), &mut meta)
            .is_err());
    }

    #[test]
    fn authority_and_session_boundaries_do_not_resurrect_retired_files() {
        let store = ReaderResources::default();
        let now = Instant::now();
        let open = |key: &Scope| store.acquire(key, false, now).unwrap();
        let other = Scope {
            session: "b".into(),
            ..scope()
        };
        let parallel = open(&other);
        for changed in [
            Scope {
                network: PermissionMode::Deny,
                ..scope()
            },
            Scope {
                target: json!("ssh"),
                ..scope()
            },
            Scope {
                digest: "replacement".into(),
                ..scope()
            },
            Scope {
                generation: 2,
                ..scope()
            },
        ] {
            let initial = open(&scope());
            let current = open(&changed);
            assert!(!Arc::ptr_eq(&initial.dir, &current.dir));
            assert!(!Arc::ptr_eq(&initial.dir, &open(&scope()).dir));
        }
        let before = open(&scope());
        let path = before.dir.path().to_owned();
        store.remove_session(&scope().session);
        assert!(path.exists());
        assert!(!Arc::ptr_eq(&before.dir, &open(&scope()).dir));
        before.finish(true);
        assert!(!path.exists());
        assert!(Arc::ptr_eq(&parallel.dir, &open(&other).dir));
        let path = parallel.dir.path().to_owned();
        parallel.finish(true);
        store.clear();
        assert!(!path.exists());
    }

    #[test]
    fn expired_failed_and_over_budget_resources_are_not_reused() {
        let store = ReaderResources::default();
        let now = Instant::now();
        let first = store.acquire(&scope(), false, now).unwrap();
        let near = store.acquire(&scope(), false, now + LIFETIME / 2).unwrap();
        assert!(Arc::ptr_eq(&first.dir, &near.dir));
        let open = || store.acquire(&scope(), false, now + LIFETIME).unwrap();
        let expired = open();
        assert!(!Arc::ptr_eq(&expired.dir, &first.dir));
        let path = expired.dir.path().to_owned();
        expired.finish(false);
        assert!(!path.exists());
        for oversize in [false, true] {
            let item = open();
            let path = item.dir.path().to_owned();
            if oversize {
                std::fs::File::create(path.join("large"))
                    .unwrap()
                    .set_len(MAX_BYTES + 1)
                    .unwrap();
            } else {
                for n in 0..=MAX_FILES {
                    std::fs::write(path.join(n.to_string()), b"").unwrap();
                }
            }
            item.finish(true);
            assert!(!path.exists());
        }
        let held = open();
        for n in 0..MAX_DIRECTORIES {
            let key = Scope {
                session: format!("session:{n}"),
                ..scope()
            };
            store
                .acquire(&key, false, now + LIFETIME)
                .unwrap()
                .finish(true);
        }
        assert_eq!(store.entries.lock().unwrap().len(), MAX_DIRECTORIES);
        assert!(held.dir.path().is_dir());
        assert!(!Arc::ptr_eq(&held.dir, &open().dir));
    }

    #[tokio::test(start_paused = true)]
    async fn idle_host_expires_directories_without_another_read() {
        let store = ReaderResources::default();
        let item = store.acquire(&scope(), false, Instant::now()).unwrap();
        let path = item.dir.path().to_owned();
        item.finish(true);
        tokio::task::yield_now().await;
        assert!(path.exists());
        tokio::time::advance(LIFETIME + Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert!(!path.exists());
    }
}
