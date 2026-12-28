//! Host authority for document writes and authenticated GitHub requests.
pub mod documents;
#[path = "../../../plugins/native-support/github_account.rs"]
pub mod github_account;
#[cfg(feature = "github-host")]
#[path = "../../../plugins/native-support/github_plan.rs"]
mod github_plan;
#[cfg(feature = "github-host")]
#[path = "../../../plugins/native-support/github_request/mod.rs"]
pub mod github_request;
#[cfg(feature = "github-host")]
#[path = "../../../plugins/native-support/parameters.rs"]
mod parameters;
#[cfg(feature = "github-host")]
use parameters::*;
#[path = "../../../plugins/native-support/errors.rs"]
mod protocol;
pub use protocol::ToolError;
use protocol::ToolResult;
