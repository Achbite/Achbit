use super::*;
const PDF_READER_URI: &str = "plugin://pdf@first-party";

#[test]
fn capability_search_reads_cli_tools_and_mcp_descriptions_without_starting_programs() {
    struct Directory(PathBuf);
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let directory = Directory(std::env::temp_dir().join(format!(
        "achbit-discovery-{}-{}",
        std::process::id(),
        crate::now_millis()
    )));
    fs::create_dir(&directory.0).unwrap();
    let marker = directory.0.join("started");
    let entry = directory.0.join("main.py");
    fs::write(
        &entry,
        format!("from pathlib import Path\nPath({:?}).touch()\n", marker),
    )
    .unwrap();
    fs::write(
        directory.0.join("achbit-tool.json"),
        serde_json::to_vec(&json!({
            "id":"warehouse", "name":"Warehouse bridge", "description":"Work with stock records.",
            "command":"python3", "entry":"main.py", "tools":[{
                "name":"list_inventory", "description":"Read warehouse stock counts.",
                "inputSchema":{"type":"object"}
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    let settings = json!({
        "plugins.sources":serde_json::to_string(&json!([{
            "id":"warehouse", "path":directory.0
        }])).unwrap(),
        "mcp.servers":serde_json::to_string(&json!([{
            "id":"lab", "name":"Lab bridge", "description":"Inspect thermometers and read ambient temperature.",
            "command":"python3", "args":entry
        }])).unwrap()
    });
    for (query, uri) in [
        ("LIST_INVENTORY", "plugin://warehouse@cli"),
        ("warehouse.list_inventory", "plugin://warehouse@cli"),
        ("stock counts", "plugin://warehouse@cli"),
        ("ambient temperature", "plugin://lab@mcp"),
    ] {
        let found = search_plugins(&settings, &[], query, 20, 0, false).unwrap();
        assert_eq!(found["total"], 1, "{query}");
        assert_eq!(found["plugins"][0]["uri"], uri);
        assert_eq!(found["plugins"][0].as_object().unwrap().len(), 3);
        assert!(found["plugins"][0]["displayName"].is_string());
        assert!(found["plugins"][0]["shortDescription"].is_string());
    }
    let missing = search_plugins(&settings, &[], "stock ambient", 20, 0, false).unwrap();
    assert_eq!(
        missing["total"], 0,
        "all keywords must match the same plugin"
    );
    assert_eq!(missing["plugins"], json!([]));
    assert!(missing["nextOffset"].is_null());
    let near = search_plugins(&settings, &[], "warehouse stock forecast", 1, 0, false).unwrap();
    assert_eq!(near["total"], 0);
    assert_eq!(near["plugins"], json!([]));
    assert_eq!(near["related"]["uri"], "plugin://warehouse@cli");
    assert_eq!(near["related"].as_object().unwrap().len(), 3);
    assert!(near.get("details").is_none());
    for query in [
        "warehouse stock",
        "warehouse stock stock missing",
        "warehouse forecast missing",
        "warehouse stock native:other",
        "warehouse stock plugin://missing@cli",
        "warehouse stock forecast sales",
    ] {
        let result = search_plugins(&settings, &[], query, 1, 0, false).unwrap();
        assert!(result.get("related").is_none(), "{query}");
    }
    let query = "warehouse stock forecast";
    let other_page = search_plugins(&settings, &[], query, 1, 1, false).unwrap();
    assert!(other_page.get("related").is_none());
    let mut disabled = settings.clone();
    disabled["plugins.sources"] = json!(json!([{
        "id":"warehouse", "path":directory.0, "enabled":false
    }])
    .to_string());
    let exact = search_plugins(&disabled, &[], "warehouse stock", 1, 0, false).unwrap();
    assert_eq!(exact["total"], 0);
    let hidden = search_plugins(&disabled, &[], query, 1, 0, false).unwrap();
    assert!(hidden.get("related").is_none());
    let mut tied = settings.clone();
    tied["mcp.servers"] = json!(json!([{
        "id":"logistics", "name":"Other", "description":"Warehouse forecast.",
        "command":"python3", "args":entry
    }])
    .to_string());
    let ambiguous = search_plugins(&tied, &[], query, 1, 0, false).unwrap();
    assert!(ambiguous.get("related").is_none());
    assert!(
        !marker.exists(),
        "discovery must not execute a plugin entrypoint"
    );
}

#[test]
fn catalog_browsing_can_continue_until_all_results_are_read() {
    let settings = json!({});
    let all = search_plugins(&settings, &[], "", usize::MAX, 0, false).unwrap();
    let expected = all["plugins"].as_array().unwrap();
    assert!(expected.len() > 2);
    let mut seen = Vec::new();
    let mut offset = 0;
    loop {
        let page = search_plugins(&settings, &[], "", 2, offset, false).unwrap();
        assert_eq!(page["total"], all["total"]);
        let plugins = page["plugins"].as_array().unwrap();
        assert!(!plugins.is_empty());
        seen.extend(plugins.iter().cloned());
        let Some(next) = page["nextOffset"].as_u64() else {
            break;
        };
        assert_eq!(next as usize, offset + plugins.len());
        offset = next as usize;
    }
    assert_eq!(&seen, expected);
    let exhausted = search_plugins(&settings, &[], "", 2, expected.len(), false).unwrap();
    assert_eq!(exhausted["plugins"], json!([]));
    assert!(exhausted["nextOffset"].is_null());
}

#[test]
fn diagnostics_is_a_user_selected_component_outside_agent_discovery() {
    let settings = json!({});
    let catalog = plugin_catalog_projection(&settings).unwrap();
    assert!(catalog["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["uri"] == SESSION_DIAGNOSTICS_URI && p["available"] == true));
    let browse = search_plugins(&settings, &[], "", usize::MAX, 0, false).unwrap();
    assert!(!browse["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["uri"] == SESSION_DIAGNOSTICS_URI));
    let mut selections = vec![PluginSelectionInput {
        selection_id: "user:selection".into(),
        previous_mcp_registration: None,
        uri: SESSION_DIAGNOSTICS_URI.into(),
        label: "Diagnostics".into(),
    }];
    assert!(
        resolve_plugin_selection(&settings, &[], &mut selections, false, &[])
            .unwrap()
            .diagnostics_instance()
            .is_some()
    );
}

#[test]
fn scoped_lookup_matches_operations_and_ranks_exact_ids_before_paging() {
    let documents = "plugin://documents@builtin";
    for query in [
        "documents markdown render",
        "document.render",
        "document_render",
        "渲染 Markdown",
        "Markdown render",
        documents,
    ] {
        let page = search_plugins(&json!({}), &[], query, 1, 0, false).unwrap();
        assert_eq!(page["plugins"][0]["uri"], documents, "{query}");
        assert_eq!(page["plugins"][0].as_object().unwrap().len(), 3);
    }
    // Supply a deterministic exact-id match even without packaged sidecars.
    let settings = json!({"mcp.servers":json!([{
        "id":"render", "name":"Demo renderer", "description":"Show an example.",
        "command":"python3", "args":"example.py"
    }]).to_string()});
    let exact = search_plugins(&settings, &[], "render", 1, 0, false).unwrap();
    assert_eq!(exact["plugins"][0]["uri"], "plugin://render@mcp");
    let more = search_plugins(&settings, &[], "render", 1, 1, false).unwrap();
    assert_eq!(more["plugins"][0]["uri"], documents);
    let disabled = json!({"plugins.disabled":json!([documents]).to_string()});
    for query in ["document.render", "documents markdown render", documents] {
        assert_eq!(
            search_plugins(&disabled, &[], query, 20, 0, false).unwrap()["total"],
            0
        );
    }
}

#[test]
fn document_generation_search_requires_declared_terms_before_offering_setup() {
    let uri = NativePlugin::Documents.uri();
    let disabled = json!({"plugins.disabled":json!([uri]).to_string()});
    for query in [
        "document generation create markdown file",
        "documents markdown create file",
        "Markdown document create write",
        "文档生成 Markdown 创建文件",
        "HTML document generation",
    ] {
        let found = search_plugins(&json!({}), &[], query, 20, 0, false).unwrap();
        assert_eq!(found["plugins"][0]["uri"], uri, "{query}");
        assert!(found.get("details").is_none());

        let hidden = search_plugins(&disabled, &[], query, 20, 0, false).unwrap();
        assert_eq!(hidden["total"], 0);
        assert_eq!(hidden["details"]["setup"]["uri"], uri, "{query}");
        assert_eq!(hidden["details"]["setup"]["action"], "enable");
        for (offset, child) in [(0, true), (1, false)] {
            let page = search_plugins(&disabled, &[], query, 20, offset, child).unwrap();
            assert!(page.get("details").is_none(), "{query}");
        }
    }
    for query in [
        "document file",
        "create markdown file",
        "document generation audio",
        "document generation read pdf",
        "document generation generation",
        "文档生成 Markdown 删除文件",
    ] {
        let page = search_plugins(&disabled, &[], query, 20, 0, false).unwrap();
        assert!(page.get("details").is_none(), "{query}");
    }
}

#[test]
fn document_search_aliases_do_not_grant_setup_or_match_pdf_file_lookup() {
    let uri = NativePlugin::Documents.uri();
    let query = "document generation Markdown create document";
    let found = search_plugins(&json!({}), &[], query, 20, 0, false).unwrap();
    assert_eq!(found["plugins"][0]["uri"], uri);
    let disabled = json!({"plugins.disabled":json!([uri]).to_string()});
    let hidden = search_plugins(&disabled, &[], query, 20, 0, false).unwrap();
    assert_eq!(hidden["total"], 0);
    assert!(hidden.get("details").is_none());

    let files = search_plugins(&json!({}), &[], "pdf file", 20, 0, false).unwrap();
    assert!(!files["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .any(|plugin| plugin["uri"] == uri));
}

#[test]
fn computer_discovery_describes_when_to_select_it_and_retains_capability_keywords() {
    let found = search_plugins(
        &json!({}),
        &[],
        "browser desktop accessibility screenshot",
        20,
        0,
        false,
    )
    .unwrap();
    let item = found["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["uri"] == "plugin://computer-use@builtin")
        .unwrap();
    assert!(item["shortDescription"]
        .as_str()
        .unwrap()
        .contains("UI interaction and visual checks"));
}

#[test]
fn computer_plugin_has_selected_identity_and_honors_disabled_setting() {
    let catalog = plugin_catalog_projection(&json!({})).unwrap();
    for uri in [
        "plugin://computer-use@builtin",
        "plugin://containers@builtin",
        "plugin://documents@builtin",
    ] {
        let item = catalog["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .find(|plugin| plugin["uri"] == uri)
            .unwrap();
        assert_eq!(item["contributionKind"], "host", "{uri}");
        assert_eq!(item["source"], "builtin", "{uri}");
    }
    let mut selections = vec![PluginSelectionInput {
        selection_id: "selection:computer".into(),
        previous_mcp_registration: None,
        uri: "plugin://computer-use@builtin".into(),
        label: "Computer Use".into(),
    }];
    let selected = resolve_plugin_selection(&json!({}), &[], &mut selections, false, &[]).unwrap();
    assert!(selected.computer_use_instance().is_some());
    assert!(selected
        .mcp_sources
        .iter()
        .all(|source| source.descriptor.uri != "plugin://computer-use@builtin"));
    assert!(resolve_plugin_selection(
        &json!({"plugins.disabled":"[\"plugin://computer-use@builtin\"]"}),
        &[],
        &mut selections,
        false,
        &[]
    )
    .is_err());
    let disabled = json!({"plugins.disabled":"[\"plugin://computer-use@builtin\"]"});
    let found = search_plugins(
        &disabled,
        &[],
        "plugin://computer-use@builtin",
        20,
        0,
        false,
    )
    .unwrap();
    assert_eq!(found["total"], 0);
    assert_eq!(found["plugins"], json!([]));
    assert!(found["nextOffset"].is_null());
    let catalog = plugin_catalog_projection(&disabled).unwrap();
    let item = catalog["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|plugin| plugin["uri"] == "plugin://computer-use@builtin")
        .unwrap();
    assert_eq!(item["enabled"], false);
    assert!(
        resolve_plugin_selection(&json!({}), &[], &mut vec![], false, &[])
            .unwrap()
            .computer_use_instance()
            .is_none()
    );
}

#[test]
fn live_registration_refresh_keeps_provider_environment_and_permission_defaults_frozen() {
    let mut frozen = json!({"plugins.sources":"[]", "agent.systemPrompt":"original", "agent.permissions.shell":"ask", "mcp.servers":"[]"});
    let current = json!({"plugins.sources":"[{\"id\":\"new\"}]", "agent.systemPrompt":"changed", "agent.permissions.shell":"allow", "skills.mounts":"[]"});
    let original = frozen.clone();
    refresh_registration_settings(&mut frozen, &current);
    assert_eq!(frozen["plugins.sources"], current["plugins.sources"]);
    assert_eq!(frozen["agent.systemPrompt"], original["agent.systemPrompt"]);
    assert_eq!(
        frozen["agent.permissions.shell"],
        original["agent.permissions.shell"]
    );
    assert!(frozen.get("mcp.servers").is_none());
    assert!(!same_registration_settings(&original, &frozen));
    assert!(same_registration_settings(&frozen, &current));
}

#[test]
fn inherited_plugins_use_current_registration_and_keep_explicit_selection_errors() {
    let selection = |id: &str, uri: &str| PluginSelectionInput {
        selection_id: id.into(),
        previous_mcp_registration: None,
        uri: uri.into(),
        label: uri.into(),
    };
    let computer = "plugin://computer-use@builtin";
    let documents = "plugin://documents@builtin";
    let containers = "plugin://containers@builtin";
    let inherited = vec![
        selection("old:computer", computer),
        selection("old:documents", documents),
        selection("old:removed", "plugin://removed@local"),
    ];
    let settings = json!({"plugins.disabled": format!("[\"{documents}\"]")});
    let mut explicit = vec![
        selection("new:computer", computer),
        selection("new:containers", containers),
    ];
    let selected =
        resolve_plugin_selection(&settings, &[], &mut explicit, false, &inherited).unwrap();
    assert_eq!(explicit.len(), 2);
    assert_eq!(explicit[0].selection_id, "new:computer");
    assert_eq!(
        selected
            .plugins
            .iter()
            .map(|plugin| plugin.public.uri.as_str())
            .collect::<Vec<_>>(),
        vec![computer, containers]
    );
    let next = resolve_plugin_selection(&settings, &[], &mut vec![], false, &inherited).unwrap();
    assert_eq!(next.plugins.len(), 1);
    assert_ne!(
        selected.computer_use_instance(),
        next.computer_use_instance(),
        "inheriting activation must prepare a new plugin instance"
    );
    assert!(resolve_plugin_selection(
        &settings,
        &[],
        &mut vec![selection("new:disabled", documents)],
        false,
        &inherited
    )
    .unwrap_err()
    .starts_with("plugin_selection_disabled:"));
    assert!(resolve_plugin_selection(
        &settings,
        &[],
        &mut vec![selection("new:missing", "plugin://removed@local")],
        false,
        &inherited
    )
    .unwrap_err()
    .starts_with("plugin_selection_unavailable:"));
}

#[test]
fn empty_selection_does_not_load_the_plugin_catalog() {
    let selected = resolve_plugin_selection(
        &json!({"skills.mounts":"not JSON", "mcp.servers":"not JSON"}),
        &[],
        &mut vec![],
        false,
        &[],
    )
    .unwrap();
    assert!(selected.plugins.is_empty());
    assert!(selected.mcp_plugin_instances.is_empty());
    assert!(selected.extension_tool_prompt_providers().is_empty());
}

#[test]
fn bundled_skill_catalog_uses_published_files_and_respects_individual_switches() {
    let root = Path::new("../../skills");
    let disabled = "plugin://achbit-backend-design@builtin";
    let entries = bundled_skill_entries(&[disabled.to_owned()]).unwrap();
    assert_eq!(entries.len(), 4);
    for entry in entries {
        let PluginCatalogEntry::Skill(mut locator) = entry else {
            panic!("expected Skill")
        };
        let uri = locator.public.uri.clone();
        assert_eq!(locator.public.enabled, uri != disabled);
        assert_eq!(locator.public.management.as_ref().unwrap()["id"], uri);
        locator.path = root.join(&locator.id).join("SKILL.md");
        let loaded = skill_plugin(&locator).unwrap();
        assert_eq!(loaded.public.display_name, locator.public.display_name);
        assert_eq!(loaded.file_entry(), Some(locator.path.as_path()));
        match locator.id.as_str() {
            "achbit-frontend-design" => {
                assert!(loaded.capability_summary.contains("tooltip toast"))
            }
            "achbit-backend-design" => {
                assert!(loaded.capability_summary.contains("singleflight"))
            }
            "achbit-code-simplification" => assert!(loaded.capability_summary.contains("冗余")),
            "achbit-skill-creator" => assert!(locator
                .path
                .parent()
                .unwrap()
                .join("references/templates.md")
                .is_file()),
            other => panic!("unexpected {other}"),
        }
    }
}

#[test]
fn unavailable_plugins_preserve_their_errors_without_blocking_selected_skills() {
    struct TestDirectory(PathBuf);
    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let root = std::env::temp_dir().join(format!(
        "achbit-plugin-test-{}-{}",
        std::process::id(),
        crate::now_millis()
    ));
    fs::create_dir(&root).unwrap();
    let directory = TestDirectory(root);
    fs::create_dir(directory.0.join("good")).unwrap();
    fs::create_dir(directory.0.join("metadata")).unwrap();
    fs::create_dir(directory.0.join("bad")).unwrap();
    fs::write(
        directory.0.join("metadata/SKILL.md"),
        "---\nname: metadata-skill\ndescription: Use the declared capability.\n---\n# A different heading\nRead the full guidance unchanged.",
    )
    .unwrap();
    fs::write(
        directory.0.join("good/SKILL.md"),
        "# Good Skill\nRead the selected fixture-only document.",
    )
    .unwrap();
    let unreadable = directory.0.join("bad/SKILL.md");
    fs::write(&unreadable, [0xff]).unwrap();
    let original_error = fs::read_to_string(&unreadable).unwrap_err().to_string();
    let settings = json!({
        "skills.mounts": serde_json::to_string(&json!([
            {"id":"fixtures", "path":directory.0, "enabled":true},
            {"id":"missing", "path":directory.0.join("missing"), "enabled":true},
            {"id":"disabled", "path":directory.0.join("disabled"), "enabled":false}
        ])).unwrap(),
        "mcp.servers": serde_json::to_string(&json!([
            {"id":"broken", "name":"Broken MCP", "command":"", "enabled":true}
        ])).unwrap(),
    });
    let catalog = plugin_catalog_projection(&settings).unwrap();
    let plugins = catalog["plugins"].as_array().unwrap();
    let good = plugins
        .iter()
        .find(|plugin| plugin["displayName"] == "good")
        .unwrap();
    assert_eq!(good["available"], true);
    let found = search_plugins(&settings, &[], "good", 10, 0, false).unwrap();
    let by_body = search_plugins(
        &settings,
        &[],
        "selected fixture-only document",
        10,
        0,
        false,
    )
    .unwrap();
    assert_eq!(by_body["total"], 0, "{by_body}");
    assert_eq!(found["total"], 1, "{found}");
    for key in ["uri", "displayName", "shortDescription"] {
        assert_eq!(found["plugins"][0][key], good[key]);
    }
    assert_eq!(found["plugins"][0].as_object().unwrap().len(), 3);
    let selection = |plugin: &Value| PluginSelectionInput {
        selection_id: "selection:test".into(),
        previous_mcp_registration: None,
        uri: plugin["uri"].as_str().unwrap().into(),
        label: plugin["displayName"].as_str().unwrap().into(),
    };
    for (directory_name, expected_name, expected_description, catalog_name, catalog_description) in [
        (
            "good",
            "Good Skill",
            "Read the selected fixture-only document.",
            "good",
            "Provides task methods and reference material.",
        ),
        (
            "metadata",
            "metadata-skill",
            "Use the declared capability.",
            "metadata-skill",
            "Use the declared capability.",
        ),
    ] {
        let path = directory.0.join(directory_name).join("SKILL.md");
        let inspected =
            achbit_host_connection::plugin_artifact::inspect_plugin(path.to_str().unwrap())
                .unwrap();
        assert_eq!(inspected["id"], expected_name);
        assert_eq!(inspected["name"], expected_name);
        assert_eq!(inspected["description"], expected_description);
        let listed = plugins
            .iter()
            .find(|plugin| plugin["displayName"] == catalog_name)
            .unwrap();
        assert_eq!(listed["shortDescription"], catalog_description);
        let found = search_plugins(&settings, &[], catalog_name, 10, 0, false).unwrap();
        assert_eq!(found["total"], 1);
        assert_eq!(found["plugins"][0]["uri"], listed["uri"]);
        assert_eq!(found["plugins"][0]["shortDescription"], catalog_description);
        let selected =
            resolve_plugin_selection(&settings, &[], &mut vec![selection(listed)], false, &[])
                .unwrap();
        let config = local_agent_plugin_config(&settings, &selected).unwrap();
        assert_eq!(config["selectedPlugins"][0]["displayName"], catalog_name);
        assert_eq!(
            config["selectedPlugins"][0]["capabilitySummary"],
            catalog_description
        );
    }
    let selected =
        resolve_plugin_selection(&settings, &[], &mut vec![selection(good)], false, &[]).unwrap();
    assert_eq!(selected.plugins.len(), 1);
    assert_eq!(selected.plugins[0].public.uri, good["uri"]);

    let bad = plugins
        .iter()
        .find(|plugin| {
            plugin["displayName"] == "bad" && plugin["error"]["code"] == "skill_load_failed"
        })
        .unwrap();
    assert_eq!(bad["available"], false);
    assert!(bad["error"]["message"]
        .as_str()
        .unwrap()
        .contains(&original_error));
    let found = search_plugins(&settings, &[], bad["uri"].as_str().unwrap(), 10, 0, false).unwrap();
    assert_eq!(found["total"], 0);
    assert_eq!(found["plugins"], json!([]));
    assert!(found["nextOffset"].is_null());
    let rejected = resolve_plugin_selection(&settings, &[], &mut vec![selection(bad)], false, &[])
        .unwrap_err();
    assert!(rejected.contains(&original_error));

    fs::write(&unreadable, "# Repaired Skill\nAn unrelated skill changed.").unwrap();
    let selected_after_unrelated_change =
        resolve_plugin_selection(&settings, &[], &mut vec![selection(good)], false, &[]).unwrap();
    assert_eq!(
        selected_after_unrelated_change.plugins[0].capability_summary,
        selected.plugins[0].capability_summary
    );

    let revised_instructions = format!(
        "# Good Skill\n{}\nRead the newly selected document.",
        "Preserve the selected document and verify the result.\n".repeat(100)
    );
    fs::write(directory.0.join("good/SKILL.md"), &revised_instructions).unwrap();
    let selected_after_content_change =
        resolve_plugin_selection(&settings, &[], &mut vec![selection(good)], false, &[]).unwrap();
    assert_eq!(
        selected_after_content_change.plugins[0].capability_summary,
        selected.plugins[0].capability_summary
    );
    assert_eq!(
        fs::read_to_string(directory.0.join("good/SKILL.md")).unwrap(),
        revised_instructions
    );
    assert!(plugins
        .iter()
        .any(|plugin| plugin["error"]["code"] == "skill_mount_unavailable"));
    let disabled = plugins
        .iter()
        .find(|plugin| plugin["enabled"] == false)
        .unwrap();
    assert_eq!(disabled["available"], false);
    assert!(disabled.get("error").is_none());
    assert!(
        resolve_plugin_selection(&settings, &[], &mut vec![selection(disabled)], false, &[])
            .unwrap_err()
            .starts_with("plugin_selection_disabled:")
    );

    let broken_mcp = plugins
        .iter()
        .find(|plugin| plugin["uri"] == "plugin://broken@mcp")
        .unwrap();
    assert_eq!(broken_mcp["available"], false);
    assert_eq!(broken_mcp["error"]["code"], "mcp_server_command_missing");
    let selected_mcp =
        BTreeMap::from([("plugin://broken@mcp".into(), "plugin-instance:test".into())]);
    match crate::local_agent_mcp::McpRuntime::from_selected_sources(
        &crate::local_agent_mcp::available_server_sources(&settings).unwrap(),
        &selected_mcp,
        None,
    ) {
        Err(error) => assert_eq!(error.code, "mcp_server_command_missing"),
        Ok(_) => panic!("selected invalid MCP server must fail before process startup"),
    }
}

fn write_skill(path: &Path, name: &str, description: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        format!("---\nname: {name}\ndescription: {description}\n---\n\n# {name}\n\nBody.\n"),
    )
    .unwrap();
}

#[test]
fn project_skills_follow_the_bound_workspace_and_its_directory_precedence() {
    struct Directory(PathBuf);
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let directory = Directory(std::env::temp_dir().join(format!(
        "achbit-project-skills-{}-{}",
        std::process::id(),
        crate::now_millis()
    )));
    fs::create_dir_all(&directory.0).unwrap();
    let workspace = directory.0.canonicalize().unwrap().join("workspace");
    let project = workspace.join("project");
    let other = directory.0.canonicalize().unwrap().join("other");
    // A shared cross-tool directory above the bound project still applies.
    write_skill(
        &workspace.join(".agents/skills/from-workspace/SKILL.md"),
        "from-workspace",
        "Shared guidance for every project below this directory.",
    );
    // Within one directory the product directory wins over the shared one.
    write_skill(
        &workspace.join(".agents/skills/override/SKILL.md"),
        "override",
        "Shared variant.",
    );
    write_skill(
        &workspace.join(".achbit/skills/override/SKILL.md"),
        "override",
        "Product variant.",
    );
    // A nearer directory wins over every ancestor.
    write_skill(
        &project.join(".agents/skills/override/SKILL.md"),
        "override",
        "Nearest variant.",
    );
    // A flat Markdown file is a Skill too.
    write_skill(
        &project.join(".achbit/skills/flat.md"),
        "flat",
        "Flat file guidance.",
    );
    // Noise stays out: hidden directories, dependency trees and files without frontmatter.
    write_skill(
        &project.join(".agents/skills/.hidden/SKILL.md"),
        "hidden",
        "Hidden guidance.",
    );
    write_skill(
        &project.join(".agents/skills/node_modules/SKILL.md"),
        "dependencies",
        "Dependency guidance.",
    );
    fs::create_dir_all(project.join(".agents/skills/no-description")).unwrap();
    fs::write(
        project.join(".agents/skills/no-description/SKILL.md"),
        "---\nname: no-description\n---\n\n# Missing description\n",
    )
    .unwrap();
    write_skill(
        &other.join(".agents/skills/override/SKILL.md"),
        "override",
        "Other workspace variant.",
    );

    let settings = json!({});
    let found = search_plugins(&settings, &[project.clone()], "", usize::MAX, 0, false).unwrap();
    let mut project_skills: Vec<(String, String)> = found["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|plugin| plugin["uri"].as_str().unwrap().ends_with("@project"))
        .map(|plugin| {
            (
                plugin["displayName"].as_str().unwrap().to_string(),
                plugin["shortDescription"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    project_skills.sort();
    assert_eq!(
        project_skills,
        vec![
            ("flat".into(), "Flat file guidance.".into()),
            ("override".into(), "Nearest variant.".into()),
        ]
    );
    assert!(found["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .any(|plugin| plugin["uri"] == "plugin://override@project"));

    let scoped = SkillScope {
        roots: vec![workspace.clone()],
        focus: vec![project.clone()],
        user: None,
    };
    assert_eq!(
        search_scoped(&settings, &scoped, "from-workspace", 20, 0, false).unwrap()["total"],
        1
    );
    // Separate roots must retain distinct addresses, even when the names match.
    let shared = search_plugins(
        &settings,
        &[project.clone(), other.clone()],
        "other workspace",
        20,
        0,
        false,
    )
    .unwrap();
    assert!(shared["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .any(|plugin| plugin["uri"].as_str().unwrap().ends_with("@project")));
    let other_only = search_plugins(&settings, &[other.clone()], "", usize::MAX, 0, false).unwrap();
    let variant = other_only["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|plugin| plugin["uri"] == "plugin://override@project")
        .unwrap();
    assert_eq!(variant["shortDescription"], "Other workspace variant.");

    // Without bound workspaces nothing outside the installed catalog is advertised.
    let unscoped = search_plugins(&settings, &[], "", usize::MAX, 0, false).unwrap();
    assert!(!unscoped["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .any(|plugin| plugin["uri"].as_str().unwrap().ends_with("@project")));

    // Activation resolves the same entry to the file the reader opens.
    let mut selections = vec![PluginSelectionInput {
        selection_id: "user:selection".into(),
        previous_mcp_registration: None,
        uri: "plugin://override@project".into(),
        label: "override".into(),
    }];
    let selected =
        resolve_plugin_selection(&settings, &[project.clone()], &mut selections, false, &[])
            .unwrap();
    assert_eq!(selected.plugins.len(), 1);
    assert_eq!(selected.plugins[0].public.uri, "plugin://override@project");
    assert_eq!(selected.plugins[0].capability_summary, "Nearest variant.");
    let snapshot = selected_plugin_snapshot(&selected, "extension-generation:test");
    let entry = snapshot["plugins"][0]["skillEntryPath"].as_str().unwrap();
    assert!(
        Path::new(entry).ends_with(".agents/skills/override/SKILL.md"),
        "{entry}"
    );
}

#[test]
fn localized_project_skill_names_keep_distinct_stable_identities() {
    struct Directory(PathBuf);
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let directory = Directory(std::env::temp_dir().join(format!(
        "achbit-localized-skills-{}-{}",
        std::process::id(),
        crate::now_millis()
    )));
    fs::create_dir_all(&directory.0).unwrap();
    let project = directory
        .0
        .canonicalize()
        .unwrap()
        .join("workspace/project");
    let entries = [
        (
            project.join(".agents/skills/build/SKILL.md"),
            "构建",
            "Build guidance.",
        ),
        (
            project.join(".agents/skills/release/SKILL.md"),
            "发布",
            "Release guidance.",
        ),
        (
            project.join(".agents/skills/plugin/SKILL.md"),
            "plugin",
            "Plugin guidance.",
        ),
        (
            project.join(".agents/skills/build-guide/SKILL.md"),
            "Build Guide",
            "Spaced ASCII guidance.",
        ),
    ];
    for (path, name, description) in &entries {
        write_skill(path, name, description);
    }
    let settings = json!({});
    let discover = || {
        search_plugins(&settings, &[project.clone()], "", usize::MAX, 0, false).unwrap()["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|plugin| plugin["uri"].as_str().unwrap().ends_with("@project"))
            .map(|plugin| {
                (
                    plugin["displayName"].as_str().unwrap().to_string(),
                    plugin["uri"].as_str().unwrap().to_string(),
                )
            })
            .collect::<Vec<_>>()
    };
    let uri = |name: &str, found: &[(String, String)]| {
        found
            .iter()
            .find(|(label, _)| label == name)
            .unwrap()
            .1
            .clone()
    };
    let mut first = discover();
    first.sort();
    assert_eq!(
        first
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["Build Guide", "plugin", "发布", "构建"]
    );
    let ids = first
        .iter()
        .map(|(_, uri)| uri.clone())
        .collect::<HashSet<_>>();
    assert_eq!(ids.len(), 4, "localized names collapsed onto one URI");
    assert_eq!(uri("plugin", &first), "plugin://plugin@project");
    assert_eq!(uri("Build Guide", &first), "plugin://build-guide@project");
    assert!(first
        .iter()
        .filter(|(name, _)| !matches!(name.as_str(), "plugin" | "Build Guide"))
        .all(|(_, uri)| uri.starts_with("plugin://localized-")));
    // A rescan keeps every identity; activation by a discovered URI opens that entry alone.
    let second = discover();
    for (name, id) in &first {
        assert_eq!(uri(name, &second), *id);
    }
    for (path, name, description) in &entries {
        let mut selections = vec![PluginSelectionInput {
            selection_id: "user:selection".into(),
            previous_mcp_registration: None,
            uri: uri(name, &first),
            label: (*name).to_string(),
        }];
        let selected =
            resolve_plugin_selection(&settings, &[project.clone()], &mut selections, false, &[])
                .unwrap();
        assert_eq!(selected.plugins.len(), 1, "{name}");
        assert_eq!(selected.plugins[0].public.uri, uri(name, &first));
        assert_eq!(selected.plugins[0].file_entry(), Some(path.as_path()));
        assert_eq!(selected.plugins[0].capability_summary, *description);
    }
}

#[test]
fn pdf_discovery_offers_only_user_setup_without_creating_callable_entries() {
    let (_, mut sources, _) = plugin_catalog(&json!({}), &SkillScope::default()).unwrap();
    sources.remove(PDF_READER_URI);
    let search = |catalog: &BTreeMap<String, PluginCatalogEntry>, query, offset| {
        search_catalog("revision".into(), catalog.clone(), query, 20, offset, false)
    };
    for query in [
        "pdf",
        "PDF Reader",
        "application/pdf",
        "pdf_read",
        PDF_READER_URI,
        "读取 PDF",
    ] {
        let result = search(&sources, query, 0);
        let guidance = result["details"]["recovery"].as_str().unwrap();
        assert!(guidance.contains("achbit-cli plugins install --market achbit-pdf --plan"));
        assert!(guidance.contains("executing Host") && guidance.contains("trusted signed ZIP"));
        assert!(guidance.contains("Do not run management commands"));
        assert!(!guidance.contains("plugins apply"));
        assert!(result["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["uri"] != PDF_READER_URI));
    }
    // Document rendering still appears even if there is no PDF reading capability.
    assert!(search(&sources, "pdf", 0)["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["uri"] == "plugin://documents@builtin"));
    assert_eq!(search(&sources, PDF_READER_URI, 0)["total"], 0);
    for query in [
        "",
        "pdf render",
        "browser",
        "plugin://other-pdf@mcp",
        "pdfx",
    ] {
        assert!(search(&sources, query, 0).get("details").is_none());
    }
    assert!(search(&sources, "pdf", 1).get("details").is_none());

    let mut item = PublicPluginCatalogItem {
        uri: PDF_READER_URI.into(),
        display_name: "PDF Reader".into(),
        short_description: String::new(),
        icon_ref: None,
        management: None,
        activation_media_types: vec!["application/pdf".into()],
        enabled: false,
        available: false,
        error: None,
    };
    sources.insert(
        PDF_READER_URI.into(),
        PluginCatalogEntry::Unavailable(item.clone()),
    );
    let disabled = search(&sources, "pdf", 0);
    let guidance = disabled["details"]["recovery"].as_str().unwrap();
    assert!(guidance.contains("plugins enable native:achbit-pdf --plan"));
    assert!(!guidance.contains("plugins install"));
    item.error = Some(PluginCatalogError {
        code: "pdf_reader_unavailable",
        message: "private local detail".into(),
    });
    sources.insert(PDF_READER_URI.into(), PluginCatalogEntry::Unavailable(item));
    let broken = search(&sources, "pdf", 0);
    let guidance = broken["details"]["recovery"].as_str().unwrap();
    assert!(guidance.contains("plugins status native:achbit-pdf"));
    assert!(!guidance.contains("plugins enable") && !guidance.contains("plugins install"));
    assert!(!guidance.contains("private local detail"));
}

#[test]
fn overlapping_pdf_readers_only_require_a_choice_for_that_attachment() {
    let root = tempfile::tempdir().unwrap();
    let mut mounts = Vec::new();
    for name in ["reader-one", "reader-two"] {
        let path = root.path().join(name);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("SKILL.md"), "# Reader\nRead the selected file.").unwrap();
        mounts.push(json!({"id":name,"path":path,"activationMediaTypes":["application/pdf"]}));
    }
    // The bundled provider may or may not exist on a test machine.
    let settings = json!({
        "plugins.disabled": json!(["plugin://pdf@first-party"]).to_string(),
        "skills.mounts": json!(mounts).to_string()
    });
    let mut catalog = plugin_catalog_projection(&settings).unwrap();
    let available = catalog["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| {
            item["available"] == true && item["activationMediaTypes"] == json!(["application/pdf"])
        })
        .map(|item| item["uri"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(available.len(), 2);
    for query in [
        "application/pdf",
        "pdf",
        "read PDF",
        "PDF Reader",
        "pdf read",
        "读取 pdf",
        "阅读 pdf",
        "pdf 读取",
        "pdf 阅读",
        "PDF 阅读器",
        "pdf.read",
        "pdf_read",
    ] {
        let found = search_plugins(&settings, &[], query, 20, 0, false).unwrap();
        assert!(found.get("details").is_none(), "{query}: {found}");
        assert!(
            available.iter().all(|uri| found["plugins"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["uri"] == uri.as_str())),
            "{query}: {found}"
        );
    }
    for query in [PDF_READER_URI, "achbit-pdf"] {
        let found = search_plugins(&settings, &[], query, 20, 0, false).unwrap();
        assert!(found.get("details").is_none(), "{query}: {found}");
        assert_eq!(found["plugins"], json!([]), "{query}");
    }
    let resolve = |selected: HashSet<&str>| {
        plugin_uri_for_activation_media_type(&settings, "application/pdf", &selected)
    };
    assert_eq!(
        resolve(HashSet::new()).unwrap_err().0,
        "plugin_selection_ambiguous"
    );
    assert_eq!(
        resolve(HashSet::from([available[0].as_str()])).unwrap(),
        Some(available[0].clone())
    );
    assert_eq!(
        resolve(available.iter().map(String::as_str).collect())
            .unwrap_err()
            .0,
        "plugin_selection_ambiguous"
    );
    assert_eq!(
        plugin_uri_for_activation_media_type(&settings, "text/plain", &HashSet::new()).unwrap(),
        None
    );
    project_legacy_media_types(&mut catalog);
    let entries = catalog["plugins"].as_array().unwrap();
    assert!(entries
        .iter()
        .all(|item| item["activationMediaTypes"] != json!(["application/pdf"])));
    assert!(entries
        .iter()
        .any(|item| item["uri"] == "plugin://computer-use@builtin"));

    fs::write(root.path().join("reader-two/SKILL.md"), [0xff]).unwrap();
    let only = resolve(HashSet::new()).unwrap().unwrap();
    let mut degraded = plugin_catalog_projection(&settings).unwrap();
    project_legacy_media_types(&mut degraded);
    let claims = degraded["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["activationMediaTypes"] == json!(["application/pdf"]))
        .collect::<Vec<_>>();
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0]["uri"], only);

    let stale = PluginSelectionInput {
        selection_id: "selection:old-reader".into(),
        previous_mcp_registration: None,
        uri: available.into_iter().find(|uri| uri != &only).unwrap(),
        label: "reader-two".into(),
    };
    let mut selections = Vec::new();
    let inherited = resolve_plugin_selection(
        &settings,
        &[],
        &mut selections,
        false,
        std::slice::from_ref(&stale),
    )
    .unwrap();
    assert!(inherited.plugins.is_empty());
    assert!(selections.is_empty());

    let mut saved = vec![stale.clone()];
    let refreshed = resolve_plugin_selection(&settings, &[], &mut saved, true, &[]).unwrap();
    assert!(refreshed.plugins.is_empty());
    assert!(saved.is_empty());

    let error = resolve_plugin_selection(&settings, &[], &mut vec![stale], false, &[]).unwrap_err();
    assert!(error.starts_with("skill_load_failed:"), "{error}");
    assert!(error.contains("reader-two"), "{error}");
}

#[test]
fn broken_inherited_program_does_not_block_a_turn_but_explicit_selection_reports_it() {
    let settings =
        json!({"mcp.servers":json!([{"id":"broken","name":"Broken","command":""}]).to_string()});
    let stale = PluginSelectionInput {
        selection_id: "selection:stale".into(),
        previous_mcp_registration: None,
        uri: "plugin://broken@mcp".into(),
        label: "Broken".into(),
    };
    let mut selections = Vec::new();
    let refreshed = resolve_plugin_selection(
        &settings,
        &[],
        &mut selections,
        false,
        std::slice::from_ref(&stale),
    )
    .unwrap();
    assert!(refreshed.plugins.is_empty());
    assert!(selections.is_empty());
    let error = resolve_plugin_selection(&settings, &[], &mut vec![stale], false, &[]).unwrap_err();
    assert!(error.starts_with("mcp_server_command_missing:"), "{error}");
}

#[test]
fn qualified_reader_queries_require_one_declared_intent_and_respect_alternatives() {
    let (_, mut sources, _) = plugin_catalog(&json!({}), &SkillScope::default()).unwrap();
    sources.remove(PDF_READER_URI);
    sources.remove(NativePlugin::Arxiv.uri());
    let search = |sources: &BTreeMap<String, PluginCatalogEntry>, query, child| {
        search_catalog("test".into(), sources.clone(), query, 20, 0, child)
    };
    for (query, expected) in [
        ("pdf read extract text page", PDF_READER_URI),
        ("extract PDF pages text", PDF_READER_URI),
        ("arxiv paper fetch", NativePlugin::Arxiv.uri()),
        ("arxiv paper read full text", NativePlugin::Arxiv.uri()),
    ] {
        let found = search(&sources, query, false);
        assert_eq!(found["details"]["setup"]["uri"], expected, "{query}");
        assert!(search(&sources, query, true).get("details").is_none());
    }
    for query in [
        "pdf render text",
        "read pdf arxiv",
        "arxiv paper fake",
        "read plugin://pdf@local",
        "arxiv.org.example paper",
        "arxiv full",
        "pdf pdf",
    ] {
        assert!(
            search(&sources, query, false).get("details").is_none(),
            "{query}"
        );
    }
    let PluginCatalogEntry::Loaded(alt) = sources.get_mut("plugin://documents@builtin").unwrap()
    else {
        panic!("missing documents fixture")
    };
    alt.capability_refs.push("arxiv:metadata-search".into());
    alt.public
        .activation_media_types
        .push("application/pdf".into());
    let full_text = "arxiv paper read full text";
    assert!(search(&sources, full_text, false).get("details").is_some());
    assert!(search(&sources, "extract pdf text", false)
        .get("details")
        .is_none());
    let PluginCatalogEntry::Loaded(alt) = sources.get_mut("plugin://documents@builtin").unwrap()
    else {
        unreachable!()
    };
    alt.capability_refs.push("arxiv:full-text-read".into());
    let page = search(&sources, full_text, false);
    assert!(page.get("details").is_none());
    assert!(page["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["uri"] == "plugin://documents@builtin"));
}

#[test]
fn native_discovery_asks_before_setup_and_does_not_offer_unavailable_tools() {
    let (_, mut sources, _) = plugin_catalog(&json!({}), &SkillScope::default()).unwrap();
    let native = NativePlugin::Arxiv;
    let uri = native.uri();
    let mut public = sources.remove(uri).unwrap().into_public();
    let search = |sources: &BTreeMap<String, PluginCatalogEntry>, query, child| {
        search_catalog("test".into(), sources.clone(), query, 20, 0, child)
    };
    for query in [
        "arXiv",
        "arxiv_read",
        "arxiv.search",
        "arxiv:paper-read",
        "搜索 arXiv",
        "native:achbit-arxiv",
        uri,
    ] {
        let page = search(&sources, query, false);
        let details = &page["details"];
        assert_eq!(details["setup"]["action"], "install");
        assert_eq!(details["setup"]["registrationId"], native.registration_id());
        assert_eq!(details["setup"]["requiresUserConfirmation"], true);
        let hint = details["recovery"].as_str().unwrap();
        assert!(hint.contains("Ask the user whether") && hint.contains("Wait for their decision"));
        assert!(!hint.contains("plugins apply"));
        assert!(page["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["uri"] != uri));
        assert!(search(&sources, query, true).get("details").is_none());
    }
    for query in [
        "arxiv fake",
        "plugin://arxiv@local",
        "arxiv.org.example",
        "",
    ] {
        assert!(search(&sources, query, false).get("details").is_none());
    }
    public.enabled = false;
    public.available = false;
    public.error = None;
    sources.insert(uri.into(), PluginCatalogEntry::Unavailable(public));
    assert_eq!(
        search(&sources, "arxiv", false)["details"]["setup"]["action"],
        "enable"
    );
    // A provider must advertise an actual capability, not merely mention a term.
    let PluginCatalogEntry::Loaded(alt) = sources.get_mut("plugin://documents@builtin").unwrap()
    else {
        panic!("missing documents fixture")
    };
    alt.capability_refs.push("arxiv:paper-read".into());
    for query in [
        "arxiv.search",
        "arxiv_search",
        "arxiv:metadata-search",
        "arxiv 全文",
    ] {
        assert_eq!(
            search(&sources, query, false)["details"]["setup"]["action"],
            "enable"
        );
    }
    assert_eq!(search(&sources, uri, false)["plugins"], json!([]));
    assert!(search(&sources, "arxiv.read", false)["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["uri"] == "plugin://documents@builtin"));
    let found = search(&sources, "arxiv:paper-read", false);
    assert!(found.get("details").is_none());
    assert!(found["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["uri"] == "plugin://documents@builtin"));
}

#[cfg(unix)]
#[test]
fn skill_mounts_use_the_exact_registered_directory() {
    let temp = tempfile::tempdir().unwrap();
    let requested = temp.path().join("demo ");
    let other = temp.path().join("demo");
    let name = format!("A{}", "界".repeat(159));
    for root in [&requested, &other] {
        fs::create_dir(root).unwrap();
        fs::write(
            root.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: Fixture\n---\nRead the guide."),
        )
        .unwrap();
    }
    let settings = |enabled: bool| {
        json!({
            "skills.mounts": json!([{"id":"example","path":requested,"enabled":enabled}]).to_string()
        })
    };
    let (entries, _) = skill_catalog_entries(&settings(true), &[]).unwrap();
    let target = requested.join("SKILL.md").canonicalize().unwrap();
    let selected = entries
        .iter()
        .find_map(|entry| match entry {
            PluginCatalogEntry::Skill(skill) if skill.path == target => Some(skill),
            _ => None,
        })
        .expect("mounted Skill must use the requested directory");
    assert_eq!(skill_plugin(selected).unwrap().public.display_name, name);
    fs::write(&target, "---\nname: |\n  构建\ndescription: x\n---\n").unwrap();
    assert_eq!(skill_plugin(selected).unwrap().public.display_name, "构建");
    fs::write(
        &target,
        "---\nname: |\n  构建\n  测试\ndescription: x\n---\n",
    )
    .unwrap();
    assert!(skill_plugin(selected).is_err());
    let (_, claims) = skill_catalog_entries(&settings(false), &[]).unwrap();
    assert!(claims.disabled(&target));
    assert!(!claims.disabled(&other.join("SKILL.md").canonicalize().unwrap()));
}

#[test]
fn plugin_selection_counts_unicode_characters() {
    let mut inputs = vec![PluginSelectionInput {
        selection_id: "selection:computer".into(),
        previous_mcp_registration: None,
        uri: "plugin://computer-use@builtin".into(),
        label: "🛠".repeat(160),
    }];
    resolve_plugin_selection(&json!({}), &[], &mut inputs, false, &[]).unwrap();
    inputs[0].label.push('A');
    assert!(
        resolve_plugin_selection(&json!({}), &[], &mut inputs, false, &[])
            .unwrap_err()
            .starts_with("plugin_selection_invalid:")
    );
}
