//! Built-in collaboration extensions run in the caller's transaction. They may
//! prepare evidence and schedule work, but never launch a provider or an executor.
use super::*;

type Prepare = fn(&Connection, &str, &Value, &Value) -> R<String>;
type Dispatch = fn(&Connection, &str, Value, Option<&Value>, &Value) -> R<Value>;
type Attachment = fn(&Connection, &str, &str, &str, &str, &Value) -> R<Option<Value>>;

pub(super) struct Workflow {
    pub(super) key: &'static str,
    pub(super) selected: fn(Option<&Value>, &Value) -> bool,
    pub(super) dispatch: Dispatch,
    pub(super) prepare: Prepare,
    pub(super) independent: fn(&Value) -> bool,
    pub(super) attachment: Attachment,
    pub(super) settle: fn(&Connection, &str, &Value, &str) -> R<bool>,
    pub(super) report: fn(&Connection, &str, &Value, &Value) -> R<Option<Value>>,
}

const INSTALLED: &[Workflow] = &[classic::WORKFLOW];

// Only a new assignment uses current configuration. Subsequent work, including
// retries, must use the workflow frozen on the originating task.
pub(super) fn dispatch(
    db: &Connection,
    p: &str,
    task: Value,
    sender: Option<&Value>,
    input: &Value,
) -> R<Value> {
    let mut selected = INSTALLED.iter().filter(|w| (w.selected)(sender, input));
    let Some(workflow) = selected.next() else {
        return Ok(task);
    };
    if selected.next().is_some() {
        return fail("Ambiguous collaboration workflow");
    }
    (workflow.dispatch)(db, p, task, sender, input)
}

fn owner(task: &Value) -> Option<&'static Workflow> {
    INSTALLED.iter().find(|w| task[w.key].is_object())
}

pub(super) fn assignment(db: &Connection, p: &str, task: &Value, attempt: &Value) -> R<String> {
    match owner(task) {
        Some(w) => (w.prepare)(db, p, task, attempt),
        None => work::assignment(task, attempt),
    }
}

pub(super) fn independent(task: &Value) -> bool {
    owner(task).is_some_and(|w| (w.independent)(task))
}

pub(super) fn advance(db: &Connection, p: &str, task: &Value, outcome: &str) -> R<bool> {
    match owner(task) {
        Some(w) => (w.settle)(db, p, task, outcome),
        None => Ok(false),
    }
}

pub(super) fn report(db: &Connection, p: &str, task: &Value, attempt: &Value) -> R<Option<Value>> {
    match owner(task) {
        Some(w) => (w.report)(db, p, task, attempt),
        None => Ok(None),
    }
}

pub(super) fn attach_material(
    db: &Connection,
    p: &str,
    task: &str,
    attempt: &str,
    recipient: &str,
    payload: &Value,
) -> R<Option<Value>> {
    for w in INSTALLED {
        if let Some(receipt) = (w.attachment)(db, p, task, attempt, recipient, payload)? {
            return Ok(Some(receipt));
        }
    }
    Ok(None)
}
