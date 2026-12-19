use std::sync::Arc;

use aio_agent::{
    AgentKind::{self, Agy, Codex},
    AgentProvider, NativeSessionSummary,
};
use aio_platform::{Database, ExecutionEnv};
use aio_workbench::{AgentRegistry, SessionStatus, TimelineItem, WorkbenchService};
use anyhow::Result;

fn service(db: Database) -> Result<Arc<WorkbenchService>> {
    let registry = AgentRegistry::new([
        Arc::new(aio_agent_agy::Agy) as Arc<dyn AgentProvider>,
        Arc::new(aio_agent_codex::Codex),
    ])?;
    WorkbenchService::new(db, tokio::runtime::Handle::current(), registry)
}

#[tokio::test]
async fn settings_reject_invalid_values_and_keep_paths_and_defaults_separate() -> Result<()> {
    let db = Database::open_in_memory()?;
    let svc = service(db.clone())?;
    let project = svc.add_project("demo".into(), "demo".into(), ExecutionEnv::Local)?;
    let mut settings = svc.agent_settings();
    assert_eq!(settings.enabled().collect::<Vec<_>>(), vec![Agy]);
    assert!(
        svc.create_session(&project.id, Codex, None, false, None, vec![])
            .await
            .is_err()
    );
    settings.default = Codex;
    assert!(svc.save_agent_settings(settings.clone()).is_err());
    let config = settings.agents.get_mut(&Codex).unwrap();
    config.enabled = true;
    config.mode = Some("accept-edits".into());
    assert!(svc.save_agent_settings(settings.clone()).is_err());
    let config = settings.agents.get_mut(&Codex).unwrap();
    config.mode = Some("on-request".into());
    config.effort = Some("high".into());
    config.model = Some("one".into());
    let wsl = ExecutionEnv::Wsl {
        distro: "Ubuntu".into(),
    };
    config.set_path(&wsl, Some("/opt/codex".into()));
    config.set_path(&ExecutionEnv::Local, Some("relative".into()));
    assert!(svc.save_agent_settings(settings.clone()).is_err());
    let config = settings.agents.get_mut(&Codex).unwrap();
    config.set_path(&ExecutionEnv::Local, None);
    svc.save_agent_settings(settings.clone())?;
    let codex = svc
        .create_session(&project.id, Codex, None, false, None, vec![])
        .await?;
    let agy = svc
        .create_session(&project.id, Agy, None, false, None, vec![])
        .await?;
    settings.agents.get_mut(&Codex).unwrap().model = Some("two".into());
    svc.save_agent_settings(settings)?;
    let restored = service(db.clone())?;
    let settings = restored.agent_settings();
    assert_eq!(settings.default, Codex);
    let config = &settings.agents[&Codex];
    assert_eq!(config.path(&wsl), Some("/opt/codex"));
    assert_eq!(
        config.path(&ExecutionEnv::Wsl {
            distro: "Debian".into()
        }),
        None
    );
    assert_eq!(config.path(&ExecutionEnv::Local), None);
    assert_eq!(config.model.as_deref(), Some("two"));
    let restored_codex = restored.session_snapshot(&codex.id).unwrap().record;
    assert_eq!(restored_codex.agent_kind, Codex);
    assert_eq!(restored_codex.model_id.as_deref(), Some("one"));
    assert_eq!(restored_codex.mode_id.as_deref(), Some("on-request"));
    assert_eq!(restored_codex.thought_level.as_deref(), Some("high"));
    assert!(
        restored
            .session_snapshot(&agy.id)
            .unwrap()
            .record
            .model_id
            .is_none()
    );
    db.set_kv("workbench.agents", r#"{"default":"unknown","agents":{}}"#)?;
    assert!(service(db).is_err());
    Ok(())
}

#[cfg(unix)]
async fn wait_until(condition: impl Fn() -> bool) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("agent event timed out");
}

