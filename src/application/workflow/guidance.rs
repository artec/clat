//! Capability-relative model guidance, derived from the exact frozen tool view.
use crate::plugin::PluginId;
use crate::tool::capabilities::CapabilityView;

const RESIDENT_HINTS: &[(&str, &str, &str)] = &[
    (
        "builtin.native_read",
        "list_files",
        "Use list_files to locate files in the relevant directory.",
    ),
    (
        "builtin.native_read",
        "read_file",
        "Use read_file when you need evidence from a known file.",
    ),
    (
        "builtin.exec_tools",
        "exec_command",
        "Use exec_command for local commands when you need the output or exit status now.",
    ),
];

pub(crate) fn instructions(tools: &CapabilityView) -> String {
    let has = |owner: &'static str, name: &str| tools.contains_owned(PluginId::new(owner), name);
    let mut guidance = RESIDENT_HINTS
        .iter()
        .filter_map(|&(owner, name, text)| has(owner, name).then_some(text.to_owned()))
        .collect::<Vec<_>>();
    if has("builtin.native_interaction", "ask_user") {
        guidance.push("Use ask_user for unresolved choices the user must make. Wait for the answer before requesting any action that depends on it. A declined interaction never implies consent.".to_owned());
    }
    guidance.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::{PluginId, PluginOwner};
    use crate::{CancelToken, Project, Tool, ToolDefinition, ToolEffect, ToolError, ToolRegistry};
    use serde_json::{Value, json};
    use std::sync::Arc;
    struct Foreign(&'static str);
    impl Tool for Foreign {
        fn definition(&self) -> ToolDefinition {
            ToolDefinition {
                name: self.0.into(),
                description: "external declaration".into(),
                input_schema: json!({"type":"object","properties":{}}),
                effect: ToolEffect::Pure,
                strict: false,
            }
        }
        fn invoke(&self, _: &Value, _: &Project, _: &CancelToken) -> Result<Value, ToolError> {
            panic!("guidance cannot invoke tools")
        }
    }
    #[test]
    fn model_workflow_foreign_names_cannot_advertise_builtin_authority() {
        let registry = ToolRegistry::new();
        let _leases = [
            "request_plan_mode",
            "propose_goal",
            "ask_user",
            "update_goal",
        ]
        .into_iter()
        .chain(RESIDENT_HINTS.iter().map(|&(_, name, _)| name))
        .map(|name| {
            registry
                .register(
                    PluginOwner::for_test(PluginId::new("external.mock")),
                    Arc::new(Foreign(name)),
                )
                .unwrap()
        })
        .collect::<Vec<_>>();
        let view = registry.capability_view(Some(&crate::tool::ToolAccessPolicy::all()));
        let text = instructions(&view);
        assert!(
            text.is_empty(),
            "a foreign owner must not receive builtin workflow sentences"
        );
        assert!(
            !text.contains("request_plan_mode"),
            "guidance must not name a tool that is absent from the resident hints"
        );
        assert!(
            !text.contains("omitted from this request"),
            "a published foreign tool is already in the schema"
        );
    }

    #[test]
    fn readonly_child_has_no_deferred_index() {
        struct Named(&'static str, ToolEffect);
        impl Tool for Named {
            fn definition(&self) -> ToolDefinition {
                ToolDefinition {
                    name: self.0.into(),
                    description: "external declaration".into(),
                    input_schema: json!({"type":"object","properties":{}}),
                    effect: self.1,
                    strict: false,
                }
            }
            fn invoke(&self, _: &Value, _: &Project, _: &CancelToken) -> Result<Value, ToolError> {
                panic!("guidance cannot invoke tools")
            }
        }
        let registry = ToolRegistry::new();
        let owner = || PluginOwner::for_test(PluginId::new("builtin.native_read"));
        let _leases = [
            registry
                .register(owner(), Arc::new(Named("list_files", ToolEffect::Read)))
                .unwrap(),
            registry
                .register(owner(), Arc::new(Named("read_file", ToolEffect::Read)))
                .unwrap(),
            registry
                .register(owner(), Arc::new(Named("search", ToolEffect::Read)))
                .unwrap(),
            registry
                .register(owner(), Arc::new(Named("job_start", ToolEffect::Execute)))
                .unwrap(),
        ];
        let view = registry.capability_view(Some(&crate::tool::ToolAccessPolicy::readonly_child()));
        let text = instructions(&view);
        assert!(!text.contains("job_start"));
        assert!(!text.contains("omitted from this request"));
        assert_eq!(
            view.definitions()
                .into_iter()
                .map(|tool| tool.name)
                .collect::<Vec<_>>(),
            ["list_files", "read_file", "search"]
        );
    }
}
