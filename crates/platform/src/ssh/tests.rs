use super::*;

fn fixture() -> Host {
    Host {
        address: "127.0.0.1".into(),
        user: "test".into(),
        name: "fixture".into(),
        ..Host::default()
    }
}

#[test]
fn config_import_accepts_explicit_aliases_and_skips_dynamic_routes() {
    let config = r#"Host api api-alias
    HostName 192.0.2.8
    User=demo
    Port 2222
    IdentityFile "~/.ssh/key with space"
    ServerAliveInterval 45
    ConnectTimeout 90
Host api
    User overwritten
Host web*
    User other
Host invalid
    Port 70000
Host routed
    ProxyJump user@gateway:2200
Host dynamic
    ProxyCommand echo ignore
Match exec "exit 1"
    User other
Host password
    PreferredAuthentications password
"#;
    let env = ExecutionEnv::Wsl {
        distro: "Example".to_owned(),
    };
    let imported = Import::parse(config, &env);
    assert_eq!(imported.skipped, 5);
    assert_eq!(imported.hosts.len(), 3);
    let h = &imported.hosts[0];
    assert_eq!(h.endpoint(), "demo@192.0.2.8:2222");
    assert_eq!(h.env, env);
    assert_eq!(h.identity, "~/.ssh/key with space");
    assert_eq!(imported.hosts[2].auth, Auth::Password);
    let args = h.arguments().unwrap();
    assert!(
        args.windows(2)
            .any(|pair| pair == ["-i", "~/.ssh/key with space"])
    );
    assert!(
        !args.iter().any(|arg| arg == "-J"
            || arg.contains("ServerAlive")
            || arg.contains("ConnectTimeout"))
    );
    assert!(args.ends_with(&["--".into(), "192.0.2.8".into()]));
    assert!(args.contains(&"-oStrictHostKeyChecking=ask".into()));
}

#[test]
fn malformed_targets_are_rejected_before_spawn() {
    for bad in [
        "",
        "-V",
        "user@server",
        "server:22",
        "a\nb",
        "x;whoami",
        "$(date)",
    ] {
        assert!(
            Host {
                address: bad.into(),
                ..fixture()
            }
            .arguments()
            .is_err()
        );
    }
    assert!(
        Host {
            port: 0,
            ..fixture()
        }
        .validate()
        .is_err()
    );
    assert!(
        Host {
            identity: "~/.ssh/id_rsa.pub".into(),
            ..fixture()
        }
        .validate()
        .is_err()
    );
    assert_eq!(
        Host {
            address: "::1".into(),
            ..fixture()
        }
        .endpoint(),
        "test@[::1]:22"
    );
}

#[test]
fn credentials_are_scoped_and_never_copied_into_arguments_or_duplicates() {
    let key = Uuid::new_v4();
    let host = Host {
        auth: Auth::Password,
        credential: Some(key),
        last_connected: Some(7),
        favorite: true,
        ..fixture()
    };
    let args = host.arguments().unwrap();
    assert!(!args.join(" ").contains(&key.to_string()));
    let copy = host.duplicate();
    assert_ne!(copy.id, host.id);
    assert!(copy.credential.is_none() && !copy.favorite && copy.last_connected.is_none());
    assert!(host.same_login(&copy));
    for different in [
        Host {
            port: 2200,
            ..host.clone()
        },
        Host {
            address: "other".into(),
            ..host.clone()
        },
        Host {
            user: "other".into(),
            ..host.clone()
        },
        Host {
            env: ExecutionEnv::Wsl {
                distro: "demo".into(),
            },
            ..host.clone()
        },
        Host {
            auth: Auth::Agent,
            ..host.clone()
        },
    ] {
        assert!(!host.same_login(&different));
    }
}

#[tokio::test]
async fn probe_distinguishes_ssh_from_wrong_service_and_unavailable_port() {
    use tokio::io::AsyncWriteExt;
    for banner in [b"SSH-2.0-Example\r\n".as_slice(), b"HTTP"] {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let host = Host {
            port: listener.local_addr().unwrap().port(),
            ..fixture()
        };
        let serve = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            stream.write_all(banner).await.unwrap();
        });
        assert_eq!(host.probe().await.is_ok(), banner.starts_with(b"SSH-"));
        serve.await.unwrap();
        assert!(host.probe().await.is_err());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn temporary_password_is_single_use_and_bound_to_the_login() {
    let host = Host {
        auth: Auth::Password,
        ..fixture()
    };
    let runtime = tokio::runtime::Handle::current();
    let password = "local test value";
    let credential = OneTimeCredential::start(&host, password, &runtime).unwrap();
    let reference = credential
        .reference(&host)
        .unwrap()
        .strip_prefix("once:")
        .unwrap();
    let command = host.invocation(Some(&credential)).unwrap();
    assert!(command.askpass_id.as_deref() == Some(credential.reference(&host).unwrap()));
    let args = command.args;
    assert!(args.contains(&"-oNumberOfPasswordPrompts=1".to_owned()));
    assert!(!args.join(" ").contains(password));
    assert!(!args.join(" ").contains(reference));
    assert!(!serde_json::to_string(&host).unwrap().contains(password));
    assert!(host.credential.is_none());
    for other in [
        host.duplicate(),
        Host {
            port: 2222,
            ..host.clone()
        },
        Host {
            credential: Some(Uuid::new_v4()),
            ..host.clone()
        },
    ] {
        assert!(other.invocation(Some(&credential)).is_err());
    }
    let prompt = "test@127.0.0.1's password: ";
    let (port, _) = reference.split_once(':').unwrap();
    let other = format!("{port}:{}", Uuid::new_v4());
    assert!(once::request(&other, prompt).is_err());
    assert!(once::request(reference, "other@127.0.0.1's password:").is_err());
    assert!(once::request(reference, prompt).unwrap().as_str() == password);
    assert!(once::request(reference, prompt).is_err());
    let args = host.arguments().unwrap();
    assert!(args.contains(&"-oPreferredAuthentications=password,keyboard-interactive".to_owned()));
    assert!(!args.contains(&"-oNumberOfPasswordPrompts=1".to_owned()));
}

#[tokio::test]
async fn temporary_credentials_reject_invalid_or_ambiguous_prompts() {
    let runtime = tokio::runtime::Handle::current();
    for host in [
        fixture(), // No explicit private key.
        Host {
            auth: Auth::Agent,
            ..fixture()
        },
        Host {
            auth: Auth::Password,
            credential: Some(Uuid::new_v4()),
            ..fixture()
        },
        Host {
            auth: Auth::Password,
            env: ExecutionEnv::Wsl {
                distro: "Example".into(),
            },
            ..fixture()
        },
    ] {
        assert!(OneTimeCredential::start(&host, "local test value", &runtime).is_err());
    }
    let key = Host {
        identity: "/example/key name".into(),
        ..fixture()
    };
    for invalid in ["", "a\nb", "\0", "\r"] {
        assert!(OneTimeCredential::start(&key, invalid, &runtime).is_err());
    }
    assert_eq!(
        credentials::credential_prompt(&key, "test").unwrap(),
        "Enter passphrase for key '/example/key name':"
    );
}
