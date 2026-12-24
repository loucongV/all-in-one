//! Phase 0 real-workspace verification against an optional local workspace (`AIO_BENCH_WORKSPACE`)
//! and `all-in-one`.
//!
//! Tests gracefully skip if `AIO_BENCH_WORKSPACE` is unset or absent (so CI stays green),
//! while exercising full indexing, searching, syntax highlighting, subproject detection,
//! and live LSP (`rust-analyzer`) locally.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aio_code::ide_core::Pos;
use aio_code::ide_language::LanguageServerConfig;
use aio_code::ide_core::event::ServerStatus;
use aio_code::{
    CodeKernel, CodeLanguage, LspPoolConfig, detect_subproject_root, discover_subprojects,
};
use tempfile::tempdir;

fn bench_workspace_root() -> Option<PathBuf> {
    let raw = std::env::var("AIO_BENCH_WORKSPACE").ok()?;
    let p = PathBuf::from(raw);
    p.is_dir().then_some(p)
}

fn find_first_with_ext(dir: &Path, ext: &str) -> Option<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name();
            let name_s = name.to_string_lossy();
            if name_s.starts_with('.') || matches!(name_s.as_ref(), "target" | "node_modules" | "dist" | "build") {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().and_then(|e| e.to_str()) == Some(ext) {
                return Some(p);
            }
        }
    }
    None
}

fn find_largest_with_ext(dir: &Path, ext: &str, max_bytes: u64) -> Option<(PathBuf, u64)> {
    let mut best: Option<(PathBuf, u64)> = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name();
            let name_s = name.to_string_lossy();
            if name_s.starts_with('.') || matches!(name_s.as_ref(), "target" | "node_modules" | "dist" | "build") {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().and_then(|e| e.to_str()) == Some(ext)
                && let Ok(meta) = entry.metadata()
                && meta.len() <= max_bytes
                && best.as_ref().is_none_or(|(_, sz)| meta.len() > *sz)
            {
                best = Some((p, meta.len()));
            }
        }
    }
    best
}

fn current_rss_kb() -> Option<u64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    status
        .lines()
        .find(|l| l.starts_with("VmRSS:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
}

fn dir_size_bytes(dir: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        if let Ok(entries) = fs::read_dir(&cur) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if let Ok(m) = e.metadata() {
                    total += m.len();
                }
            }
        }
    }
    total
}

