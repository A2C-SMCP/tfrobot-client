//! Exercises the user refresh command through the real SDK and a real stdio MCP transport.
mod common;

use std::path::Path;
use tfrobot_client_lib::commands::{sdk_config, skills};
use tfrobot_client_lib::services::computer::ComputerInstance;
use tfrobot_client_lib::AppState;

async fn setup(path: &Path) -> AppState {
    let state = common::create_test_app_state(path);
    for id in ["one", "two"] {
        let mut instance = ComputerInstance::new(id, id);
        instance.command_line.enabled = false;
        state
            .config
            .add_computer_instance(instance.clone())
            .unwrap();
        state
            .computer_registry
            .upsert_runtime(instance)
            .await
            .unwrap();
    }
    state
}

fn write_resources(path: &Path, present: bool, body: &str) {
    std::fs::write(
        path,
        serde_json::json!({ "present": present, "body": body }).to_string(),
    )
    .unwrap();
}

#[tokio::test]
async fn refresh_discovers_reads_updates_and_removes_mcp_skills_without_notifications() {
    let tmp = tempfile::tempdir().unwrap();
    let state = setup(tmp.path()).await;
    let resource_file = tmp.path().join("resources.json");
    write_resources(&resource_file, true, "First body");
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/echo-mcp-server/index-skills.js");
    let config = serde_json::from_value(serde_json::json!({
        "type": "stdio", "name": "Skill provider", "bundle_id": "skill-provider",
        "server_parameters": { "command": "node", "args": [fixture, resource_file] }
    }))
    .unwrap();
    sdk_config::upsert_computer_mcp_config_core(&state, "one", config)
        .await
        .unwrap();
    let user_dir = state
        .config
        .default_local_skills_root("one")
        .join("user/local-example");
    std::fs::create_dir_all(&user_dir).unwrap();
    std::fs::write(
        user_dir.join("SKILL.md"),
        "---\nname: local-example\ndescription: Local\n---\nLocal body\n",
    )
    .unwrap();
    state.computer_registry.start_runtime("one").await.unwrap();
    state.computer_registry.start_runtime("two").await.unwrap();

    skills::refresh_skills_core(&state, "one").await.unwrap();
    let refs = skills::list_skills_core(&state, "one").await.unwrap();
    let name = "mcp:skill-provider:example";
    assert!(refs
        .iter()
        .any(|skill| skill.name == name && skill.source == "mcp:skill-provider"));
    assert!(refs
        .iter()
        .any(|skill| skill.name == "local-example" && skill.source == "user"));
    assert_eq!(
        skills::get_skill_core(&state, "one", name, None)
            .await
            .unwrap()
            .body
            .as_deref(),
        Some("First body\n")
    );
    assert!(skills::list_skills_core(&state, "two")
        .await
        .unwrap()
        .is_empty());

    write_resources(&resource_file, true, "Updated body");
    skills::refresh_skills_core(&state, "one").await.unwrap();
    assert_eq!(
        skills::get_skill_core(&state, "one", name, None)
            .await
            .unwrap()
            .body
            .as_deref(),
        Some("Updated body\n")
    );

    write_resources(&resource_file, false, "");
    skills::refresh_skills_core(&state, "one").await.unwrap();
    let refs = skills::list_skills_core(&state, "one").await.unwrap();
    assert!(!refs.iter().any(|skill| skill.name == name));
    assert!(refs.iter().any(|skill| skill.name == "local-example"));
    for id in ["one", "two"] {
        state
            .computer_registry
            .runtime(id)
            .await
            .unwrap()
            .try_shutdown()
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn refresh_rejects_unstarted_and_shutdown_runtimes() {
    let tmp = tempfile::tempdir().unwrap();
    let state = setup(tmp.path()).await;
    assert!(matches!(
        skills::refresh_skills_core(&state, "one").await,
        Err(skills::SkillCommandError::RuntimeUnavailable { .. })
    ));
    state.computer_registry.start_runtime("one").await.unwrap();
    state
        .computer_registry
        .runtime("one")
        .await
        .unwrap()
        .try_shutdown()
        .await
        .unwrap();
    assert!(matches!(
        skills::refresh_skills_core(&state, "one").await,
        Err(skills::SkillCommandError::RuntimeUnavailable { .. })
    ));
}

/// Optional acceptance against a locally built provider; only resources are read, no tools called.
#[tokio::test]
#[ignore = "requires SKILL_MCP_ENTRY and SKILL_MCP_EXPECTED_COUNT"]
async fn refresh_reads_real_provider_skills() {
    let entry =
        std::env::var("SKILL_MCP_ENTRY").expect("set SKILL_MCP_ENTRY to a Node MCP entry point");
    let expected: usize = std::env::var("SKILL_MCP_EXPECTED_COUNT")
        .expect("set SKILL_MCP_EXPECTED_COUNT")
        .parse()
        .unwrap();
    assert!(expected > 0);
    let tmp = tempfile::tempdir().unwrap();
    let state = setup(tmp.path()).await;
    let config = serde_json::from_value(serde_json::json!({
        "type": "stdio", "name": "Acceptance provider", "bundle_id": "acceptance-provider",
        "server_parameters": { "command": "node", "args": [entry] }
    }))
    .unwrap();
    sdk_config::upsert_computer_mcp_config_core(&state, "one", config)
        .await
        .unwrap();
    state.computer_registry.start_runtime("one").await.unwrap();
    skills::refresh_skills_core(&state, "one").await.unwrap();
    let refs = skills::list_skills_core(&state, "one").await.unwrap();
    let mcp_skills: Vec<_> = refs
        .iter()
        .filter(|skill| skill.source == "mcp:acceptance-provider")
        .collect();
    assert_eq!(mcp_skills.len(), expected);
    for skill in mcp_skills {
        let resource = skills::get_skill_core(&state, "one", &skill.name, None)
            .await
            .unwrap();
        assert!(
            !resource.body.unwrap().trim().is_empty(),
            "{} has no readable content",
            skill.name
        );
    }
    state
        .computer_registry
        .runtime("one")
        .await
        .unwrap()
        .try_shutdown()
        .await
        .unwrap();
}
