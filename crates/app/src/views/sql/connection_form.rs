//! SQL & Redis connection modal form construction, testing, persistence, and deletion.

use std::sync::Arc;

use aio_db::ide_core::IpcPath;
use aio_db::ide_db::{DataSource, DbColor, DbSsh, DbSshAuth};
use aio_db::{
    ConnectionType, DbPreset, RedisDeployMode, RedisSource, map_aio_host_to_ssh,
};
use gpui::{App, Context, Window};
use uuid::Uuid;

use super::{
    BuiltConnectionForm, BuiltRedisForm, ConnectionFormState, SqlOverlay, SqlWorkbenchView,
    SshTunnelMode, append_tags, expand_tilde,
};

impl SqlWorkbenchView {
    pub fn open_new_connection_modal(
        &mut self,
        preset: DbPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refresh_aio_hosts();
        self.f_name.update(cx, |s, cx| s.set_value("", window, cx));
        self.f_host
            .update(cx, |s, cx| s.set_value("127.0.0.1", window, cx));
        self.f_port.update(cx, |s, cx| {
            s.set_value(
                preset
                    .default_port()
                    .map(|p| p.to_string())
                    .unwrap_or_default(),
                window,
                cx,
            )
        });
        self.f_database.update(cx, |s, cx| {
            s.set_value(if preset.is_redis() { "0" } else { "" }, window, cx)
        });
        self.f_user.update(cx, |s, cx| {
            let def = match preset {
                DbPreset::Mysql | DbPreset::Tidb => "root",
                DbPreset::Postgres => "postgres",
                DbPreset::Clickhouse => "default",
                _ => "",
            };
            s.set_value(def, window, cx);
        });
        self.f_password.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.set_placeholder("留空表示免密", window, cx);
        });
        self.f_file.update(cx, |s, cx| s.set_value("", window, cx));
        self.f_url.update(cx, |s, cx| s.set_value("", window, cx));
        self.f_socket.update(cx, |s, cx| s.set_value("", window, cx));
        self.f_cluster_nodes
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.f_tag_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.f_ssh_host.update(cx, |s, cx| s.set_value("", window, cx));
        self.f_ssh_port.update(cx, |s, cx| s.set_value("22", window, cx));
        self.f_ssh_user.update(cx, |s, cx| s.set_value("", window, cx));
        self.f_ssh_key
            .update(cx, |s, cx| s.set_value("~/.ssh/id_ed25519", window, cx));
        self.f_ssh_secret.update(cx, |s, cx| s.set_value("", window, cx));

        let default_aio_host = self.aio_hosts.first().map(|h| h.id);
        self.overlay = Some(SqlOverlay::ConnectionForm(ConnectionFormState {
            editing_id: None,
            editing_is_redis: false,
            preset,
            connection_type: ConnectionType::Default,
            redis_mode: RedisDeployMode::Standalone,
            redis_tls: false,
            has_saved_password: false,
            forget_password: false,
            tags: Vec::new(),
            ssh_mode: SshTunnelMode::Disabled,
            selected_aio_host_id: default_aio_host,
            ssh_auth: DbSshAuth::KeyPair,
            ssh_save_secret: false,
            testing: false,
            test_feedback: None,
        }));
        self.f_name.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub fn open_edit_connection_modal(
        &mut self,
        source_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(src) = self.source_by_id(source_id).cloned() else {
            return;
        };
        self.refresh_aio_hosts();
        let preset = DbPreset::from_source(&src).unwrap_or(DbPreset::Mysql);
        let linked_host = self.store.ssh_host_links.get(&src.id).copied();
        let has_saved_pw = self.has_saved_password(&src.id);
        let tags = self.tags_for_sql_source(&src.id);
        let conn_type = if src.url_only {
            ConnectionType::UrlOnly
        } else if src.host.starts_with('/') {
            ConnectionType::UnixSocket
        } else {
            ConnectionType::Default
        };

        self.f_name
            .update(cx, |s, cx| s.set_value(src.name.clone(), window, cx));
        self.f_host.update(cx, |s, cx| {
            s.set_value(
                if conn_type == ConnectionType::UnixSocket {
                    "127.0.0.1".to_owned()
                } else {
                    src.host.clone()
                },
                window,
                cx,
            )
        });
        self.f_socket.update(cx, |s, cx| {
            s.set_value(
                if conn_type == ConnectionType::UnixSocket {
                    src.host.clone()
                } else {
                    String::new()
                },
                window,
                cx,
            )
        });
        self.f_url
            .update(cx, |s, cx| s.set_value(src.url.clone(), window, cx));
        self.f_cluster_nodes
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.f_tag_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.f_port.update(cx, |s, cx| {
            let p = src
                .port
                .or_else(|| preset.default_port())
                .map(|v| v.to_string())
                .unwrap_or_default();
            s.set_value(p, window, cx);
        });
        self.f_database
            .update(cx, |s, cx| s.set_value(src.database.clone(), window, cx));
        self.f_user
            .update(cx, |s, cx| s.set_value(src.user.clone(), window, cx));
        self.f_password.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.set_placeholder(
                if has_saved_pw {
                    "已保存密码（留空保持不变）"
                } else {
                    "输入新密码（留空保持不变）"
                },
                window,
                cx,
            );
        });
        self.f_file.update(cx, |s, cx| {
            let f = src
                .file
                .as_ref()
                .map(|p| p.to_path_buf().to_string_lossy().into_owned())
                .unwrap_or_default();
            s.set_value(f, window, cx);
        });

        let (ssh_mode, selected_aio_host_id, ssh_auth, ssh_save_secret) =
            if let Some(host_id) = linked_host {
                self.f_ssh_host.update(cx, |s, cx| s.set_value("", window, cx));
                self.f_ssh_port.update(cx, |s, cx| s.set_value("22", window, cx));
                self.f_ssh_user.update(cx, |s, cx| s.set_value("", window, cx));
                self.f_ssh_key
                    .update(cx, |s, cx| s.set_value("~/.ssh/id_ed25519", window, cx));
                self.f_ssh_secret
                    .update(cx, |s, cx| s.set_value("", window, cx));
                (
                    SshTunnelMode::AioHost,
                    Some(host_id),
                    DbSshAuth::KeyPair,
                    false,
                )
            } else if let Some(ssh) = &src.ssh
                && ssh.enabled
            {
                self.f_ssh_host
                    .update(cx, |s, cx| s.set_value(ssh.host.clone(), window, cx));
                self.f_ssh_port.update(cx, |s, cx| {
                    s.set_value(ssh.port.unwrap_or(22).to_string(), window, cx)
                });
                self.f_ssh_user
                    .update(cx, |s, cx| s.set_value(ssh.user.clone(), window, cx));
                self.f_ssh_key
                    .update(cx, |s, cx| s.set_value(ssh.key_file.clone(), window, cx));
                self.f_ssh_secret
                    .update(cx, |s, cx| s.set_value("", window, cx));
                (
                    SshTunnelMode::Custom,
                    self.aio_hosts.first().map(|h| h.id),
                    ssh.auth,
                    ssh.save_secret,
                )
            } else {
                self.f_ssh_host.update(cx, |s, cx| s.set_value("", window, cx));
                self.f_ssh_port.update(cx, |s, cx| s.set_value("22", window, cx));
                self.f_ssh_user.update(cx, |s, cx| s.set_value("", window, cx));
                self.f_ssh_key
                    .update(cx, |s, cx| s.set_value("~/.ssh/id_ed25519", window, cx));
                self.f_ssh_secret
                    .update(cx, |s, cx| s.set_value("", window, cx));
                (
                    SshTunnelMode::Disabled,
                    self.aio_hosts.first().map(|h| h.id),
                    DbSshAuth::KeyPair,
                    false,
                )
            };

        self.overlay = Some(SqlOverlay::ConnectionForm(ConnectionFormState {
            editing_id: Some(src.id),
            editing_is_redis: false,
            preset,
            connection_type: conn_type,
            redis_mode: RedisDeployMode::Standalone,
            redis_tls: false,
            has_saved_password: has_saved_pw,
            forget_password: false,
            tags,
            ssh_mode,
            selected_aio_host_id,
            ssh_auth,
            ssh_save_secret,
            testing: false,
            test_feedback: None,
        }));
        cx.notify();
    }

    pub fn open_edit_redis_connection_modal(
        &mut self,
        source_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(src) = self.redis_source_by_id(source_id).cloned() else {
            return;
        };
        self.refresh_aio_hosts();
        let has_saved_pw = self.has_saved_password(&src.id);

        self.f_name
            .update(cx, |s, cx| s.set_value(src.name.clone(), window, cx));
        self.f_host
            .update(cx, |s, cx| s.set_value(src.host.clone(), window, cx));
        self.f_port
            .update(cx, |s, cx| s.set_value(src.port.to_string(), window, cx));
        self.f_database
            .update(cx, |s, cx| s.set_value(src.db.to_string(), window, cx));
        self.f_user
            .update(cx, |s, cx| s.set_value(src.username.clone(), window, cx));
        self.f_password.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.set_placeholder(
                if has_saved_pw {
                    "已保存密码（留空保持不变）"
                } else {
                    "留空表示免密"
                },
                window,
                cx,
            );
        });
        self.f_url
            .update(cx, |s, cx| s.set_value(src.url.clone(), window, cx));
        self.f_socket
            .update(cx, |s, cx| s.set_value(src.socket_path.clone(), window, cx));
        self.f_cluster_nodes.update(cx, |s, cx| {
            s.set_value(src.cluster_nodes.clone(), window, cx)
        });
        self.f_tag_input
            .update(cx, |s, cx| s.set_value("", window, cx));

        let (ssh_mode, selected_aio_host_id) = match src.aio_ssh_host_id {
            Some(hid) => (SshTunnelMode::AioHost, Some(hid)),
            None => (SshTunnelMode::Disabled, self.aio_hosts.first().map(|h| h.id)),
        };

        self.overlay = Some(SqlOverlay::ConnectionForm(ConnectionFormState {
            editing_id: Some(src.id),
            editing_is_redis: true,
            preset: DbPreset::Redis,
            connection_type: src.connection_type,
            redis_mode: src.mode,
            redis_tls: src.tls,
            has_saved_password: has_saved_pw,
            forget_password: false,
            tags: src.tags,
            ssh_mode,
            selected_aio_host_id,
            ssh_auth: DbSshAuth::KeyPair,
            ssh_save_secret: false,
            testing: false,
            test_feedback: None,
        }));
        cx.notify();
    }

    pub(super) fn switch_form_preset(
        &mut self,
        preset: DbPreset,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(SqlOverlay::ConnectionForm(form)) = &mut self.overlay {
            let prev_default_port = form.preset.default_port().map(|p| p.to_string());
            let prev_was_redis = form.preset.is_redis();
            form.preset = preset;
            form.test_feedback = None;
            let cur_port = self.f_port.read(cx).value().trim().to_owned();
            if cur_port.is_empty() || prev_default_port.as_deref() == Some(cur_port.as_str()) {
                self.f_port.update(cx, |s, cx| {
                    s.set_value(
                        preset
                            .default_port()
                            .map(|p| p.to_string())
                            .unwrap_or_default(),
                        window,
                        cx,
                    )
                });
            }
            if preset.is_redis() && !prev_was_redis {
                let cur_db = self.f_database.read(cx).value().trim().to_owned();
                if cur_db.is_empty() {
                    self.f_database
                        .update(cx, |s, cx| s.set_value("0", window, cx));
                }
            } else if !preset.is_redis() && prev_was_redis {
                let cur_db = self.f_database.read(cx).value().trim().to_owned();
                if cur_db == "0" {
                    self.f_database
                        .update(cx, |s, cx| s.set_value("", window, cx));
                }
            }
            cx.notify();
        }
    }

    fn collect_form_tags(&self, form: &ConnectionFormState, cx: &App) -> Vec<String> {
        let mut tags = form.tags.clone();
        let pending = self.f_tag_input.read(cx).value().to_string();
        append_tags(&mut tags, &pending);
        tags
    }

    fn build_redis_from_form(
        &self,
        form: &ConnectionFormState,
        cx: &App,
    ) -> Result<BuiltRedisForm, String> {
        let id = form
            .editing_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let raw_name = self.f_name.read(cx).value().trim().to_owned();
        let host = self.f_host.read(cx).value().trim().to_owned();
        let port_raw = self.f_port.read(cx).value().trim().to_owned();
        let port = if port_raw.is_empty() {
            6379
        } else {
            port_raw
                .parse::<u16>()
                .map_err(|_| "端口必须是 1-65535 的数字".to_owned())?
        };
        let db_raw = self.f_database.read(cx).value().trim().to_owned();
        let db = if db_raw.is_empty() {
            0
        } else {
            db_raw
                .parse::<u8>()
                .map_err(|_| "Redis DB 索引必须是 0-15 的数字".to_owned())?
        };
        let cluster_nodes = self.f_cluster_nodes.read(cx).value().trim().to_owned();
        let socket_path = self.f_socket.read(cx).value().trim().to_owned();
        let url = self.f_url.read(cx).value().trim().to_owned();
        let username = self.f_user.read(cx).value().trim().to_owned();
        let password_raw = self.f_password.read(cx).value().to_string();
        let tags = self.collect_form_tags(form, cx);

        match form.connection_type {
            ConnectionType::UrlOnly if url.is_empty() => {
                return Err("请填写 Redis 连接 URL".into());
            }
            ConnectionType::UnixSocket if socket_path.is_empty() => {
                return Err("请填写 Redis Unix Socket 路径".into());
            }
            ConnectionType::Default
                if form.redis_mode == RedisDeployMode::Standalone && host.is_empty() =>
            {
                return Err("请填写 Redis 主机地址".into());
            }
            ConnectionType::Default
                if form.redis_mode == RedisDeployMode::Cluster
                    && cluster_nodes.is_empty()
                    && host.is_empty() =>
            {
                return Err("请填写 Redis Cluster 节点地址".into());
            }
            _ => {}
        }

        let name = if !raw_name.is_empty() {
            raw_name
        } else if form.redis_mode == RedisDeployMode::Cluster {
            format!("Redis Cluster · {}", cluster_nodes.split(',').next().unwrap_or(&host).trim())
        } else if form.connection_type == ConnectionType::UrlOnly {
            "Redis (URL)".into()
        } else {
            format!("Redis · {host}:{port}")
        };

        let aio_ssh_host_id = if form.ssh_mode == SshTunnelMode::AioHost {
            form.selected_aio_host_id
        } else {
            None
        };

        let source = RedisSource {
            id,
            name,
            mode: form.redis_mode,
            connection_type: form.connection_type,
            host,
            port,
            cluster_nodes,
            socket_path,
            url,
            username,
            db,
            tls: form.redis_tls,
            read_only: false,
            save_password: true,
            tags,
            aio_ssh_host_id,
        };
        let password = (!password_raw.is_empty()).then_some(password_raw);
        Ok(BuiltRedisForm { source, password })
    }

    fn build_source_from_form(
        &self,
        form: &ConnectionFormState,
        cx: &App,
    ) -> Result<BuiltConnectionForm, String> {
        let preset = form.preset;
        let id = form
            .editing_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let raw_name = self.f_name.read(cx).value().trim().to_owned();
        let host = self.f_host.read(cx).value().trim().to_owned();
        let port_raw = self.f_port.read(cx).value().trim().to_owned();
        let database = self.f_database.read(cx).value().trim().to_owned();
        let user = self.f_user.read(cx).value().trim().to_owned();
        let password_raw = self.f_password.read(cx).value().to_string();
        let file_raw = self.f_file.read(cx).value().trim().to_owned();
        let url_raw = self.f_url.read(cx).value().trim().to_owned();
        let socket_raw = self.f_socket.read(cx).value().trim().to_owned();
        let tags = self.collect_form_tags(form, cx);

        let (effective_host, port, file, url_only, url) = if preset.is_file_based() {
            if file_raw.is_empty() {
                return Err("请填写 SQLite 数据库文件路径".into());
            }
            let path = expand_tilde(&file_raw);
            if !path.exists() {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                std::fs::File::create(&path)
                    .map_err(|e| format!("无法创建 SQLite 文件 {}: {e}", path.display()))?;
            }
            (String::new(), None, Some(IpcPath::from(path.as_path())), false, String::new())
        } else {
            match form.connection_type {
                ConnectionType::UrlOnly => {
                    if url_raw.is_empty() {
                        return Err("请填写数据库连接 URL".into());
                    }
                    (String::new(), None, None, true, url_raw)
                }
                ConnectionType::UnixSocket => {
                    if socket_raw.is_empty() {
                        return Err("请填写 Unix Socket 路径".into());
                    }
                    if preset != DbPreset::Postgres {
                        return Err(format!(
                            "当前 {} 驱动暂不支持 Unix Socket，请切换为「默认」或「仅 URL」",
                            preset.label()
                        ));
                    }
                    let port = if port_raw.is_empty() {
                        preset.default_port()
                    } else {
                        Some(
                            port_raw
                                .parse::<u16>()
                                .map_err(|_| "端口必须是 1-65535 的数字".to_owned())?,
                        )
                    };
                    (socket_raw, port, None, false, String::new())
                }
                ConnectionType::Default => {
                    if host.is_empty() {
                        return Err("请填写数据库主机地址".into());
                    }
                    let port = if port_raw.is_empty() {
                        preset.default_port()
                    } else {
                        Some(
                            port_raw
                                .parse::<u16>()
                                .map_err(|_| "端口必须是 1-65535 的数字".to_owned())?,
                        )
                    };
                    (host, port, None, false, String::new())
                }
            }
        };

        let name = if raw_name.is_empty() {
            if preset.is_file_based() {
                file.as_ref()
                    .and_then(|p| {
                        p.to_path_buf()
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                    })
                    .unwrap_or_else(|| "SQLite".into())
            } else if url_only {
                format!("{} (URL)", preset.label())
            } else if !database.is_empty() {
                format!("{database} ({effective_host})")
            } else {
                format!("{} · {effective_host}", preset.label())
            }
        } else {
            raw_name
        };

        let (ssh, ssh_secret, linked_aio_host) = match form.ssh_mode {
            SshTunnelMode::Disabled => (None, None, None),
            SshTunnelMode::AioHost => {
                let Some(host_id) = form.selected_aio_host_id else {
                    return Err("请选择一个 AIO SSH 主机作为跳板机".into());
                };
                let Some(aio_host) = self.aio_hosts.iter().find(|h| h.id == host_id) else {
                    return Err("选中的 AIO SSH 主机不存在，请重新选择".into());
                };
                let mapped = map_aio_host_to_ssh(aio_host);
                (Some(mapped.ssh), mapped.secret, Some(host_id))
            }
            SshTunnelMode::Custom => {
                let ssh_host = self.f_ssh_host.read(cx).value().trim().to_owned();
                if ssh_host.is_empty() {
                    return Err("请填写 SSH 跳板机地址".into());
                }
                let ssh_port_raw = self.f_ssh_port.read(cx).value().trim().to_owned();
                let ssh_port = if ssh_port_raw.is_empty() {
                    Some(22)
                } else {
                    Some(
                        ssh_port_raw
                            .parse::<u16>()
                            .map_err(|_| "SSH 端口必须是有效数字".to_owned())?,
                    )
                };
                let ssh_user = self.f_ssh_user.read(cx).value().trim().to_owned();
                let ssh_key = self.f_ssh_key.read(cx).value().trim().to_owned();
                let secret_val = self.f_ssh_secret.read(cx).value().to_string();
                let secret = (!secret_val.is_empty()).then_some(secret_val);
                (
                    Some(DbSsh {
                        enabled: true,
                        config: String::new(),
                        host: ssh_host,
                        port: ssh_port,
                        user: ssh_user,
                        auth: form.ssh_auth,
                        key_file: ssh_key,
                        save_secret: form.ssh_save_secret,
                    }),
                    secret,
                    None,
                )
            }
        };

        let mut source = form
            .editing_id
            .as_deref()
            .and_then(|eid| self.source_by_id(eid))
            .cloned()
            .unwrap_or_default();
        source.id = id;
        source.name = name;
        source.driver = preset.driver();
        source.vendor = preset.vendor().to_owned();
        source.host = effective_host;
        source.port = port;
        source.database = database;
        source.user = user;
        source.file = file;
        source.url_only = url_only;
        source.url = url;
        source.save_password = true;
        source.read_only = false;
        source.color = if Self::is_prod_tagged(&tags) {
            Some(DbColor::Red)
        } else {
            None
        };
        source.ssh = ssh;

        let password = (!password_raw.is_empty()).then_some(password_raw);
        Ok(BuiltConnectionForm {
            source,
            password,
            ssh_secret,
            linked_aio_host,
            tags,
        })
    }

    pub fn test_connection_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(SqlOverlay::ConnectionForm(form)) = self.overlay.clone() else {
            return;
        };

        if form.preset.is_redis() {
            let built = match self.build_redis_from_form(&form, cx) {
                Ok(v) => v,
                Err(err) => {
                    if let Some(SqlOverlay::ConnectionForm(f)) = &mut self.overlay {
                        f.test_feedback = Some(Err(err));
                    }
                    cx.notify();
                    return;
                }
            };
            if let Some(SqlOverlay::ConnectionForm(f)) = &mut self.overlay {
                f.testing = true;
                f.test_feedback = None;
            }
            cx.notify();
            let kernel = Arc::clone(&self.kernel);
            let runtime = self.runtime.clone();
            let forget_pw = form.forget_password;
            let editing_id = form.editing_id.clone();
            cx.spawn_in(window, async move |this, cx| {
                let res = runtime
                    .spawn(async move {
                        let pw = match built.password {
                            Some(p) => Some(p),
                            None if !forget_pw => editing_id
                                .as_deref()
                                .and_then(|id| kernel.secrets().load(id).ok().flatten())
                                .map(|z| z.to_string()),
                            None => None,
                        };
                        kernel.redis().test(&built.source, pw.as_deref()).await
                    })
                    .await;
                let feedback = match res {
                    Ok(Ok(ver)) => Ok(format!("连接成功 · {ver}")),
                    Ok(Err(err)) => Err(err.to_string()),
                    Err(err) => Err(format!("连接测试异常: {err}")),
                };
                let _ = this.update(cx, |view, cx| {
                    if let Some(SqlOverlay::ConnectionForm(f)) = &mut view.overlay {
                        f.testing = false;
                        f.test_feedback = Some(feedback);
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }

        let built = match self.build_source_from_form(&form, cx) {
            Ok(v) => v,
            Err(err) => {
                if let Some(SqlOverlay::ConnectionForm(f)) = &mut self.overlay {
                    f.test_feedback = Some(Err(err));
                }
                cx.notify();
                return;
            }
        };
        if let Some(SqlOverlay::ConnectionForm(f)) = &mut self.overlay {
            f.testing = true;
            f.test_feedback = None;
        }
        cx.notify();

        let BuiltConnectionForm {
            source,
            password,
            ssh_secret,
            ..
        } = built;
        let forget_pw = form.forget_password;
        let editing_id = form.editing_id.clone();
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    // Reuse saved password seamlessly when testing an edited connection without re-typing password.
                    let resolved_pw = match password {
                        Some(p) => Some(p),
                        None if !forget_pw => editing_id
                            .as_deref()
                            .and_then(|id| kernel.secrets().load(id).ok().flatten())
                            .map(|z| z.to_string()),
                        None => None,
                    };
                    kernel.manager().test(&source, resolved_pw, ssh_secret).await
                })
                .await;
            let feedback = match res {
                Ok(Ok(ver)) => Ok(format!("连接成功 · {ver}")),
                Ok(Err(err)) => Err(err.message),
                Err(err) => Err(format!("连接测试异常: {err}")),
            };
            let _ = this.update(cx, |view, cx| {
                if let Some(SqlOverlay::ConnectionForm(f)) = &mut view.overlay {
                    f.testing = false;
                    f.test_feedback = Some(feedback);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn save_connection_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(SqlOverlay::ConnectionForm(form)) = self.overlay.clone() else {
            return;
        };

        // Redis save branch
        if form.preset.is_redis() {
            let BuiltRedisForm { source, password } =
                match self.build_redis_from_form(&form, cx) {
                    Ok(v) => v,
                    Err(err) => {
                        if let Some(SqlOverlay::ConnectionForm(f)) = &mut self.overlay {
                            f.test_feedback = Some(Err(err));
                        }
                        cx.notify();
                        return;
                    }
                };
            let source_id = source.id.clone();
            let source_name = source.name.clone();
            let mutation = SecretMutation::from_form(password, form.forget_password);
            let kernel = Arc::clone(&self.kernel);
            let runtime = self.runtime.clone();

            cx.spawn_in(window, async move |this, cx| {
                let sid = source_id.clone();
                let pw_res = runtime
                    .spawn_blocking(move || {
                        apply_secret_mutation(kernel.secrets().as_ref(), &sid, mutation, false)
                    })
                    .await;

                let _ = this.update_in(cx, |view, window, cx| match pw_res {
                    Ok(Ok(outcome)) => {
                        apply_saved_password_flag(
                            &mut view.store.saved_password_ids,
                            &source_id,
                            outcome.saved_flag,
                        );
                        if let Some(slot) = view
                            .store
                            .redis_sources
                            .iter_mut()
                            .find(|s| s.id == source_id)
                        {
                            *slot = source;
                        } else {
                            view.store.redis_sources.push(source);
                        }
                        view.overlay = None;
                        view.persist_state(cx);
                        view.set_transient_notice(format!("已保存 Redis 数据源 {source_name}"), 3, cx);
                        view.open_redis_tab(source_id, window, cx);
                        cx.notify();
                    }
                    Ok(Err(err)) => {
                        if let Some(SqlOverlay::ConnectionForm(f)) = &mut view.overlay {
                            f.test_feedback = Some(Err(format!("保存密码失败: {err}")));
                        }
                        cx.notify();
                    }
                    Err(err) => {
                        if let Some(SqlOverlay::ConnectionForm(f)) = &mut view.overlay {
                            f.test_feedback = Some(Err(format!("保存异常: {err}")));
                        }
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }

        // SQL save branch
        let BuiltConnectionForm {
            source,
            password,
            ssh_secret,
            linked_aio_host,
            tags,
        } = match self.build_source_from_form(&form, cx) {
            Ok(v) => v,
            Err(err) => {
                if let Some(SqlOverlay::ConnectionForm(f)) = &mut self.overlay {
                    f.test_feedback = Some(Err(err));
                }
                cx.notify();
                return;
            }
        };

        let mut next_sources = self.sources.clone();
        if let Some(slot) = next_sources.iter_mut().find(|s| s.id == source.id) {
            *slot = source.clone();
        } else {
            next_sources.push(source.clone());
        }

        let source_id = source.id.clone();
        let source_name = source.name.clone();
        let mutation = SecretMutation::from_form(password, form.forget_password);
        let save_ssh = form.ssh_save_secret && linked_aio_host.is_none();
        let is_editing = form.editing_id.is_some();
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();

        cx.spawn_in(window, async move |this, cx| {
            let sources_to_save = next_sources.clone();
            let sid = source_id.clone();
            let res = runtime
                .spawn(async move {
                    let k_sec = Arc::clone(&kernel);
                    let sid_sec = sid.clone();
                    let secret_outcome = tokio::task::spawn_blocking(move || {
                        apply_secret_mutation(k_sec.secrets().as_ref(), &sid_sec, mutation, true)
                    })
                    .await
                    .map_err(|err| format!("保存密码任务异常: {err}"))?
                    .map_err(|err| format!("保存密码失败: {err}"))?;

                    kernel
                        .manager()
                        .save_sources(sources_to_save)
                        .await
                        .map_err(|err| format!("保存失败: {}", err.message))?;

                    match secret_outcome.saved_flag {
                        Some(true) => {
                            kernel
                                .manager()
                                .set_password(&sid, secret_outcome.hydrated_secret, false)
                                .await
                                .map_err(|err| format!("更新连接密码失败: {}", err.message))?;
                        }
                        Some(false) => {
                            kernel
                                .manager()
                                .set_password(&sid, None, false)
                                .await
                                .map_err(|err| format!("清除连接密码失败: {}", err.message))?;
                        }
                        None => {
                            if let Some(existing) = secret_outcome.hydrated_secret {
                                kernel
                                    .manager()
                                    .set_password(&sid, Some(existing), false)
                                    .await
                                    .map_err(|err| format!("加载连接密码失败: {}", err.message))?;
                            }
                        }
                    }

                    if let Some(sec) = ssh_secret {
                        kernel
                            .manager()
                            .set_ssh_secret(&sid, Some(sec), save_ssh)
                            .await
                            .map_err(|err| format!("保存 SSH 凭据失败: {}", err.message))?;
                    }
                    Ok::<Option<bool>, String>(secret_outcome.saved_flag)
                })
                .await;

            let _ = this.update_in(cx, |view, window, cx| match res {
                Ok(Ok(saved_flag)) => {
                    view.sources = next_sources;
                    apply_saved_password_flag(
                        &mut view.store.saved_password_ids,
                        &source_id,
                        saved_flag,
                    );
                    if tags.is_empty() {
                        view.store.tags_by_source.remove(&source_id);
                    } else {
                        view.store.tags_by_source.insert(source_id.clone(), tags);
                    }
                    if let Some(host_id) = linked_aio_host {
                        view.store.ssh_host_links.insert(source_id.clone(), host_id);
                    } else {
                        view.store.ssh_host_links.remove(&source_id);
                    }
                    view.source_errors.remove(&source_id);
                    view.overlay = None;
                    view.persist_state(cx);
                    view.set_transient_notice(format!("已保存数据源 {source_name}"), 3, cx);
                    if !is_editing || view.expanded_sources.contains(&source_id) {
                        view.expand_and_introspect_source(source_id.clone(), true, window, cx);
                    }
                    if view.tabs.is_empty() {
                        view.open_new_console(Some(source_id), None, String::new(), window, cx);
                    }
                    cx.notify();
                }
                Ok(Err(err)) => {
                    if let Some(SqlOverlay::ConnectionForm(f)) = &mut view.overlay {
                        f.test_feedback = Some(Err(err));
                    }
                    cx.notify();
                }
                Err(err) => {
                    if let Some(SqlOverlay::ConnectionForm(f)) = &mut view.overlay {
                        f.test_feedback = Some(Err(format!("保存任务异常: {err}")));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn confirm_delete_source(
        &mut self,
        source_id: String,
        is_redis: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if is_redis {
            self.store.redis_sources.retain(|s| s.id != source_id);
            self.store.saved_password_ids.remove(&source_id);
            self.connected_sources.remove(&source_id);
            self.source_errors.remove(&source_id);
            let _ = self.kernel.secrets().forget(&source_id);
            let tab_id = format!("redis:{source_id}");
            self.close_tab(&tab_id, cx);
            self.overlay = None;
            self.persist_state(cx);
            self.set_transient_notice("已删除 Redis 数据源", 3, cx);
            cx.notify();
            return;
        }

        let next_sources: Vec<DataSource> = self
            .sources
            .iter()
            .filter(|s| s.id != source_id)
            .cloned()
            .collect();
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let sid = source_id.clone();

        cx.spawn_in(window, async move |this, cx| {
            let to_save = next_sources.clone();
            let _ = runtime
                .spawn(async move {
                    let _ = kernel.secrets().forget(&sid);
                    kernel.manager().save_sources(to_save).await
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.sources = next_sources;
                view.store.ssh_host_links.remove(&source_id);
                view.store.tags_by_source.remove(&source_id);
                view.store.saved_password_ids.remove(&source_id);
                view.expanded_sources.remove(&source_id);
                view.connected_sources.remove(&source_id);
                view.databases_by_source.remove(&source_id);
                view.source_errors.remove(&source_id);
                view.overlay = None;
                view.persist_state(cx);
                view.set_transient_notice("已删除数据源", 3, cx);
                cx.notify();
            });
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Schema Tree Introspection (Lazy Expand: Source -> Database -> Schema -> Table -> Columns)
    // -------------------------------------------------------------------------

}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SecretMutation {
    Save(String),
    Clear,
    Preserve,
}

impl SecretMutation {
    fn from_form(password: Option<String>, forget: bool) -> Self {
        if let Some(pw) = password {
            Self::Save(pw)
        } else if forget {
            Self::Clear
        } else {
            Self::Preserve
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SecretSyncOutcome {
    saved_flag: Option<bool>,
    hydrated_secret: Option<String>,
}

trait SecretBackend {
    fn save_secret(&self, key: &str, value: &str) -> anyhow::Result<()>;
    fn forget_secret(&self, key: &str) -> anyhow::Result<()>;
    fn load_secret(&self, key: &str) -> anyhow::Result<Option<String>>;
}

impl SecretBackend for aio_db::DbSecretStore {
    fn save_secret(&self, key: &str, value: &str) -> anyhow::Result<()> {
        self.save(key, value)
    }

    fn forget_secret(&self, key: &str) -> anyhow::Result<()> {
        self.forget(key)
    }

    fn load_secret(&self, key: &str) -> anyhow::Result<Option<String>> {
        Ok(self.load(key)?.map(|z| z.to_string()))
    }
}

/// Unified credential persistence helper shared by SQL and Redis connection saves.
/// Propagates storage errors instead of silently marking passwords as saved.
fn apply_secret_mutation(
    secrets: &impl SecretBackend,
    key: &str,
    mutation: SecretMutation,
    hydrate_existing: bool,
) -> anyhow::Result<SecretSyncOutcome> {
    match mutation {
        SecretMutation::Save(pw) => {
            secrets.save_secret(key, &pw)?;
            Ok(SecretSyncOutcome {
                saved_flag: Some(true),
                hydrated_secret: Some(pw),
            })
        }
        SecretMutation::Clear => {
            secrets.forget_secret(key)?;
            Ok(SecretSyncOutcome {
                saved_flag: Some(false),
                hydrated_secret: None,
            })
        }
        SecretMutation::Preserve => {
            let hydrated_secret = if hydrate_existing {
                secrets.load_secret(key)?
            } else {
                None
            };
            Ok(SecretSyncOutcome {
                saved_flag: None,
                hydrated_secret,
            })
        }
    }
}

fn apply_saved_password_flag(
    saved_ids: &mut std::collections::HashSet<String>,
    source_id: &str,
    saved_flag: Option<bool>,
) {
    if let Some(flag) = saved_flag {
        if flag {
            saved_ids.insert(source_id.to_owned());
        } else {
            saved_ids.remove(source_id);
        }
    }
}

#[cfg(test)]
mod secret_persistence_tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use super::*;

    struct MockSecretStore {
        entries: RefCell<HashMap<String, String>>,
        fail_save: bool,
    }

    impl SecretBackend for MockSecretStore {
        fn save_secret(&self, key: &str, value: &str) -> anyhow::Result<()> {
            if self.fail_save {
                anyhow::bail!("keychain locked");
            }
            self.entries
                .borrow_mut()
                .insert(key.to_owned(), value.to_owned());
            Ok(())
        }

        fn forget_secret(&self, key: &str) -> anyhow::Result<()> {
            self.entries.borrow_mut().remove(key);
            Ok(())
        }

        fn load_secret(&self, key: &str) -> anyhow::Result<Option<String>> {
            Ok(self.entries.borrow().get(key).cloned())
        }
    }

    #[test]
    fn save_preserve_and_clear_secret_mutations_track_saved_flag_accurately() {
        let store = MockSecretStore {
            entries: RefCell::new(HashMap::new()),
            fail_save: false,
        };
        let mut saved_ids = std::collections::HashSet::new();

        // Save
        let out = apply_secret_mutation(
            &store,
            "src-1",
            SecretMutation::from_form(Some("s3cr3t".into()), false),
            true,
        )
        .unwrap();
        assert_eq!(out.saved_flag, Some(true));
        assert_eq!(out.hydrated_secret.as_deref(), Some("s3cr3t"));
        apply_saved_password_flag(&mut saved_ids, "src-1", out.saved_flag);
        assert!(saved_ids.contains("src-1"));

        // Preserve with hydration (SQL edit without re-entering password)
        let out = apply_secret_mutation(
            &store,
            "src-1",
            SecretMutation::from_form(None, false),
            true,
        )
        .unwrap();
        assert_eq!(out.saved_flag, None);
        assert_eq!(out.hydrated_secret.as_deref(), Some("s3cr3t"));
        apply_saved_password_flag(&mut saved_ids, "src-1", out.saved_flag);
        assert!(saved_ids.contains("src-1"));

        // Clear
        let out = apply_secret_mutation(
            &store,
            "src-1",
            SecretMutation::from_form(None, true),
            true,
        )
        .unwrap();
        assert_eq!(out.saved_flag, Some(false));
        assert_eq!(out.hydrated_secret, None);
        apply_saved_password_flag(&mut saved_ids, "src-1", out.saved_flag);
        assert!(!saved_ids.contains("src-1"));
        assert!(store.load_secret("src-1").unwrap().is_none());
    }

    #[test]
    fn failed_secret_save_propagates_error_and_never_marks_saved() {
        let store = MockSecretStore {
            entries: RefCell::new(HashMap::new()),
            fail_save: true,
        };
        let mut saved_ids = std::collections::HashSet::new();
        let res = apply_secret_mutation(
            &store,
            "src-err",
            SecretMutation::from_form(Some("s3cr3t".into()), false),
            true,
        );
        assert!(res.is_err());
        assert!(!saved_ids.contains("src-err"));
        // Guard against accidental mutation
        apply_saved_password_flag(&mut saved_ids, "src-err", None);
        assert!(!saved_ids.contains("src-err"));
    }
}
