use std::collections::HashSet;

use aio_agent::{AgentProvider, SessionConfigState};
use serde_json::{Value, json};

pub(super) const FULL_ACCESS: &str = "danger-full-access";

#[derive(Default)]
pub(super) struct SessionOptions {
    pub config: SessionConfigState,
    sandbox: Option<Value>,
    restore_sandbox: bool,
    fast_models: HashSet<String>,
}

impl SessionOptions {
    pub fn from_start(response: &Value) -> Self {
        let sandbox = &response["sandbox"];
        let unrestricted = sandbox["type"] == "dangerFullAccess";
        let approval = response["approvalPolicy"].as_str();
        let mode = if unrestricted && approval == Some("never") {
            Some(FULL_ACCESS.into())
        } else {
            approval.map(str::to_owned)
        };
        Self {
            sandbox: (!unrestricted && sandbox.is_object()).then(|| sandbox.clone()),
            restore_sandbox: unrestricted,
            config: SessionConfigState {
                mode,
                fast_mode: match response["serviceTier"].as_str() {
                    Some("priority") => Some(true),
                    Some("default") => Some(false),
                    _ => None,
                },
                model: response["model"].as_str().map(str::to_owned),
                thought_level: response["reasoningEffort"].as_str().map(str::to_owned),
                ..super::Codex.options()
            },
            ..Default::default()
        }
    }

    pub fn read_models(&mut self, models: &[Value]) {
        for model in models {
            if let Some(name) = model["model"].as_str()
                && model["serviceTiers"]
                    .as_array()
                    .is_some_and(|tiers| tiers.iter().any(|t| t["id"] == "priority"))
            {
                self.fast_models.insert(name.to_owned());
            }
        }
    }

    pub fn supports_fast(&self, model: &str) -> bool {
        self.fast_models.contains(model)
    }

    pub fn apply_turn(&mut self, params: &mut Value) {
        let config = &self.config;
        if let Some(model) = &config.model {
            params["model"] = json!(model);
        }
        if let Some(effort) = &config.thought_level {
            params["effort"] = json!(effort);
        }
        if let Some(fast) = config.fast_mode {
            params["serviceTierForTurn"] = json!(if fast { "priority" } else { "default" });
        }
        if let Some(mode) = &config.mode {
            if mode == FULL_ACCESS {
                params["approvalPolicy"] = json!("never");
                params["sandboxPolicy"] = json!({"type":"dangerFullAccess"});
                self.restore_sandbox = true;
            } else {
                params["approvalPolicy"] = json!(mode);
                // App Server carries the sandbox override into later turns.
                if self.restore_sandbox {
                    params["sandboxPolicy"] = self
                        .sandbox
                        .clone()
                        .unwrap_or_else(|| json!({"type":"workspaceWrite","networkAccess":false}));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_access_is_explicit_and_leaving_it_restores_the_initial_sandbox() {
        let sandbox = json!({"type":"readOnly","networkAccess":false});
        let mut options =
            SessionOptions::from_start(&json!({"approvalPolicy":"never","sandbox":sandbox}));
        let mut turn = json!({});
        options.apply_turn(&mut turn);
        assert_eq!(turn, json!({"approvalPolicy":"never"}));
        options.config.mode = Some(FULL_ACCESS.into());
        let mut turn = json!({});
        options.apply_turn(&mut turn);
        assert_eq!(
            turn,
            json!({"approvalPolicy":"never","sandboxPolicy":{"type":"dangerFullAccess"}})
        );
        for mode in ["on-request", "untrusted", "never"] {
            options.config.mode = Some(mode.into());
            let mut turn = json!({});
            options.apply_turn(&mut turn);
            assert_eq!(turn, json!({"approvalPolicy":mode,"sandboxPolicy":sandbox}));
        }
    }

    #[test]
    fn leaving_an_unrestricted_native_session_explicitly_sets_a_workspace_sandbox() {
        let mut options = SessionOptions::from_start(
            &json!({"approvalPolicy":"never","sandbox":{"type":"dangerFullAccess"}}),
        );
        assert_eq!(options.config.mode.as_deref(), Some(FULL_ACCESS));
        options.config.mode = Some("never".into());
        let mut turn = json!({});
        options.apply_turn(&mut turn);
        assert_eq!(
            turn["sandboxPolicy"],
            json!({"type":"workspaceWrite","networkAccess":false})
        );
    }

    #[test]
    fn speed_is_applied_to_turns_only_for_supported_models() {
        let mut options = SessionOptions::default();
        options.read_models(&[
            json!({"model":"a","serviceTiers":[{"id":"priority"}]}),
            json!({"model":"b","serviceTiers":[]}),
        ]);
        assert!(options.supports_fast("a"));
        assert!(!options.supports_fast("b"));
        let mut turn = json!({});
        options.apply_turn(&mut turn);
        assert!(turn.get("serviceTierForTurn").is_none());
        for (enabled, tier) in [(true, "priority"), (false, "default")] {
            options.config.fast_mode = Some(enabled);
            options.apply_turn(&mut turn);
            assert_eq!(turn["serviceTierForTurn"], tier);
            assert!(turn.get("serviceTier").is_none());
        }
    }
}
