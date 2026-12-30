use aio_agent::ConfigKey;
use aio_agent_acp::AcpSpawn;
use aio_agent_agy::{AgyAcpClient, AgentEvent, PromptInput, probe_cli_health};
use aio_platform::{EnvOverlay, ExecutionEnv};

#[tokio::test]
#[ignore = "requires local agy CLI installed and authenticated"]
async fn live_agy_acp_roundtrip_and_config_switch() {
    let env = ExecutionEnv::Local;
    let health = probe_cli_health(&env).await;
    assert!(health.installed, "agy should be installed: {health:?}");
    let bin = health.binary_path.expect("agy binary path");
    let cwd = std::env::current_dir()
        .expect("cwd")
        .to_string_lossy()
        .into_owned();

    let (client, init, mut rx) = AgyAcpClient::connect_with_options(
        &env,
        AcpSpawn {
            binary: &bin,
            args: &["acp", "--stdio"],
            label: "agy acp",
            compact_command: None,
            compact_grace: false,
        },
        &cwd,
        &[],
        &EnvOverlay::default(),
    )
    .await
    .expect("connect agy acp");
    assert!(init.supports_load);
    assert!(init.supports_list);

    let started = client.new_session(&cwd).await.expect("new session");
    assert!(!started.session_id.is_empty());
    assert!(!started.config.available_models.is_empty());
    assert!(!started.config.available_modes.is_empty());

    client
        .set_config_option(&started.session_id, ConfigKey::ThoughtLevel, "low")
        .await
        .expect("switch thought_level");

    let outcome = client
        .prompt(
            &started.session_id,
            PromptInput {
                text: "Reply with exactly the single word OK.".to_string(),
                images: Vec::new(),
            },
        )
        .await
        .expect("prompt");
    assert_eq!(outcome.stop_reason, "end_turn");
    assert!(!outcome.empty_reply);

    let mut saw_message = false;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, AgentEvent::MessageDelta { .. }) {
            saw_message = true;
        }
    }
    assert!(saw_message, "expected at least one MessageDelta event");

    client.shutdown().await;
}