fn top_level_entries(dir: &Path) -> BTreeSet<String> {
    fs::read_dir(dir)
        .expect("read dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn real_erp_subprojects_index_search_and_syntax_benchmark() {
    let Some(erp) = bench_workspace_root() else {
        eprintln!("skipping real-workspace benchmark: AIO_BENCH_WORKSPACE not set");
        return;
    };

    let before_entries = top_level_entries(&erp);
    let cache_dir = tempdir().unwrap();
    let rss_before = current_rss_kb().unwrap_or(0);
    let kernel = CodeKernel::new(cache_dir.path().to_path_buf(), LspPoolConfig::default()).unwrap();

    // 1. Subproject discovery & bounded root detection
    let subprojects = discover_subprojects(&erp);
    eprintln!(
        "[ERP] discovered {} subprojects: {:?}",
        subprojects.len(),
        subprojects
            .iter()
            .map(|s| format!("{} ({}, {})", s.display_name, s.language.label(), s.marker))
            .collect::<Vec<_>>()
    );
    assert!(subprojects.len() >= 10, "expected >= 10 subprojects in ERP");

    if let Some(java_file) = find_first_with_ext(&erp.join("workhub-backend"), "java") {
        let detected = detect_subproject_root(&erp, &java_file, CodeLanguage::Java);
        assert_eq!(
            detected,
            fs::canonicalize(erp.join("workhub-backend")).unwrap(),
            "Java file {} should resolve to workhub-backend root",
            java_file.display()
        );
    }
    if let Some(go_file) = find_first_with_ext(&erp.join("workhub-agent"), "go") {
        let detected = detect_subproject_root(&erp, &go_file, CodeLanguage::Go);
        assert_eq!(
            detected,
            fs::canonicalize(erp.join("workhub-agent")).unwrap()
        );
    }
    if let Some(ts_file) = find_first_with_ext(&erp.join("ruijian-erp"), "ts") {
        let detected = detect_subproject_root(&erp, &ts_file, CodeLanguage::TypeScript);
        assert_eq!(
            detected,
            fs::canonicalize(erp.join("ruijian-erp")).unwrap()
        );
    }

    // 2. Cold background indexing (redb persisted strictly inside cache_dir)
    let t_cold = Instant::now();
    let index = kernel.open_index(&erp).unwrap();
    assert!(
        index.wait_idle(Duration::from_secs(60)),
        "cold ERP indexing timed out"
    );
    let cold_ms = t_cold.elapsed().as_millis();
    let status = CodeKernel::index_status(&index);
    let cache_bytes = dir_size_bytes(cache_dir.path());
    let rss_after_index = current_rss_kb().unwrap_or(0);
    eprintln!(
        "[ERP] cold index: {} ms | files={} symbols={} | redb cache={:.2} MiB | RSS={} -> {} MiB",
        cold_ms,
        status.files,
        status.symbols,
        cache_bytes as f64 / (1024.0 * 1024.0),
        rss_before / 1024,
        rss_after_index / 1024
    );
    assert!(status.files > 100);
    assert!(status.symbols > 500);
    assert!(cache_bytes > 0, "expected persisted redb cache in AIO cache dir");

    // 3. Fuzzy file & symbol queries (Double Shift / Ctrl+Shift+N / Ctrl+N)
    let t_file_q = Instant::now();
    let file_hits = CodeKernel::find_files(&index, "pom.xml", 20);
    let file_q_us = t_file_q.elapsed().as_micros();
    let t_sym_q = Instant::now();
    let type_hits = CodeKernel::find_symbols(&index, "Service", true, 20);
    let sym_q_us = t_sym_q.elapsed().as_micros();
    eprintln!(
        "[ERP] find_files('pom.xml'): {} hits in {} us | find_symbols('Service', Types): {} hits in {} us",
        file_hits.len(),
        file_q_us,
        type_hits.len(),
        sym_q_us
    );
    assert!(!file_hits.is_empty());
    assert!(!type_hits.is_empty());

    // 4. Warm reopen against existing redb cache
    drop(index);
    let t_warm = Instant::now();
    let warm_index = kernel.open_index(&erp).unwrap();
    assert!(warm_index.wait_idle(Duration::from_secs(30)));
    let warm_ms = t_warm.elapsed().as_millis();
    eprintln!("[ERP] warm reopen index: {} ms", warm_ms);
    drop(warm_index);

    // 5. Parallel ripgrep Find-in-Files across all 14 repos
    let t_search = Instant::now();
    let (matches, summary) = kernel
        .search_in_files(&erp, "service", vec!["*.java".into(), "*.go".into(), "*.ts".into()], 500)
        .unwrap();
    let search_ms = t_search.elapsed().as_millis();
    eprintln!(
        "[ERP] search_in_files('service', *.java/*.go/*.ts): {} files, {} matches in {} ms (limit_hit={})",
        matches.len(),
        summary.matches,
        search_ms,
        summary.limit_hit
    );
    assert!(!matches.is_empty());

    // 6. Real large-file highlight + fold + outline + smart expand selection timings
    for (subdir, ext) in [
        ("workhub-backend", "java"),
        ("workhub-agent", "go"),
        ("ruijian-erp", "ts"),
    ] {
        let target_dir = erp.join(subdir);
        if let Some((path, size)) = find_largest_with_ext(&target_dir, ext, 512 * 1024)
            && let Ok(text) = fs::read_to_string(&path)
        {
            let lang = kernel.detect_language(&path, text.lines().next());
            let t0 = Instant::now();
            let spans = kernel.highlight_document(&lang, &text);
            let hl_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let t1 = Instant::now();
            let folds = kernel.folding_ranges(&lang, &text);
            let outline = kernel.outline(&lang, &text);
            let sel = kernel.selection_ranges(&lang, &text, text.len() / 2);
            let ast_ms = t1.elapsed().as_secs_f64() * 1000.0;
            eprintln!(
                "[ERP] large {ext} file ({:.1} KiB, {} lines): highlight={} spans ({:.2} ms) | folds={} outline={} sel={} ({:.2} ms)",
                size as f64 / 1024.0,
                text.lines().count(),
                spans.len(),
                hl_ms,
                folds.len(),
                outline.len(),
                sel.len(),
                ast_ms
            );
            assert!(!spans.is_empty());
        }
    }

    // 7. Zero pollution assertion: ERP top-level directory untouched
    let after_entries = top_level_entries(&erp);
    assert_eq!(
        before_entries, after_entries,
        "opening and indexing ERP must never create files inside the workspace"
    );
}

const FAKE_STDIO_LSP_PY: &str = r#"
import json, sys

opened_uri = None

def send(msg):
    body = json.dumps(msg).encode("utf-8")
    sys.stdout.buffer.write(f"Content-Length: {len(body)}\r\n\r\n".encode("ascii") + body)
    sys.stdout.buffer.flush()

def recv():
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        k, _, v = line.decode("ascii", "replace").partition(":")
        headers[k.strip().lower()] = v.strip()
    length = int(headers.get("content-length", "0"))
    if length <= 0:
        return None
    return json.loads(sys.stdin.buffer.read(length).decode("utf-8"))

while True:
    msg = recv()
    if msg is None:
        break
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "capabilities": {
                    "textDocumentSync": 1,
                    "definitionProvider": True,
                    "hoverProvider": True,
                    "documentSymbolProvider": True
                }
            }
        })
    elif method == "textDocument/didOpen":
        opened_uri = msg["params"]["textDocument"]["uri"]
    elif method == "textDocument/documentSymbol":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": [{
                "name": "OrderService",
                "kind": 5,
                "range": {"start": {"line": 0, "character": 0}, "end": {"line": 3, "character": 1}},
                "selectionRange": {"start": {"line": 0, "character": 13}, "end": {"line": 0, "character": 25}},
                "children": []
            }]
        })
    elif method == "textDocument/definition":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "uri": opened_uri,
                "range": {"start": {"line": 0, "character": 13}, "end": {"line": 0, "character": 25}}
            }
        })
    elif method == "textDocument/hover":
        send({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "contents": {"kind": "markdown", "value": "```java\nclass OrderService\n```"}
            }
        })
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": req_id, "result": None})
    elif method == "exit":
        break
