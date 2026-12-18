//! User-scoped reads of existing projections and source receipts. No bootstrap,
//! catch-up, registration mutation, or write reservation during a read.
use super::*;
use rusqlite::OpenFlags;

#[derive(Clone, Copy)]
pub(super) enum Query {
    BusPage,
    BusDetail,
    Routes,
    Resolve,
    MemberRequests,
    MemberHistory,
}

impl Query {
    pub(super) fn user(action: &str, internal: bool) -> Option<Self> {
        if internal {
            return None;
        }
        match action {
            "bus.query" => Some(Self::BusPage),
            "bus.detail" => Some(Self::BusDetail),
            "bus.routes.audit" => Some(Self::Routes),
            "team.resolve" => Some(Self::Resolve),
            "member.history" => Some(Self::MemberHistory),
            "attempt.requests.list" | "attempt.request.read" => Some(Self::MemberRequests),
            _ => None,
        }
    }

    pub(super) fn read(self, db: &Connection, command: &Value) -> R<Value> {
        let project = id(command, "projectId")?;
        project_exists(db, project)?;
        if let Self::MemberRequests = self {
            // Resolves the owning conversation, task and member before loading its run.
            return member_requests::read(db, project, command);
        }
        if let Self::MemberHistory = self {
            return work::member_history(db, project, command);
        }
        let scope = id(command, "scopeSessionId")?;
        verify_session(db, project, scope)?;
        match self {
            Self::BusPage => bus_reader::query(db, project, scope, command),
            Self::BusDetail => bus_reader::detail(db, project, scope, command),
            Self::Routes => routing::audit(db, project, scope, command),
            Self::Resolve => direct::resolve(db, project, command),
            Self::MemberHistory | Self::MemberRequests => unreachable!(),
        }
    }

    pub(super) fn snapshot(self, catalog: &FsPath, journal: &FsPath, command: &Value) -> R<Value> {
        let mut db = Connection::open_with_flags(
            catalog,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        )?;
        db.busy_timeout(Duration::from_secs(5))?;
        if matches!(self, Self::MemberRequests) {
            attach_journal(&db, journal)?;
        }
        let tx = db.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let result = scope_domain::command(&tx, command, false, |cmd| self.read(&tx, cmd))?;
        tx.commit()?;
        Ok(result)
    }
}
