//! Live round-trips against the real `claude` and `kimi` CLIs installed on this machine.
//! Skipped by default; run explicitly with:
//! `cargo test -p aio-workbench --test live_claude_kimi -- --ignored --nocapture`

use std::sync::Arc;
use std::time::Duration;

use aio_agent::{AgentKind, AgentProvider, ConfigKey};
use aio_platform::{Database, ExecutionEnv};
use aio_workbench::{
    AgentRegistry, SessionCommand, SessionStatus, TimelineItem, WorkbenchService,
};
use anyhow::{Context, Result, ensure};

const TURN_TIMEOUT: Duration = Duration::from_secs(240);

fn service(db: Database) -> Result<Arc<WorkbenchService>> {
    let registry = AgentRegistry::new([
        Arc::new(aio_agent_agy::Agy) as Arc<dyn AgentProvider>,
        Arc::new(aio_agent_codex::Codex),
        Arc::new(aio_agent_claude::Claude),
        Arc::new(aio_agent_kimi::Kimi),
    ])?;
    WorkbenchService::new(db, tokio::runtime::Handle::current(), registry)
}

async fn wait_until(what: &str, condition: impl Fn() -> bool) -> Result<()> {
    tokio::time::timeout(TURN_TIMEOUT, async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .with_context(|| format!("timed out waiting for {what}"))
}

/// Sends a prompt and waits for the turn to settle, returning the assistant text it produced.
async fn prompt_and_settle(svc: &Arc<WorkbenchService>, id: &str, text: &str) -> Result<String> {
    let before = svc.session_snapshot(id).context("session vanished")?.timeline.len();
    // `true` only means "queued behind a busy turn"; an idle session takes it directly.
    svc.spawn_send_prompt(id.to_owned(), text.to_owned(), Vec::new());
    let settled = |allow_empty: bool| {
        svc.session_snapshot(id).is_some_and(|s| {
            match s.record.status {
                SessionStatus::Error | SessionStatus::Interrupted | SessionStatus::WaitingPermission => true,
                SessionStatus::Idle => allow_empty || s.timeline.len() > before,
                SessionStatus::Connecting | SessionStatus::Running => false,
            }
        })
    };
    wait_until("turn to settle", || settled(false)).await?;
    let snap = svc.session_snapshot(id).context("session vanished")?;
    ensure!(
        snap.record.status == SessionStatus::Idle,
        "turn ended in {:?}: {:?}",
        snap.record.status,
        snap.timeline
            .last()
            .map(|i| format!("{i:?}"))
            .unwrap_or_default()
    );
    Ok(snap
        .timeline
        .iter()
        .skip(before)
        .filter_map(|item| match item.as_ref() {
            TimelineItem::AssistantMessage { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

fn assistant_reply(text: &str) -> String {
    text.trim().lines().next_back().unwrap_or("").trim().to_owned()
}

async fn roundtrip(kind: AgentKind) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let svc = service(Database::open_in_memory()?)?;
    let project = svc.add_project(
        "live".into(),
        dir.path().to_string_lossy().into(),
        ExecutionEnv::Local,
    )?;
    let mut settings = svc.agent_settings();
    settings.default = kind;
    for (k, config) in settings.agents.iter_mut() {
        config.enabled = *k == kind;
    }
    svc.save_agent_settings(settings)?;

    let history = svc.list_native_sessions(&project.id, kind).await?;
    println!("[{kind:?}] native sessions visible: {}", history.len());

    let session = svc
        .create_session(&project.id, kind, None, false, None, Vec::new())
        .await?;
    let id = session.id.clone();
    svc.ensure_connected(&id).await?;
    let snapshot = || svc.session_snapshot(&id).unwrap();
    let initial = snapshot();
    println!(
        "[{kind:?}] connected: modes={:?} models={:?} levels={:?} commands={}",
        initial.config.available_modes.len(),
        initial.config.available_models.len(),
        initial.config.available_thought_levels.len(),
        initial.commands.len()
    );
    match kind {
        // Claude Code only reveals its session id through `system/init` after the first turn.
        AgentKind::Claude => assert!(
            initial.record.native_session_id.is_none(),
            "Claude must not carry a native id before its first turn"
        ),
        // ACP adapters learn it from `session/new` straight away.
        AgentKind::Kimi => assert!(
            initial.record.native_session_id.is_some(),
            "ACP session/new must return a session id"
        ),
        _ => {}
    }

    let reply = prompt_and_settle(&svc, &id, "Reply with exactly the single word PONG and nothing else.").await?;
    println!("[{kind:?}] reply: {}", assistant_reply(&reply));
    let native = snapshot().record.native_session_id.clone();
    println!("[{kind:?}] native session id after first turn: {native:?}");
    assert!(native.is_some(), "native id must be adopted after the first turn");
    assert!(reply.contains("PONG"), "unexpected reply: {reply}");

    // Runtime model switch must be accepted by the CLI and echoed back.
    let models = snapshot().config.available_models.clone();
    let alternative = models
        .iter()
        .find(|m| Some(&m.value) != snapshot().config.model.as_ref())
        .context("no alternative model advertised")?
        .clone();
    svc.spawn_set_config_option(id.clone(), ConfigKey::Model, alternative.value.clone());
    wait_until("model switch to be acknowledged", || {
        snapshot().config.model.as_deref() == Some(alternative.value.as_str())
    })
    .await?;
    println!("[{kind:?}] switched model to {}", alternative.value);

    // Compact must be accepted (Claude: `/compact` turn; Kimi: ACP prompt).
    let outcome = svc.execute_command(&id, SessionCommand::Compact).await?;
    println!("[{kind:?}] compact: {outcome:?}");
    wait_until("compaction to settle", || {
        matches!(
            snapshot().record.status,
            SessionStatus::Idle | SessionStatus::Error
        )
    })
    .await?;
    ensure!(
        snapshot().record.status == SessionStatus::Idle,
        "compaction ended in {:?}",
        snapshot().record.status
    );

    let reply = prompt_and_settle(&svc, &id, "Reply with exactly the single word DONE and nothing else.").await?;
    println!("[{kind:?}] reply after compact: {}", assistant_reply(&reply));
    assert!(reply.contains("DONE"), "unexpected reply: {reply}");

    // Reconnect through the persisted native id and keep conversing.
    svc.disconnect_session(&id)?;
    svc.ensure_connected(&id).await?;
    assert_eq!(snapshot().record.native_session_id, native);
    let reply = prompt_and_settle(&svc, &id, "Reply with exactly the single word RESUMED and nothing else.").await?;
    println!("[{kind:?}] reply after resume: {}", assistant_reply(&reply));
    assert!(reply.contains("RESUMED"), "unexpected reply: {reply}");

    svc.disconnect_session(&id)?;
    println!("[{kind:?}] OK");
    Ok(())
}

#[tokio::test]
#[ignore]
async fn live_claude_roundtrip() -> Result<()> {
    roundtrip(AgentKind::Claude).await
}

#[tokio::test]
#[ignore]
async fn live_kimi_roundtrip() -> Result<()> {
    roundtrip(AgentKind::Kimi).await
}