"#;

#[tokio::test]
async fn ide_lsp_stdio_roundtrip_and_missing_binary_handling() {
    let project = tempdir().unwrap();
    let backend = project.path().join("workhub-backend");
    fs::create_dir_all(backend.join("src/main/java")).unwrap();
    fs::write(backend.join("pom.xml"), "<project/>").unwrap();
    let java_file = backend.join("src/main/java/OrderService.java");
    let text = "public class OrderService {\n    OrderService self;\n}\n";
    fs::write(&java_file, text).unwrap();

    let lsp_script = project.path().join("fake_lsp.py");
    fs::write(&lsp_script, FAKE_STDIO_LSP_PY).unwrap();
    let script_arg = lsp_script.to_string_lossy().into_owned();

    let cache_dir = tempdir().unwrap();
    let kernel = CodeKernel::new(cache_dir.path().to_path_buf(), LspPoolConfig::default()).unwrap();
    // Inject a custom Java LSP (exact same seam we will use for `java-support-lite` vs `jdtls`)
    kernel.lsp_pool().set_servers_hook(Arc::new(move |lang, defaults| {
        if lang.as_str() == "java" {
            let mut cfg: LanguageServerConfig = serde_json::from_value(serde_json::json!({
                "name": "fake-java-lsp",
                "command": "python3",
                "args": ["-u", script_arg],
            }))
            .expect("parse custom LanguageServerConfig");
            cfg.root_markers = vec!["pom.xml".into()];
            vec![cfg]
        } else {
            defaults.to_vec()
        }
    }));

    let t_open = Instant::now();
    let opened = kernel.lsp_pool().open_file(project.path(), &java_file, text).await;
    assert_eq!(opened.subproject.root, fs::canonicalize(&backend).unwrap());
    assert_eq!(opened.subproject.language, CodeLanguage::Java);

    // 1. Document symbols
    let mut symbols = None;
    for _ in 0..20 {
        if let Ok(Some(items)) = kernel.lsp_pool().document_symbols(&opened).await
            && !items.is_empty()
        {
            symbols = Some(items);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let symbols = symbols.expect("expected document_symbols from stdio LSP");
    assert_eq!(symbols[0].name, "OrderService");

    // 2. Go to definition
    let defs = kernel
        .lsp_pool()
        .goto_definition(&opened, Pos::new(1, 6))
        .await
        .expect("goto_definition");
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0].range.start, Pos::new(0, 13));

    // 3. Hover
    let hover = kernel
        .lsp_pool()
        .hover(&opened, Pos::new(1, 6))
        .await
        .expect("hover")
        .expect("hover payload");
    assert!(hover.contents.value.contains("OrderService"));
    eprintln!(
        "[LSP stdio roundtrip] initialize + symbols + definition + hover succeeded in {} ms",
        t_open.elapsed().as_millis()
    );

    // 4. Failure path: missing LSP binary reports Missing cleanly instead of hanging/panicking
    let missing_proj = tempdir().unwrap();
    let missing_file = missing_proj.path().join("main.go");
    fs::write(missing_proj.path().join("go.mod"), "module demo\n").unwrap();
    fs::write(&missing_file, "package main\nfunc main() {}\n").unwrap();
    let missing_kernel =
        CodeKernel::new(cache_dir.path().to_path_buf(), LspPoolConfig::default()).unwrap();
    missing_kernel
        .lsp_pool()
        .set_servers_hook(Arc::new(|lang, defaults| {
            if lang.as_str() == "go" {
                let cfg: LanguageServerConfig = serde_json::from_value(serde_json::json!({
                    "name": "missing-gopls",
                    "command": "aio-definitely-nonexistent-lsp-binary",
                    "args": [],
                }))
                .unwrap();
                vec![cfg]
            } else {
                defaults.to_vec()
            }
        }));
    let _ = missing_kernel
        .lsp_pool()
        .open_file(missing_proj.path(), &missing_file, "package main\n")
        .await;
    let mut status = ServerStatus::Starting;
    for _ in 0..80 {
        let active = missing_kernel.lsp_pool().active_entries().await;
        if active.len() == 1 && active[0].servers[0].status == ServerStatus::Missing {
            status = active[0].servers[0].status;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(status, ServerStatus::Missing);

    // 5. Clean shutdown
    kernel.lsp_pool().shutdown_all().await;
    missing_kernel.lsp_pool().shutdown_all().await;
    assert!(kernel.lsp_pool().active_entries().await.is_empty());
}
