use super::*;
use std::os::unix::fs::PermissionsExt;

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct UnusedWorkspace;
impl WorkspaceResolverPort for UnusedWorkspace {
    fn resolve(&self, _: &str) -> Result<ResolvedWorkspace, LocalAgentKernelError> {
        panic!("catalog lifecycle test supplies explicit container targets")
    }
}

#[test]
fn temporary_containers_survive_catalog_retirement_until_run_release() {
    for fail_cleanup in [false, true] {
        let root = Fixture(
            std::env::temp_dir().join(
                random_id("container-catalog-test")
                    .unwrap()
                    .replace(':', "-"),
            ),
        );
        std::fs::create_dir_all(&root.0).unwrap();
        let docker = root.0.join("docker");
        std::fs::write(&docker, r#"#!/bin/sh
root=${0%/*}
printf '%s\n' "$*" >> "$root/commands"
if [ "$1" = --context ]; then shift 2; fi
case "$1" in
  context)
    if [ "$2" = show ]; then echo fixture; else
      echo '[{"Endpoints":{"docker":{"Host":"unix:///fixture.sock"}}}]'
    fi ;;
  create) : > "$root/alive"; echo fixture-container ;;
  start) test -f "$root/alive" ;;
  container)
    test -f "$root/alive" || exit 4
    echo '[{"Id":"fixture-container","Image":"fixture-image","Name":"/fixture","Mounts":[],"Config":{"User":""},"HostConfig":{"NetworkMode":"bridge","Privileged":false,"CapAdd":[],"Devices":[]}}]' ;;
  exec)
    test -f "$root/alive" || exit 4
    if [ "$7" = 'printf catalog-survived' ]; then printf catalog-survived; fi ;;
  ps) if [ -f "$root/alive" ]; then echo fixture-container; fi ;;
  rm)
    if [ -f "$root/fail-remove" ]; then echo fixture-remove-failed >&2; exit 9; fi
    /bin/rm -f "$root/alive" ;;
  *) exit 8 ;;
esac
"#).unwrap();
        std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
        let journal = LocalAgentJournal::open(Path::new(":memory:")).unwrap();
        let kernel =
            LocalAgentKernel::open(Path::new(":memory:"), journal, Arc::new(UnusedWorkspace))
                .unwrap();
        let session_id = "session:containers";
        let run_id = "run:containers";
        let prepare = |extension: &str| {
            let adapter = kernel
                .prepare_run_containers(session_id, run_id, root.0.to_str().unwrap())
                .unwrap();
            let mut product = crate::local_agent_product_tools::test_product_tools();
            let config = Arc::get_mut(&mut product).unwrap();
            config.container_instance = Some("plugin-instance:containers".into());
            config.container_runtime = Some(adapter);
            LocalAgentKernel::prepare_generation(
                extension,
                KernelExecutorConfig::default(),
                Arc::new(achbit_kernel_runtime::executors::EmptySecretProvider),
                McpRuntime::default(),
                LocalAgentPermissionPolicy::from_settings(&json!({})).unwrap(),
                &Default::default(),
                false,
                product,
            )
            .unwrap()
        };
        let first = prepare("extension:containers-first");
        assert!(kernel.lock_generations().unwrap().run_containers.is_empty());
        let first_catalog = Arc::clone(&first.generation.catalog);
        kernel
            .bind_run_catalog(
                PrepareToolCatalogRequest::new(session_id, run_id, "extension:containers-first"),
                first,
            )
            .unwrap();
        let adapter = first_catalog.container_runtime().unwrap();
        let other_run = kernel
            .prepare_run_containers(session_id, "run:other", root.0.to_str().unwrap())
            .unwrap();
        assert!(!Arc::ptr_eq(&adapter, &other_run));
        let context = |name: &str| KernelToolExecutionContext {
            output_directory: Some(root.0.join(name)),
            workspace_root: None,
            workspace_id: None,
            private_resolved_targets: vec![],
            workspace_write_targets: None,
            file_access: Default::default(),
            cancellation: Default::default(),
            progress: Default::default(),
        };
        let create = crate::container_tools::parse(json!({
            "action":"create", "image":"fixture-image",
        }))
        .unwrap();
        let create_target = adapter
            .prepare(&create, root.0.to_str().unwrap(), Some(&root.0))
            .unwrap();
        let created = adapter
            .invoke("create", &create, &create_target, &context("create"))
            .unwrap();
        assert_eq!(created.outcome, KernelToolExecutionOutcome::Completed);
        assert_eq!(created.output["containerId"], "fixture-container");

        // A plugin activation/registry refresh binds a new view before retiring the old one.
        let second = prepare("extension:containers-refreshed");
        let second_catalog = Arc::clone(&second.generation.catalog);
        kernel
            .bind_run_catalog(
                PrepareToolCatalogRequest::new(
                    session_id,
                    run_id,
                    "extension:containers-refreshed",
                ),
                second,
            )
            .unwrap();
        kernel
            .retire_tool_views(session_id, run_id, second_catalog.snapshot_ref())
            .unwrap();
        assert!(root.0.join("alive").exists());
        assert!(!std::fs::read_to_string(root.0.join("commands"))
            .unwrap()
            .contains(" rm "));
        let binding = second_catalog.binding_for_name("container").unwrap();
        let current = binding.container_adapter().unwrap();
        let exec = crate::container_tools::parse(json!({
            "action":"exec", "container":"fixture-container", "command":"printf catalog-survived",
        }))
        .unwrap();
        let exec_target = current
            .prepare(&exec, root.0.to_str().unwrap(), None)
            .unwrap();
        assert!(current.owns(&exec_target));
        let executed = current
            .invoke("exec", &exec, &exec_target, &context("exec"))
            .unwrap();
        assert_eq!(executed.outcome, KernelToolExecutionOutcome::Completed);
        assert_eq!(executed.output["stdout"], "catalog-survived");

        if fail_cleanup {
            std::fs::write(root.0.join("fail-remove"), "").unwrap();
            let error = kernel
                .release_catalog(ReleaseToolCatalogRequest::new(
                    session_id,
                    run_id,
                    first_catalog.snapshot_ref(),
                ))
                .unwrap_err();
            assert_eq!(error.code, "container_cleanup_failed");
            assert!(error.message.contains("fixture-remove-failed"));
            assert!(root.0.join("alive").exists());
            assert!(current.owns(&exec_target));
            assert_eq!(kernel.lock_generations().unwrap().run_containers.len(), 1);
            std::fs::remove_file(root.0.join("fail-remove")).unwrap();
        }
        let released = kernel
            .release_catalog(ReleaseToolCatalogRequest::new(
                session_id,
                run_id,
                first_catalog.snapshot_ref(),
            ))
            .unwrap();
        assert_eq!(released["released"], true);
        assert!(!root.0.join("alive").exists());
        assert!(!current.owns(&exec_target));
        assert!(kernel.lock_generations().unwrap().run_containers.is_empty());
        kernel
            .release_catalog(ReleaseToolCatalogRequest::new(
                session_id,
                run_id,
                second_catalog.snapshot_ref(),
            ))
            .unwrap();

        // Debug components have a control-owned catalog without a Session run.
        let mut standalone_product = crate::local_agent_product_tools::test_product_tools();
        Arc::get_mut(&mut standalone_product)
            .unwrap()
            .container_instance = Some("plugin-instance:standalone-containers".into());
        let standalone = ToolCatalogSnapshot::prepare(
            "extension:standalone-containers",
            KernelExecutorConfig {
                execution_path: Some(root.0.to_string_lossy().into_owned()),
                ..Default::default()
            },
            Arc::new(achbit_kernel_runtime::executors::EmptySecretProvider),
            McpRuntime::default(),
            false,
            standalone_product,
            &Default::default(),
        )
        .unwrap();
        let standalone_adapter = standalone.container_runtime().unwrap();
        let created = standalone_adapter
            .invoke(
                "standalone-create",
                &create,
                &create_target,
                &context("standalone-create"),
            )
            .unwrap();
        assert_eq!(created.outcome, KernelToolExecutionOutcome::Completed);
        assert!(root.0.join("alive").exists());
        standalone.dispose().unwrap();
        assert!(!root.0.join("alive").exists());
    }
}
