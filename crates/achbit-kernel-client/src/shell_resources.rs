//! User-facing directory navigation; the Host resolves paths and checks the Session boundary.
use super::*;
use serde::Deserialize;
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellResourceEntry {
    pub name: String,
    pub kind: String,
    pub category: Option<String>,
    pub resource: ShellResourceAddress,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellResourceAddress {
    pub workspace_id: Option<String>,
    pub logical_path: String,
}
impl HttpKernelClient {
    /// This user picker is for the explicitly chosen local startup root, not a home-directory fallback.
    pub async fn shell_browse(
        &self,
        path: &str,
    ) -> KernelClientResult<achbit_kernel_abi::HostBrowseResult> {
        let v = self
            .http
            .get(self.url("/api/fs/browse"))
            .query(&[("path", path)])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        decode_api_data(v)
    }
    pub async fn shell_resource_roots(
        &self,
        sid: &str,
    ) -> KernelClientResult<Vec<ShellResourceEntry>> {
        let value = self
            .http
            .get(self.url(&format!("/api/conversation/sessions/{sid}/resources/roots")))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        decode_api_data(value)
    }
    pub async fn shell_resource_list(
        &self,
        sid: &str,
        workspace: &str,
        path: &str,
    ) -> KernelClientResult<Vec<ShellResourceEntry>> {
        let value = self
            .http
            .post(self.url(&format!("/api/conversation/sessions/{sid}/resources/list")))
            .json(&serde_json::json!({"workspaceId":workspace,"logicalPath":path}))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        decode_api_data(value)
    }
    pub async fn shell_workspace_root_path(
        &self,
        sid: &str,
        workspace: &str,
    ) -> KernelClientResult<String> {
        self.shell_path(sid, workspace, "", "directory").await
    }
    pub async fn shell_resource_path(
        &self,
        sid: &str,
        workspace: &str,
        path: &str,
    ) -> KernelClientResult<String> {
        self.shell_path(sid, workspace, path, "file").await
    }
    async fn shell_path(
        &self,
        sid: &str,
        workspace: &str,
        path: &str,
        expected: &str,
    ) -> KernelClientResult<String> {
        #[derive(Deserialize)]
        struct Resolved {
            kind: String,
            path: String,
        }
        let value = self
            .http
            .post(self.url(&format!("/api/conversation/sessions/{sid}/resources/read")))
            .json(&serde_json::json!({"workspaceId":workspace,"logicalPath":path,"format":"path"}))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let item: Resolved = decode_api_data(value)?;
        if item.kind != expected {
            return Err(KernelClientError::Api(
                "conversation_resource_not_file".into(),
            ));
        }
        Ok(item.path)
    }
}
