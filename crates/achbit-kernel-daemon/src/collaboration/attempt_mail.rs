use super::*;

/// Return a page in chronological order. A single large letter is always readable in full.
pub(super) fn read(
    db: &Connection,
    project: &str,
    scope: &str,
    member: &str,
    task: &str,
    attempt: &Value,
    before: i64,
) -> R<(Vec<Value>, Option<i64>)> {
    let native = attempt["registration"]["kind"] == "native" && source::has_journal(db)?;
    let native_mail = if native {
        include_str!("native_mail.sql")
    } else {
        "SELECT NULL,NULL WHERE 0"
    };
    let query = include_str!("attempt_mail.sql").replace("/* native-mail */", native_mail);
    let mut statement = db.prepare(&query)?;
    let mut rows = statement.query(params![
        project,
        scope,
        member,
        id(attempt, "id")?,
        before,
        opt(attempt, "sessionId"),
        opt(attempt, "runId"),
        task
    ])?;
    let mut page: Vec<Value> = Vec::new();
    let mut bytes = 0;
    let mut next = None;
    while let Some(row) = rows.next()? {
        let raw: String = row.get(0)?;
        if page.len() == 24 || (!page.is_empty() && bytes + raw.len() > 96 * 1024) {
            next = page.last().and_then(|v| v["sequence"].as_i64());
            break;
        }
        bytes += raw.len();
        page.push(serde_json::from_str(&raw)?);
    }
    page.reverse();
    Ok((page, next))
}
