//! Deterministic approval target binding for remote WeChat replies.
//!
//! Assigns each pending `(session_id, request_id)` a monotonic short code (`#1`, `#2`, ...)
//! so concurrent approvals across multiple coding sessions can never be resolved by guesswork.

use std::collections::{HashMap, HashSet};

use aio_agent::{PermissionDecision, PermissionRequest, RpcId};

use super::rpc_id_key;

/// A live pending permission entry synchronized from active `WorkbenchService` sessions.
#[derive(Debug, Clone)]
pub(crate) struct LivePendingApproval {
    pub session_id: String,
    pub session_title: String,
    pub request: PermissionRequest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrackedApproval {
    pub code: u64,
    pub session_title: String,
    pub tool_summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TargetedApprovalReply {
    pub target_code: Option<u64>,
    pub decision: PermissionDecision,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ApprovalLookupOutcome {
    /// No pending permissions exist and no explicit `#code` was targeted; treat message as chat.
    NotApplicable,
    /// Unambiguous target matched a live pending permission.
    Matched {
        code: u64,
        session_id: String,
        session_title: String,
        request: Box<PermissionRequest>,
    },
    /// Multiple live pending approvals exist and the user omitted `#code`.
    Ambiguous(Vec<TrackedApproval>),
    /// User targeted a `#code` that was already resolved or expired.
    ExpiredOrResolved(u64),
    /// User targeted a `#code` that does not exist.
    UnknownCode {
        code: u64,
        live: Vec<TrackedApproval>,
    },
}

/// Maps live pending permission requests to stable monotonic short codes (`#1`, `#2`, ...).
#[derive(Debug, Default)]
pub(crate) struct ApprovalRegistry {
    next_code: u64,
    /// `(session_id, rpc_id_key)` -> monotonic code
    key_to_code: HashMap<(String, String), u64>,
    /// Recently resolved/expired codes kept bounded so duplicate replies get a clear notice.
    completed_codes: HashSet<u64>,
}

impl ApprovalRegistry {
    pub fn new() -> Self {
        Self {
            next_code: 1,
            key_to_code: HashMap::new(),
            completed_codes: HashSet::new(),
        }
    }

    /// Returns the stable short code for `(session_id, request_id)`, allocating a new code if unseen.
    pub fn ensure_code(&mut self, session_id: &str, request_id: &RpcId) -> u64 {
        let key = (session_id.to_owned(), rpc_id_key(request_id));
        if let Some(&code) = self.key_to_code.get(&key) {
            return code;
        }
        let code = self.next_code.max(1);
        self.next_code = code.saturating_add(1);
        self.key_to_code.insert(key, code);
        code
    }

    /// Synchronizes tracked codes against the current live pending permissions across all sessions
    /// and resolves a parsed [`TargetedApprovalReply`] deterministically without ever guessing.
    pub fn resolve(
        &mut self,
        reply: TargetedApprovalReply,
        live_items: &[LivePendingApproval],
    ) -> ApprovalLookupOutcome {
        let live_keys: HashSet<(String, String)> = live_items
            .iter()
            .map(|item| (item.session_id.clone(), rpc_id_key(&item.request.request_id)))
            .collect();

        // Move vanished requests from active map to completed_codes so duplicate/late replies
        // receive a clear "already resolved or expired" response instead of hitting another session.
        self.key_to_code.retain(|key, code| {
            if live_keys.contains(key) {
                true
            } else {
                if self.completed_codes.len() >= 256 {
                    self.completed_codes.clear();
                }
                self.completed_codes.insert(*code);
                false
            }
        });

        let mut tracked: Vec<(TrackedApproval, &LivePendingApproval)> = live_items
            .iter()
            .map(|item| {
                let code = self.ensure_code(&item.session_id, &item.request.request_id);
                let tool_summary = item
                    .request
                    .tool_call
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(item.request.tool_call.name.as_str())
                    .chars()
                    .take(60)
                    .collect();
                (
                    TrackedApproval {
                        code,
                        session_title: item.session_title.clone(),
                        tool_summary,
                    },
                    item,
                )
            })
            .collect();
        tracked.sort_by_key(|(entry, _)| entry.code);

        if let Some(target_code) = reply.target_code {
            if let Some((entry, item)) = tracked.iter().find(|(e, _)| e.code == target_code) {
                return ApprovalLookupOutcome::Matched {
                    code: entry.code,
                    session_id: item.session_id.clone(),
                    session_title: item.session_title.clone(),
                    request: Box::new(item.request.clone()),
                };
            }
            if self.completed_codes.contains(&target_code) {
                return ApprovalLookupOutcome::ExpiredOrResolved(target_code);
            }
            return ApprovalLookupOutcome::UnknownCode {
                code: target_code,
                live: tracked.into_iter().map(|(e, _)| e).collect(),
            };
        }

        match tracked.len() {
            0 => ApprovalLookupOutcome::NotApplicable,
            1 => {
                let (entry, item) = tracked.pop().unwrap();
                ApprovalLookupOutcome::Matched {
                    code: entry.code,
                    session_id: item.session_id.clone(),
                    session_title: item.session_title.clone(),
                    request: Box::new(item.request.clone()),
                }
            }
            _ => ApprovalLookupOutcome::Ambiguous(tracked.into_iter().map(|(e, _)| e).collect()),
        }
    }

    pub fn mark_completed(&mut self, session_id: &str, request_id: &RpcId) {
        let key = (session_id.to_owned(), rpc_id_key(request_id));
        if let Some(code) = self.key_to_code.remove(&key) {
            if self.completed_codes.len() >= 256 {
                self.completed_codes.clear();
            }
            self.completed_codes.insert(code);
        }
    }
}

/// Parses either a bare approval reply (`允许`, `拒绝`, `1`) or an explicit targeted reply
/// (`#2 允许`, `允许 #2`, `#2 1`, `#2 allow`, `2 允许`).
pub(crate) fn parse_targeted_approval_reply(raw: &str) -> Option<TargetedApprovalReply> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Bare single-token reply (e.g. `允许`, `拒绝`, `1`)
    if let Some(decision) = PermissionDecision::parse(trimmed) {
        return Some(TargetedApprovalReply {
            target_code: None,
            decision,
        });
    }

    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.len() != 2 {
        return None;
    }

    // Form A: `#2 允许` / `#2 1` / `2 允许`
    if let Some(code) = parse_approval_code_token(tokens[0], true)
        && let Some(decision) = PermissionDecision::parse(tokens[1])
    {
        // Guard against bare `2 1` being ambiguous unless prefixed with `#`
        if tokens[0].starts_with('#') || !matches!(decision, PermissionDecision::OptionIndex(_)) {
            return Some(TargetedApprovalReply {
                target_code: Some(code),
                decision,
            });
        }
    }

    // Form B: `允许 #2` / `拒绝 #2` / `1 #2`
    if let Some(decision) = PermissionDecision::parse(tokens[0])
        && let Some(code) = parse_approval_code_token(tokens[1], false)
    {
        return Some(TargetedApprovalReply {
            target_code: Some(code),
            decision,
        });
    }

    None
}

fn parse_approval_code_token(token: &str, allow_bare_digits: bool) -> Option<u64> {
    let digits = if let Some(rest) = token.strip_prefix('#').or_else(|| token.strip_prefix('＃')) {
        rest
    } else if allow_bare_digits {
        token
    } else {
        return None;
    };
    if digits.is_empty() || digits.len() > 6 || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let val: u64 = digits.parse().ok()?;
    (val >= 1).then_some(val)
}

pub(crate) fn format_ambiguous_approvals(items: &[TrackedApproval]) -> String {
    let mut lines = vec![format!(
        "⚠️ 当前有 {} 条待审批请求，为避免误批请指定编号回复：",
        items.len()
    )];
    for item in items {
        lines.push(format!(
            "- #{}「{}」· {}",
            item.code, item.session_title, item.tool_summary
        ));
    }
    if let Some(first) = items.first() {
        lines.push(format!(
            "\n请回复例如「#{} 允许」「#{} 拒绝」或「#{} 1」。",
            first.code, first.code, first.code
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use aio_agent::{PermissionOption, ToolCallState};

    use super::*;

    fn sample_live(sid: &str, title: &str, req_id: u64, tool: &str) -> LivePendingApproval {
        LivePendingApproval {
            session_id: sid.to_owned(),
            session_title: title.to_owned(),
            request: PermissionRequest {
                request_id: RpcId::Number(req_id as i64),
                session_id: sid.to_owned(),
                tool_call: ToolCallState {
                    tool_call_id: format!("tc-{req_id}"),
                    name: tool.to_owned(),
                    kind: None,
                    title: Some(tool.to_owned()),
                    status: "running".to_owned(),
                    locations: Vec::new(),
                    raw_input: None,
                    raw_output: None,
                    diff_preview: None,
                },
                options: vec![
                    PermissionOption {
                        option_id: "allow".to_owned(),
                        name: "允许".to_owned(),
                        kind: Some("allow_once".to_owned()),
                    },
                    PermissionOption {
                        option_id: "deny".to_owned(),
                        name: "拒绝".to_owned(),
                        kind: Some("reject_once".to_owned()),
                    },
                ],
            },
        }
    }

    #[test]
    fn parses_bare_and_explicitly_targeted_approval_replies() {
        assert_eq!(
            parse_targeted_approval_reply("允许"),
            Some(TargetedApprovalReply {
                target_code: None,
                decision: PermissionDecision::Allow,
            })
        );
        assert_eq!(
            parse_targeted_approval_reply("#2 拒绝"),
            Some(TargetedApprovalReply {
                target_code: Some(2),
                decision: PermissionDecision::Deny,
            })
        );
        assert_eq!(
            parse_targeted_approval_reply("允许 #3"),
            Some(TargetedApprovalReply {
                target_code: Some(3),
                decision: PermissionDecision::Allow,
            })
        );
        assert_eq!(
            parse_targeted_approval_reply("#2 1"),
            Some(TargetedApprovalReply {
                target_code: Some(2),
                decision: PermissionDecision::OptionIndex(1),
            })
        );
        assert_eq!(parse_targeted_approval_reply("帮我查下日志"), None);
    }

    #[test]
    fn refuses_ambiguous_bare_reply_when_multiple_sessions_wait_and_handles_expiry() {
        let mut reg = ApprovalRegistry::new();
        let a = sample_live("sess-a", "项目A", 10, "cargo test");
        let b = sample_live("sess-b", "项目B", 20, "edit main.rs");

        // Pre-register in notification order
        assert_eq!(reg.ensure_code(&a.session_id, &a.request.request_id), 1);
        assert_eq!(reg.ensure_code(&b.session_id, &b.request.request_id), 2);

        // Bare "允许" with 2 pending approvals MUST return Ambiguous (never guess!)
        let bare = parse_targeted_approval_reply("允许").unwrap();
        match reg.resolve(bare, &[a.clone(), b.clone()]) {
            ApprovalLookupOutcome::Ambiguous(items) => {
                assert_eq!(items.len(), 2);
                assert_eq!(items[0].code, 1);
                assert_eq!(items[1].code, 2);
            }
            other => panic!("expected Ambiguous, got {other:?}"),
        }

        // Explicit "#2 拒绝" targets sess-b specifically
        let target_b = parse_targeted_approval_reply("#2 拒绝").unwrap();
        match reg.resolve(target_b, &[a.clone(), b.clone()]) {
            ApprovalLookupOutcome::Matched {
                code, session_id, ..
            } => {
                assert_eq!(code, 2);
                assert_eq!(session_id, "sess-b");
            }
            other => panic!("expected Matched for sess-b, got {other:?}"),
        }
        reg.mark_completed(&b.session_id, &b.request.request_id);

        // Duplicate reply "#2 拒绝" MUST report ExpiredOrResolved and NOT touch sess-a!
        assert_eq!(
            reg.resolve(target_b, std::slice::from_ref(&a)),
            ApprovalLookupOutcome::ExpiredOrResolved(2)
        );

        // Now only sess-a remains: bare "允许" resolves sess-a cleanly
        match reg.resolve(bare, std::slice::from_ref(&a)) {
            ApprovalLookupOutcome::Matched {
                code, session_id, ..
            } => {
                assert_eq!(code, 1);
                assert_eq!(session_id, "sess-a");
            }
            other => panic!("expected Matched for sess-a, got {other:?}"),
        }
    }
}
