//! Only the on-disk messages field can be a delta. Every delta points
//! directly to one immutable full event in this session, never to a chain.
use super::*;
use serde::Deserialize;
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::ops::Range;

mod cache;
pub(super) use cache::SnapshotCache;

const WINDOW: i64 = 512;
type Result<T> = std::result::Result<T, LocalAgentStoreError>;

#[derive(Deserialize)]
struct Receipt<'a> {
    purpose: &'a str,
    #[serde(borrow)]
    messages: &'a RawValue,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Prefix<'a> {
    base_v1: i64,
    take: usize,
    digest: &'a str,
    #[serde(borrow)]
    suffix: &'a RawValue,
}

fn corrupt() -> LocalAgentStoreError {
    LocalAgentStoreError::new(
        "session_event_corrupt",
        "Missing or invalid context message snapshot.",
    )
}

fn replace(raw: &str, field: &RawValue, value: &str) -> String {
    let start = field.get().as_ptr() as usize - raw.as_ptr() as usize;
    let mut result = String::with_capacity(raw.len() - field.get().len() + value.len());
    result.push_str(&raw[..start]);
    result.push_str(value);
    result.push_str(&raw[start + field.get().len()..]);
    result
}

struct Snapshot {
    sequence: i64,
    raw: String,
    elements: Vec<Range<usize>>,
    digest: String,
}

impl Snapshot {
    fn load(sequence: i64, raw: String, purpose: &str) -> Result<Self> {
        let elements = reading_facts::message_ranges(&raw, Some(purpose)).ok_or_else(corrupt)?;
        let digest = format!("{:x}", Sha256::digest(raw.as_bytes()));
        Ok(Self {
            sequence,
            raw,
            elements,
            digest,
        })
    }

    fn expand(
        &self,
        raw: &str,
        receipt: &Receipt<'_>,
        prefix: &Prefix<'_>,
        materialize: bool,
    ) -> Result<Option<String>> {
        if self.sequence != prefix.base_v1
            || self.digest != prefix.digest
            || prefix.take == 0
            || prefix.take > self.elements.len()
        {
            return Err(corrupt());
        }
        let suffix = prefix
            .suffix
            .get()
            .strip_prefix('[')
            .and_then(|v| v.strip_suffix(']'))
            .ok_or_else(corrupt)?;
        let has_suffix = !suffix.trim().is_empty();
        if has_suffix {
            // The anchor digest covers the base, not how many of its messages were retained.
            #[derive(Deserialize)]
            struct FirstMessage {
                #[serde(rename = "messageIndex")]
                index: usize,
            }
            let first = FirstMessage::deserialize(&mut serde_json::Deserializer::from_str(suffix))
                .map_err(|_| corrupt())?;
            if first.index != prefix.take {
                return Err(corrupt());
            }
        }
        if !materialize {
            return Ok(None);
        }
        let head = &self.raw[self.elements[0].start..self.elements[prefix.take - 1].end];
        let field = receipt.messages.get();
        let start = field.as_ptr() as usize - raw.as_ptr() as usize;
        // RawValue owns a boxed str. Allocate the final size without the descriptor.
        let suffix_len = if has_suffix { 1 + suffix.len() } else { 0 };
        let mut out = String::with_capacity(raw.len() - field.len() + 2 + head.len() + suffix_len);
        out.push_str(&raw[..start]);
        out.push('[');
        out.push_str(head);
        if has_suffix {
            out.push(',');
            out.push_str(suffix);
        }
        out.push(']');
        out.push_str(&raw[start + field.len()..]);
        Ok(Some(out))
    }
}

