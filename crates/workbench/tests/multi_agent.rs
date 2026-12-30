use std::sync::Arc;

#[cfg(unix)]
use aio_agent::AgentKind;
use aio_agent::{
    AgentKind::{Agy, Codex},
    AgentProvider, NativeSessionSummary,
};
use aio_platform::{Database, ExecutionEnv};
#[cfg(unix)]
use aio_workbench::SessionStatus;
use aio_workbench::{AgentRegistry, TimelineItem, WorkbenchService};
use anyhow::Result;

fn service(db: Database) -> Result<Arc<WorkbenchService>> {
    let registry = AgentRegistry::new([
        Arc::new(aio_agent_agy::Agy) as Arc<dyn AgentProvider>,
        Arc::new(aio_agent_codex::Codex),
        Arc::new(aio_agent_claude::Claude),
        Arc::new(aio_agent_kimi::Kimi),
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
    // Claude Code transcripts live on disk (`~/.claude/projects`), not behind the fake CLI.
    for kind in AgentKind::ALL
        .into_iter()
        .filter(|kind| *kind != AgentKind::Claude)
    {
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
        matches!(snapshot().timeline.last().map(Arc::as_ref),Some(TimelineItem::AssistantMessage{text,..}) if text=="hello")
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
            agent_kind: None,
        }],
    )?;
    let restored = service(db)?;
    assert!(restored.ensure_connected(&session.id).await.is_err());
    assert!(
        matches!(repo.load_timeline(&session.id)?.first(),Some(TimelineItem::AssistantMessage{text,..}) if text=="saved")
    );
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn commands_route_to_the_right_thread_without_sending_slash_text() -> Result<()> {
    use aio_agent::FastModeChange::{Set, Toggle};
    use aio_agent::{AgentCommand, ConfigKey};
    use aio_workbench::{CommandOutcome, SessionCommand};
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let binary = dir.path().join("cli");
    std::fs::write(&binary, include_str!("fake_cli.py"))?;
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700))?;
    let db = Database::open_in_memory()?;
    let svc = service(db.clone())?;
    let project = svc.add_project(
        "commands".into(),
        dir.path().to_string_lossy().into_owned(),
        ExecutionEnv::Local,
    )?;
    let mut settings = svc.agent_settings();
    let cfg = settings.agents.get_mut(&Codex).unwrap();
    cfg.enabled = true;
    cfg.local_path = Some(binary.to_string_lossy().into_owned());
    svc.save_agent_settings(settings)?;
    assert!(
        svc.provider(Codex)
            .commands()
            .contains(&AgentCommand::Compact)
    );
    assert!(svc.provider(Agy).commands().is_empty());
    let agy = svc
        .create_session(&project.id, Agy, None, false, None, vec![])
        .await?;
    assert!(
        svc.execute_command(&agy.id, SessionCommand::Compact)
            .await
            .is_err()
    );
    let native = NativeSessionSummary {
        session_id: "thread".into(),
        title: "Origin".into(),
        cwd: project.root_path,
        updated_at: None,
    };
    let id = svc.import_native_session(&project.id, Codex, native)?.id;
    let current = || svc.session_snapshot(&id).unwrap();
    svc.ensure_connected(&id).await?;
    assert!(
        svc.execute_command(&id, SessionCommand::Fast(Toggle))
            .await
            .is_err()
    );
    assert_eq!(current().config.fast_mode, None);
    svc.spawn_set_config_option(id.clone(), ConfigKey::Model, "model-x".into());
    wait_until(|| current().record.model_id.as_deref() == Some("model-x")).await;
    for (change, expected) in [
        (Toggle, true),
        (Toggle, false),
        (Set(true), true),
        (Set(true), true),
        (Set(false), false),
    ] {
        let outcome = svc
            .execute_command(&id, SessionCommand::Fast(change))
            .await?;
        assert_eq!(
            outcome,
            CommandOutcome::Message(if expected {
                "当前会话已启用快速模式"
            } else {
                "当前会话已切换为标准速度"
            })
        );
        wait_until(|| current().config.fast_mode == Some(expected)).await;
    }
    assert!(
        svc.execute_command(&id, SessionCommand::Feedback(" ".into()))
            .await
            .is_err()
    );
    svc.execute_command(&id, SessionCommand::Feedback("test feedback".into()))
        .await?;
    svc.execute_command(&id, SessionCommand::Compact).await?;
    wait_until(|| current().record.status == SessionStatus::Idle).await;
    assert!(
        matches!(current().timeline.last().map(Arc::as_ref),Some(TimelineItem::SystemNotice{message,..}) if message.contains("已压缩"))
    );
    assert_eq!(
        current()
            .timeline
            .iter()
            .filter(|i| matches!(i.as_ref(), TimelineItem::UserMessage { .. }))
            .count(),
        1
    );
    let result = svc.execute_command(&id, SessionCommand::Side).await?;
    let CommandOutcome::Created {
        session_id: child,
        side: true,
    } = result
    else {
        panic!("expected a side thread")
    };
    assert_ne!(id, child);
    svc.ensure_connected(&child).await?;
    let branch = || svc.session_snapshot(&child).unwrap();
    assert_eq!(branch().record.native_session_id.as_deref(), Some("child"));
    assert_eq!(branch().record.model_id.as_deref(), Some("model-x"));
    assert!(
        svc.execute_command(&child, SessionCommand::Compact)
            .await
            .is_err()
    );
    assert_eq!(branch().record.status, SessionStatus::Idle);
    assert!(
        svc.execute_command(&child, SessionCommand::Archive(true))
            .await
            .is_err()
    );
    assert!(!branch().record.archived);
    svc.execute_command(&id, SessionCommand::Archive(true))
        .await?;
    assert!(current().record.archived && !current().connected);
    let restarted = service(db)?;
    restarted
        .execute_command(&id, SessionCommand::Archive(false))
        .await?;
    assert!(!restarted.session_snapshot(&id).unwrap().record.archived);
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn in_place_agent_switch_preserves_multi_agent_timeline_across_replays() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let binary = dir.path().join("cli");
    std::fs::write(&binary, include_str!("fake_cli.py"))?;
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700))?;
    let db = Database::open_in_memory()?;
    let svc = service(db.clone())?;
    let project = svc.add_project(
        "handoff".into(),
        dir.path().to_string_lossy().into_owned(),
        ExecutionEnv::Local,
    )?;
    let mut settings = svc.agent_settings();
    for config in settings.agents.values_mut() {
        config.local_path = Some(binary.to_string_lossy().into_owned());
        config.enabled = true;
    }
    svc.save_agent_settings(settings)?;

    let session = svc
        .create_session(&project.id, Agy, Some("交替测试".into()), false, None, vec![])
        .await?;
    let sid = session.id.clone();

    // Turn 1 handled by AGY
    let repo = aio_workbench::repo::WorkbenchRepo::new(db.clone());
    svc.ensure_connected(&sid).await?;
    assert_eq!(
        svc.session_snapshot(&sid)
            .unwrap()
            .record
            .native_session_id
            .as_deref(),
        Some("acp")
    );
    repo.replace_timeline(
        &sid,
        &[
            TimelineItem::UserMessage {
                id: "u1".into(),
                text: "你是一个小猪吗？".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            },
            TimelineItem::AssistantMessage {
                id: "a1".into(),
                text: "不是小猪".into(),
                agent_kind: Some(Agy),
            },
        ],
    )?;
    let svc = service(db.clone())?;

    // Switch AGY -> Codex, simulate Codex turn
    let inherited = svc.switch_session_agent(&sid, Codex)?;
    assert_eq!(inherited, 1);
    let mut codex_timeline = (*svc.session_snapshot(&sid).unwrap().timeline).clone();
    codex_timeline.push(Arc::new(TimelineItem::UserMessage {
        id: "u2".into(),
        text: "你是小狗吗？".into(),
        image_paths: Vec::new(),
        vault_refs: Vec::new(),
    }));
    codex_timeline.push(Arc::new(TimelineItem::AssistantMessage {
        id: "a2".into(),
        text: "不是小狗".into(),
        agent_kind: Some(Codex),
    }));
    repo.replace_timeline(&sid, &codex_timeline)?;
    let mut rec = svc.session_snapshot(&sid).unwrap().record;
    rec.native_session_id = Some("thread".into());
    repo.upsert_session(&rec)?;
    let svc = service(db.clone())?;

    // Switch Codex -> AGY and reconnect: AGY ACP replays its old thread, which must NOT wipe Codex's turn!
    let delta = svc.switch_session_agent(&sid, Agy)?;
    assert_eq!(delta, 1);
    svc.ensure_connected(&sid).await?;

    let after_agy = svc.session_snapshot(&sid).unwrap();
    let user_texts: Vec<&str> = after_agy
        .timeline
        .iter()
        .filter_map(|item| match item.as_ref() {
            TimelineItem::UserMessage { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(user_texts, vec!["你是一个小猪吗？", "你是小狗吗？"]);
    assert_eq!(
        after_agy
            .timeline
            .iter()
            .filter(|i| matches!(i.as_ref(), TimelineItem::AgentSwitched { .. }))
            .count(),
        2
    );

    // Switch AGY -> Codex and reconnect: Codex thread/resume replays its history, which must ALSO preserve all turns!
    svc.switch_session_agent(&sid, Codex)?;
    svc.ensure_connected(&sid).await?;
    let after_codex = svc.session_snapshot(&sid).unwrap();
    let user_texts_codex: Vec<&str> = after_codex
        .timeline
        .iter()
        .filter_map(|item| match item.as_ref() {
            TimelineItem::UserMessage { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(user_texts_codex, vec!["你是一个小猪吗？", "你是小狗吗？"]);
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn auto_handoff_summarizes_before_switching_and_falls_back_on_error() -> Result<()> {
    use aio_workbench::{HandoffMode, SwitchAgentOutcome};
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let binary = dir.path().join("cli");
    std::fs::write(&binary, include_str!("fake_cli.py"))?;
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700))?;
    let db = Database::open_in_memory()?;
    let svc = service(db.clone())?;
    let project = svc.add_project(
        "auto-handoff".into(),
        dir.path().to_string_lossy().into_owned(),
        ExecutionEnv::Local,
    )?;
    let mut settings = svc.agent_settings();
    for config in settings.agents.values_mut() {
        config.local_path = Some(binary.to_string_lossy().into_owned());
        config.enabled = true;
    }
    settings.handoff_mode = HandoffMode::AlwaysSummarize;
    svc.save_agent_settings(settings)?;

    let session = svc
        .create_session(&project.id, Agy, Some("自动交接".into()), false, None, vec![])
        .await?;
    let sid = session.id.clone();

    let repo = aio_workbench::repo::WorkbenchRepo::new(db.clone());
    repo.replace_timeline(
        &sid,
        &[
            TimelineItem::UserMessage {
                id: "u1".into(),
                text: "设计数据库结构".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            },
            TimelineItem::AssistantMessage {
                id: "a1".into(),
                text: "已给出表结构".into(),
                agent_kind: Some(Agy),
            },
        ],
    )?;
    let svc = service(db.clone())?;

    // Happy path: AlwaysSummarize triggers automatic summary on AGY then auto-switches to Codex
    let outcome = svc.request_switch_session_agent(&sid, Codex)?;
    assert_eq!(
        outcome,
        SwitchAgentOutcome::SummarizingBeforeSwitch {
            from: Agy,
            to: Codex,
            unsynced_turns: 1,
        }
    );
    wait_until(|| svc.session_snapshot(&sid).unwrap().record.agent_kind == Codex).await;
    let snap = svc.session_snapshot(&sid).unwrap();
    assert!(snap.timeline.iter().any(|item| matches!(
        item.as_ref(),
        TimelineItem::AssistantMessage { text, agent_kind: Some(Agy), .. } if text.contains("交接摘要")
    )));
    assert!(matches!(
        snap.timeline.last().map(Arc::as_ref),
        Some(TimelineItem::AgentSwitched {
            from: Agy,
            to: Codex,
            ..
        })
    ));

    // FastLocal switches immediately without summarizing
    svc.set_handoff_mode(HandoffMode::FastLocal)?;
    let fast = svc.request_switch_session_agent(&sid, Agy)?;
    assert!(matches!(fast, SwitchAgentOutcome::Switched { .. }));
    assert_eq!(svc.session_snapshot(&sid).unwrap().record.agent_kind, Agy);

    // Fallback path: if outgoing binary is broken during AlwaysSummarize, auto-falls back to local switch
    let mut bad_settings = svc.agent_settings();
    bad_settings.handoff_mode = HandoffMode::AlwaysSummarize;
    bad_settings.agents.get_mut(&Agy).unwrap().local_path =
        Some(dir.path().join("missing-cli").to_string_lossy().into_owned());
    svc.save_agent_settings(bad_settings)?;

    // Add 1 unsynced turn on AGY so AlwaysSummarize triggers
    let mut tl = (*svc.session_snapshot(&sid).unwrap().timeline).clone();
    tl.push(Arc::new(TimelineItem::UserMessage {
        id: "u2".into(),
        text: "补充约束".into(),
        image_paths: Vec::new(),
        vault_refs: Vec::new(),
    }));
    repo.replace_timeline(&sid, &tl)?;
    let svc = service(db)?;
    let fallback_out = svc.request_switch_session_agent(&sid, Codex)?;
    assert!(matches!(
        fallback_out,
        SwitchAgentOutcome::SummarizingBeforeSwitch { .. }
    ));
    wait_until(|| svc.session_snapshot(&sid).unwrap().record.agent_kind == Codex).await;
    let final_snap = svc.session_snapshot(&sid).unwrap();
    assert!(final_snap.timeline.iter().any(|item| matches!(
        item.as_ref(),
        TimelineItem::SystemNotice { message, .. } if message.contains("已自动降级")
    )));
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn referencing_session_excludes_archived_and_caches_ephemeral_ai_distill() -> Result<()> {
    use aio_workbench::HandoffMode;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let binary = dir.path().join("cli");
    std::fs::write(&binary, include_str!("fake_cli.py"))?;
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700))?;
    let db = Database::open_in_memory()?;
    let svc = service(db.clone())?;
    let p1 = svc.add_project(
        "金融".into(),
        dir.path().to_string_lossy().into_owned(),
        ExecutionEnv::Local,
    )?;
    let p2 = svc.add_project(
        "支付".into(),
        dir.path().to_string_lossy().into_owned(),
        ExecutionEnv::Local,
    )?;
    let mut settings = svc.agent_settings();
    settings.agents.get_mut(&Agy).unwrap().local_path =
        Some(binary.to_string_lossy().into_owned());
    settings.handoff_mode = HandoffMode::Auto;
    settings.handoff_auto_turns = 2;
    svc.save_agent_settings(settings)?;

    let active = svc
        .create_session(&p1.id, Agy, Some("当前开发".into()), false, None, vec![])
        .await?;
    let short_ref = svc
        .create_session(&p1.id, Agy, Some("短讨论".into()), false, None, vec![])
        .await?;
    let long_ref = svc
        .create_session(&p2.id, Agy, Some("跨项目长讨论".into()), false, None, vec![])
        .await?;
    let archived = svc
        .create_session(&p1.id, Agy, Some("已归档讨论".into()), false, None, vec![])
        .await?;

    let repo = aio_workbench::repo::WorkbenchRepo::new(db.clone());
    repo.replace_timeline(
        &short_ref.id,
        &[
            TimelineItem::UserMessage {
                id: "s1".into(),
                text: "字段怎么命名".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            },
            TimelineItem::AssistantMessage {
                id: "sa1".into(),
                text: "统一用 snake_case".into(),
                agent_kind: Some(Agy),
            },
        ],
    )?;
    let mut long_tl = Vec::new();
    for i in 1..=3 {
        long_tl.push(TimelineItem::UserMessage {
            id: format!("lu{i}"),
            text: format!("架构问题 {i}"),
            image_paths: Vec::new(),
            vault_refs: Vec::new(),
        });
        long_tl.push(TimelineItem::AssistantMessage {
            id: format!("la{i}"),
            text: format!("架构结论 {i}"),
            agent_kind: Some(Agy),
        });
    }
    repo.replace_timeline(&long_ref.id, &long_tl)?;
    repo.replace_timeline(&archived.id, &long_tl)?;
    let mut arch_rec = svc.session_snapshot(&archived.id).unwrap().record;
    arch_rec.archived = true;
    repo.upsert_session(&arch_rec)?;

    let svc = service(db.clone())?;
    let mentionable = svc.list_mentionable_sessions(Some(&active.id));
    let ids: Vec<&str> = mentionable.iter().map(|s| s.id.as_str()).collect();
    assert!(ids.contains(&short_ref.id.as_str()));
    assert!(ids.contains(&long_ref.id.as_str()));
    assert!(!ids.contains(&active.id.as_str()));
    assert!(!ids.contains(&archived.id.as_str()));

    // Short session (1 <= 2 turns): instant deterministic extract
    let short_ctx = svc
        .resolve_referenced_session_context(&active.id, &short_ref.id)
        .await
        .expect("short ref context");
    assert!(short_ctx.contains("snake_case"));
    assert!(short_ctx.contains("## 近期对话与最终结论"));

    // Long session (3 > 2 turns): runs ephemeral AI distillation and caches result in SQLite
    let long_ctx = svc
        .resolve_referenced_session_context(&active.id, &long_ref.id)
        .await
        .expect("long ref distilled context");
    assert!(long_ctx.contains("## AI 提炼结论与上下文摘要"));
    assert!(long_ctx.contains("交接摘要"));

    // Break CLI binary and restart service: second reference MUST hit SQLite cache without invoking CLI!
    let mut broken = svc.agent_settings();
    broken.agents.get_mut(&Agy).unwrap().local_path =
        Some(dir.path().join("missing-cli").to_string_lossy().into_owned());
    svc.save_agent_settings(broken)?;
    let restarted = service(db)?;
    let cached_ctx = restarted
        .resolve_referenced_session_context(&active.id, &long_ref.id)
        .await
        .expect("cached context");
    assert!(cached_ctx.contains("## AI 提炼结论与上下文摘要"));
    assert!(cached_ctx.contains("交接摘要"));
    Ok(())
}