#[cfg(unix)]
#[tokio::test]
async fn routes_both_protocols_in_one_project_without_mixing_history_or_permissions() -> Result<()>
{
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let binary = dir.path().join("test cli");
    std::fs::write(&binary, include_str!("fake_cli.py"))?;
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700))?;
    let db = Database::open_in_memory()?;
    let svc = service(db.clone())?;
    let project = svc.add_project(
        "test".into(),
        dir.path().to_string_lossy().into(),
        ExecutionEnv::Local,
    )?;
    let pid = &project.id;
    let mut settings = svc.agent_settings();
    for config in settings.agents.values_mut() {
        config.local_path = Some(binary.to_string_lossy().into());
        config.enabled = true;
    }
    let config = settings.agents.get_mut(&Codex).unwrap();
    config.mode = Some("on-request".into());
    config.effort = Some("high".into());
    config.model = Some("model-x".into());
    svc.save_agent_settings(settings.clone())?;
    svc.refresh_agent(Codex, Some(pid.clone()), true);
    wait_until(|| !svc.agent_report(Codex, Some(pid)).probing).await;
    let report = svc.agent_report(Codex, Some(pid));
    assert_eq!(report.state(), "已就绪");
    assert_eq!(report.health.tier_name.as_deref(), Some("test"));
    assert_eq!(report.servers[0].name, "codex-only");
    assert!(!format!("{report:?}").contains("secret"));
    assert_eq!(report.commands[0].name, "$review");
    assert_eq!(
        report.quota.unwrap().groups[0].buckets[0].remaining_fraction,
        0.7
    );
    assert!(svc.agent_report(Agy, Some(pid)).servers.is_empty());

    let mut imported = Vec::new();
    for kind in AgentKind::ALL {
        let history = svc.list_native_sessions(pid, kind).await?;
        assert_eq!(history[0].title, kind.name());
        let first = svc.import_native_session(pid, kind, history[0].clone())?;
        assert_eq!(
            first.id,
            svc.import_native_session(pid, kind, history[0].clone())?.id
        );
        assert!(first.model_id.is_none());
        imported.push(first.id);
    }
    assert_ne!(imported[0], imported[1]);
    svc.ensure_connected(&imported[1]).await?;
    let replay = svc.session_snapshot(&imported[1]).unwrap();
    assert_eq!(replay.record.model_id.as_deref(), Some("native"));
    assert_eq!(replay.timeline.len(), 2);
    svc.disconnect_session(&imported[1])?;
    let agy = svc
        .create_session(pid, Agy, None, false, None, vec![])
        .await?;
    let session = svc
        .create_session(pid, Codex, None, false, None, vec![])
        .await?;
    let id = &session.id;
    tokio::try_join!(
        svc.ensure_connected(&agy.id),
        svc.ensure_connected(id),
        svc.ensure_connected(id)
    )?;
    assert_eq!(
        svc.agent_report(Agy, Some(pid)).health.tier_name.as_deref(),
        Some("agy-tier")
    );
    let snapshot = || svc.session_snapshot(id).unwrap();
    assert!(snapshot().record.native_session_id.is_none());
    svc.spawn_send_prompt(id.clone(), "hello".into(), vec![]);
    wait_until(|| snapshot().record.status == SessionStatus::WaitingPermission).await;
    assert_eq!(
        snapshot().record.native_session_id.as_deref(),
        Some("thread")
    );
    let request = snapshot().pending_permissions.remove(0);
    assert!(
        svc.respond_permission(id, request.request_id.clone(), "invalid")
            .is_err()
    );
    svc.respond_permission(id, request.request_id, "accept")?;
    wait_until(|| snapshot().record.status == SessionStatus::Idle).await;
    assert_eq!(snapshot().record.total_output_tokens, 2);
    assert!(
        matches!(snapshot().timeline.last(),Some(TimelineItem::AssistantMessage{text,..}) if text=="hello")
    );
    svc.spawn_send_prompt(id.clone(), "again".into(), vec![]);
    wait_until(|| snapshot().record.status == SessionStatus::Running).await;
    settings.agents.get_mut(&Codex).unwrap().enabled = false;
    assert!(svc.save_agent_settings(settings.clone()).is_err());
    svc.cancel_turn(id)?;
    wait_until(|| snapshot().record.status == SessionStatus::Interrupted).await;
    svc.save_agent_settings(settings)?;
    assert!(!snapshot().connected);
    assert!(svc.ensure_connected(id).await.is_err());
    assert!(svc.list_native_sessions(pid, Codex).await.is_err());
    assert!(svc.session_snapshot(&agy.id).unwrap().connected);
    assert!(
        !service(db)?
            .session_snapshot(id)
            .unwrap()
            .timeline
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn bad_override_prevents_fallback_and_failed_resume_preserves_local_history() -> Result<()> {
    let db = Database::open_in_memory()?;
    let svc = service(db.clone())?;
    let dir = tempfile::tempdir()?;
    let project = svc.add_project(
        "test".into(),
        dir.path().to_string_lossy().into(),
        ExecutionEnv::Local,
    )?;
    let mut settings = svc.agent_settings();
    settings.agents.get_mut(&Agy).unwrap().local_path =
        Some(dir.path().join("missing").to_string_lossy().into());
    svc.save_agent_settings(settings)?;
    let session = svc.import_native_session(
        &project.id,
        Agy,
        NativeSessionSummary {
            session_id: "missing".into(),
            cwd: project.root_path,
            title: "test".into(),
            updated_at: None,
        },
    )?;
    let repo = aio_workbench::repo::WorkbenchRepo::new(db.clone());
    repo.replace_timeline(
        &session.id,
        &[TimelineItem::AssistantMessage {
            id: "1".into(),
            text: "saved".into(),
        }],
    )?;
    let restored = service(db)?;
    assert!(restored.ensure_connected(&session.id).await.is_err());
    assert!(
        matches!(repo.load_timeline(&session.id)?.first(),Some(TimelineItem::AssistantMessage{text,..}) if text=="saved")
    );
    Ok(())
}