pub(super) fn encode(
    db: &Connection,
    snapshots: &SnapshotCache,
    session: &str,
    sequence: i64,
    raw: String,
) -> Result<String> {
    if raw.len() < 1024 {
        return Ok(raw);
    }
    let receipt: Receipt = serde_json::from_str(&raw).map_err(|_| corrupt())?;
    // Bound the backwards scan even when a purpose occurs only once. Promote
    // a new full row on large edits, compaction, or expiry of the anchor.
    let base: Option<i64> = db
        .query_row(
            "SELECT coalesce(json_extract(payload_json,'$.messages.baseV1'),sequence)
         FROM session_events WHERE session_id=?1 AND sequence>=?2 AND event_type='context.composed'
         AND json_extract(payload_json,'$.purpose')=?3 ORDER BY sequence DESC LIMIT 1",
            params![session, sequence - WINDOW, receipt.purpose],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql_error("session_context_snapshot_read_failed"))?;
    let Some(base) = base.filter(|s| *s >= sequence - WINDOW) else {
        return Ok(raw);
    };
    let Some(snapshot) = snapshots.lookup(db, session, base, receipt.purpose)? else {
        return Ok(raw);
    };
    let Some(first) = snapshot.elements.first() else {
        return Ok(raw);
    };
    let body = receipt.messages.get();
    let list = body
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .ok_or_else(corrupt)?;
    let whole = &snapshot.raw[first.start..snapshot.elements.last().unwrap().end];
    // Most tool turns append messages without changing any previous element.
    // A byte prefix is eligible only at an actual array boundary.
    let (take, tail) = if let Some(suffix) = list
        .strip_prefix(whole)
        .filter(|s| s.is_empty() || s.starts_with(','))
    {
        (
            snapshot.elements.len(),
            suffix.strip_prefix(',').unwrap_or(suffix),
        )
    } else {
        let messages = serde_json::from_str(body).map_err(|_| corrupt())?;
        let elements = reading_facts::element_offsets(&raw, messages);
        let count =
            reading_facts::common_prefix(&snapshot.raw, &snapshot.elements, &raw, &elements);
        let tail = elements
            .get(count)
            .map_or("", |r| &raw[r.start..elements.last().unwrap().end]);
        (count, tail)
    };
    let reused = list.len() - tail.len();
    if take == 0 || reused < 768 || reused < tail.len() {
        return Ok(raw);
    }
    let prefix = format!(
        r#"{{"baseV1":{base},"take":{take},"digest":"{}","suffix":[{tail}]}}"#,
        snapshot.digest
    );
    Ok(replace(&raw, receipt.messages, &prefix))
}

fn delta(raw: &str, sequence: i64) -> Result<Option<(Receipt<'_>, Prefix<'_>)>> {
    if !raw.contains(r#""baseV1""#) && !raw.contains(r#""messages":{"#) {
        return Ok(None);
    }
    let receipt: Receipt = serde_json::from_str(raw).map_err(|_| corrupt())?;
    if receipt.messages.get().starts_with('[') {
        return Ok(None);
    }
    let prefix: Prefix = serde_json::from_str(receipt.messages.get()).map_err(|_| corrupt())?;
    if prefix.base_v1 <= 0 || prefix.base_v1 >= sequence || sequence - prefix.base_v1 > WINDOW {
        return Err(corrupt());
    }
    Ok(Some((receipt, prefix)))
}

// Scoped to a single ordered journal read. Interleaved review and agent
// requests each retain just their current snapshot, even across page starts.
pub(super) struct Reader<'a> {
    cache: &'a SnapshotCache,
    current: std::collections::HashMap<String, Arc<Snapshot>>,
}

impl<'a> Reader<'a> {
    pub(super) fn new(cache: &'a SnapshotCache) -> Self {
        Self {
            cache,
            current: Default::default(),
        }
    }

    pub(super) fn restore(
        &mut self,
        db: &Connection,
        session: &str,
        sequence: i64,
        raw: &str,
        materialize: bool,
    ) -> Result<Option<String>> {
        let Some((receipt, prefix)) = delta(raw, sequence)? else {
            return Ok(None);
        };
        if self
            .current
            .get(receipt.purpose)
            .is_none_or(|s| s.sequence != prefix.base_v1)
        {
            let base = self
                .cache
                .lookup(db, session, prefix.base_v1, receipt.purpose)?
                .ok_or_else(corrupt)?;
            self.current.insert(receipt.purpose.into(), base);
        }
        self.current[receipt.purpose].expand(raw, &receipt, &prefix, materialize)
    }
}

// SQL consumers supply the snapshot through a session-scoped primary key lookup
// on the same connection and read transaction, including ATTACHed journals.
pub(crate) fn register(db: &Connection) -> rusqlite::Result<()> {
    use rusqlite::functions::FunctionFlags;
    db.create_scalar_function(
        "achbit_context",
        3,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_DIRECTONLY,
        |ctx| {
            let raw: String = ctx.get(0)?;
            let seq: i64 = ctx.get(1)?;
            let base: Option<String> = ctx.get(2)?;
            let expand = || -> Result<String> {
                let Some((receipt, prefix)) = delta(&raw, seq)? else {
                    return Ok(raw);
                };
                let snapshot =
                    Snapshot::load(prefix.base_v1, base.ok_or_else(corrupt)?, receipt.purpose)?;
                snapshot
                    .expand(&raw, &receipt, &prefix, true)?
                    .ok_or_else(corrupt)
            };
            expand().map_err(|e| {
                rusqlite::Error::UserFunctionError(std::io::Error::other(e.message).into())
            })
        },
    )
}
