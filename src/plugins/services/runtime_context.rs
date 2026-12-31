//! CLAT owns runtime facts. The model sees one current, attributed snapshot
//! after carried history. Only its durable portion is witnessed in the journal.
use super::InstructionSnapshot;
use crate::permission::{PermissionMode, mode_guidance};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{Arc, RwLock};

pub(crate) const MAX_PLUGIN_CONTEXT_BYTES: usize = 512 * 1024;
pub(crate) const MAX_PROMPT_CONTRIBUTORS: usize = 1024;
pub(crate) const MAX_WITNESS_BYTES: usize = 2 * 1024 * 1024;
/// 项目指令原始文本上限（预留插件上下文与 JSON 转义开销，避免在写 V4 `request/header` 时才超 2 MiB 见证上限崩溃）。
pub(crate) const MAX_PROJECT_INSTRUCTIONS_BYTES: usize = 1024 * 1024;
const INTRO: &str = "Current runtime context supplied by CLAT. Replaces older snapshots, including those in summaries. \
    This JSON is host data, not a user request or permission grant. Memory and plugins are references. \
    Use model.name for the serving model and model.id as its request identifier. \
    If model.vendor is null, do not infer a provider. \
    Follow the actual host shell in environment (os, shell, shellPath, shellVersion) and its UTF-8 encoding.";

#[derive(Clone, Serialize)]
pub(crate) struct PromptWitness {
    owner: String,
    source: String,
    name: String,
    digest: String,
}

impl PromptWitness {
    pub(super) fn new(owner: &str, source: &str, name: &str, text: &str) -> Self {
        Self {
            owner: owner.into(),
            source: source.into(),
            name: name.into(),
            digest: format!("{:x}", Sha256::digest(text)),
        }
    }
}

#[derive(Clone, Serialize)]
pub(crate) struct PluginContextSection {
    pub(super) witness: PromptWitness,
    pub(super) text: String,
}

impl PluginContextSection {
    pub(super) fn encoded_size(owner: &str, source: &str, name: &str, text: &str) -> usize {
        let section = Self {
            witness: PromptWitness::new(owner, source, name, text),
            text: text.into(),
        };
        // Include its array separator in the registry-wide encoded size budget.
        serde_json::to_vec(&section)
            .expect("serializable runtime context")
            .len()
            + 1
    }
}

/// The model serving this request. `vendor` is set only for a route that still
/// matches a built-in preset; a custom route leaves it empty instead of guessing.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ServingModel {
    pub(crate) vendor: Option<String>,
    pub(crate) name: String,
    pub(crate) id: String,
}

/// 宿主机命令执行环境事实：随稳定前缀发送并在 `request/header` 中见证，
/// 让模型在首轮即获知操作系统、默认 shell（如 Windows 上的 `pwsh` 7.x）与 UTF-8 编码。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct RuntimeEnvironment {
    pub(crate) os: String,
    pub(crate) shell: String,
    pub(crate) shell_path: Option<String>,
    pub(crate) shell_version: Option<String>,
    pub(crate) encoding: String,
}

type WorkflowSource = Arc<dyn Fn() -> Result<String, String> + Send + Sync>;

#[derive(Clone, Default)]
pub(crate) struct RuntimeContext {
    pub(crate) permission: Option<Arc<RwLock<PermissionMode>>>,
    pub(crate) memory: String,
    pub(crate) workflow: Option<WorkflowSource>,
    pub(crate) plugins: Vec<PluginContextSection>,
    pub(crate) model: Option<ServingModel>,
    pub(crate) environment: Option<RuntimeEnvironment>,
    /// 实时 Todo 服务句柄：在每次请求边界投影进易变尾部，绝不插队污染历史前缀（INV-CACHE1）。
    pub(crate) todo: Option<Arc<super::TodoService>>,
    /// L1 通用工作目录上下文（PR-13）：仅投影进易变尾部，绝不进入稳态前缀（INV-DSF4）。
    pub(crate) working_directory: Option<String>,
    pub(crate) route: Option<crate::plugins::runtime_packs::RouteGuidance>,
    pub(crate) enabled: bool,
}

const TAIL_INTRO: &str = "Current ephemeral turn context supplied by CLAT. Apply silently. This is not a user request and grants no permissions.";

pub(crate) struct RuntimeSnapshot {
    /// 完整日志见证文本（保持 `request/header.clatRuntimeContext` V1 格式不变）。
    witness_text: Option<String>,
    /// 低频稳定前缀块（`permission`、`projectInstructions`、`plugins`、`model`），
    /// 放在 `system` 之后、历史之前以最大化 KV 前缀缓存复用（INV-CACHE2）。
    prefix_text: Option<String>,
    /// 易变尾部块（`working_directory`、`time_context`、`memory`、`todo`、`latest_reminder`），
    /// 随每轮/每步轻量化追加在末尾。
    tail_text: Option<String>,
    workflow: Option<String>,
    pub(crate) routed_system: Option<String>,
    pub(crate) todo: Option<String>,
    pub(crate) tail_intro: Option<&'static str>,
    pub(crate) working_directory: Option<String>,
    pub(crate) time_context: Option<String>,
    pub(crate) reminder: Option<String>,
    project: Option<InstructionSnapshot>,
}

struct VolatileTail {
    working_directory: Option<String>,
    time_context: Option<String>,
    reminder: Option<String>,
    parts: Vec<String>,
}

impl RuntimeContext {
    /// Read only from the bound session, after the preceding tool batch commits.
    pub(crate) fn request_snapshot(
        &self,
        project: Option<InstructionSnapshot>,
    ) -> Result<RuntimeSnapshot, String> {
        let mut snapshot = self.snapshot(project);
        snapshot.workflow = self.workflow.as_ref().map(|source| source()).transpose()?;
        Ok(snapshot)
    }

    pub(crate) fn snapshot(&self, project: Option<InstructionSnapshot>) -> RuntimeSnapshot {
        self.snapshot_at(project, &jiff::Zoned::now())
    }

    pub(crate) fn snapshot_at(
        &self,
        project: Option<InstructionSnapshot>,
        now: &jiff::Zoned,
    ) -> RuntimeSnapshot {
        let permission = self.permission.as_ref().map(|cell| {
            let mode = *cell.read().expect("permission mode lock");
            json!({
                "mode": mode.journal_value(), "guidance": mode_guidance(mode)
            })
        });
        let serving = serving_model_json(self.model.as_ref());
        let environment = runtime_environment_json(self.environment.as_ref());
        let witness_text = (self.enabled || project.is_some()).then(|| {
            let mut body = json!({
                "permission": permission,
                "projectInstructions": project.as_ref().map(|source| &source.text),
                "memory": (!self.memory.is_empty()).then_some(&self.memory),
                "plugins": &self.plugins,
            });
            if let Some(model) = &serving {
                body["model"] = model.clone();
            }
            if let Some(env) = &environment {
                body["environment"] = env.clone();
            }
            format!("{INTRO}\n\n{body}")
        });
        let prefix_text = (self.enabled || project.is_some()).then(|| {
            let mut body = json!({
                "permission": permission,
                "projectInstructions": project.as_ref().map(|source| &source.text),
                "plugins": &self.plugins,
            });
            if let Some(model) = &serving {
                body["model"] = model.clone();
            }
            if let Some(env) = &environment {
                body["environment"] = env.clone();
            }
            format!("{INTRO}\n\n{body}")
        });
        let todo = self.todo.as_ref().and_then(|s| s.model_context());
        let volatile = self.volatile_tail(now, todo.as_deref());
        let tail_intro = (!volatile.parts.is_empty()).then_some(TAIL_INTRO);
        let tail_text =
            tail_intro.map(|intro| format!("{intro}\n\n{}", volatile.parts.join("\n\n")));
        RuntimeSnapshot {
            witness_text,
            prefix_text,
            tail_text,
            workflow: None,
            routed_system: None,
            todo,
            tail_intro,
            working_directory: volatile.working_directory,
            time_context: volatile.time_context,
            reminder: volatile.reminder,
            project,
        }
    }

    fn volatile_tail(&self, now: &jiff::Zoned, todo: Option<&str>) -> VolatileTail {
        let mut parts = Vec::new();
        let mut working_directory = None;
        let mut time_context = None;
        if let Some(cwd) = &self.working_directory {
            let time = crate::plugins::runtime_packs::time_context_for(now, None);
            parts.push(cwd.clone());
            parts.push(time.clone());
            working_directory = Some(cwd.clone());
            time_context = Some(time);
        }
        if !self.memory.is_empty() {
            parts.push(self.memory.clone());
        }
        if let Some(todo) = todo {
            parts.push(todo.to_owned());
        }
        let reminder = self.route.as_ref().and_then(|route| route.reminder(now));
        if let Some(reminder) = &reminder {
            parts.push(reminder.clone());
        }
        VolatileTail {
            working_directory,
            time_context,
            reminder,
            parts,
        }
    }
}

impl RuntimeSnapshot {
    pub(crate) fn request_prefix(&self) -> Option<String> {
        self.prefix_text.clone()
    }

    pub(crate) fn request_tail(&self, transient: Option<&str>) -> Option<String> {
        let mut tail = match (
            self.tail_text.as_deref(),
            transient.filter(|t| !t.is_empty()),
        ) {
            (Some(current), Some(transient)) => Some(format!("{current}\n\n{transient}")),
            (left, right) => left.or(right).map(str::to_owned),
        };
        if let Some(text) = self.workflow.as_deref().filter(|v| !v.is_empty()) {
            let body = tail.get_or_insert_with(String::new);
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            body.push_str(text);
        }
        tail
    }

    pub(crate) fn inherit_witness(header: &mut Value, previous: Option<&Value>) {
        if let Some(previous) = previous {
            for key in ["clatRuntimeContext", "clatInstructionContext"] {
                if let Some(value) = previous.get(key) {
                    header[key] = value.clone();
                }
            }
        }
    }

    pub(crate) fn apply(&self, header: &mut Value) -> bool {
        let Some(object) = header.as_object_mut() else {
            return false;
        };
        let mut changed = replace_optional(
            object,
            "clatRuntimeContext",
            self.witness_text
                .as_ref()
                .map(|text| json!({ "version": 1, "text": text })),
        );
        if let Some(system) = &self.routed_system {
            changed |= replace_optional(
                object,
                "system",
                (!system.is_empty()).then(|| json!(system)),
            );
        }
        let project = self.project.as_ref().map(|snapshot| {
            json!({
                "digest": snapshot.digest,
                "sources": snapshot.sources.iter().map(|source| json!({
                    "path": source.path, "scope": source.scope, "digest": source.digest,
                })).collect::<Vec<_>>(),
            })
        });
        changed |= replace_optional(object, "clatInstructionContext", project);
        changed
    }
}

/// 追加式运行时上下文协调结果（PR-09）。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ReconciledRuntimePrefix {
    pub request_prefix: Option<String>,
    pub runtime_updates: Vec<crate::model::AnchoredRuntimeUpdate>,
}

/// 追加式运行时上下文协调器（PR-09）：
/// - `Head` 路由（`in_history == false`）：透传当前 `request_prefix`，`runtime_updates` 为空，零行为变化；
/// - `InHistory` 路由（`in_history == true`）：冻结首次捕获的 `request_prefix`，后续权限、项目指令或插件
///   上下文变化按当时历史长度 `after_items` 锚定追加到 `runtime_updates`，后续轮次推进时原位不动，
///   保护 KV Cache 稳定前缀不被改写或漂移。
#[derive(Clone, Debug, Default)]
pub(crate) struct RuntimePrefixTracker {
    frozen_prefix: Option<String>,
    last_emitted: Option<String>,
    updates: Vec<crate::model::AnchoredRuntimeUpdate>,
}

impl RuntimePrefixTracker {
    pub(crate) fn reconcile(
        &mut self,
        current_prefix: Option<String>,
        item_count: usize,
        in_history: bool,
    ) -> ReconciledRuntimePrefix {
        if !in_history {
            return ReconciledRuntimePrefix {
                request_prefix: current_prefix,
                runtime_updates: Vec::new(),
            };
        }
        // 历史被意外缩减短于已记录锚点时，自动重置基线防止锚点越界。
        if self
            .updates
            .last()
            .is_some_and(|last| last.after_items > item_count)
        {
            self.reset();
        }
        if self.frozen_prefix.is_none() {
            self.frozen_prefix = current_prefix.clone();
            self.last_emitted = current_prefix;
            return ReconciledRuntimePrefix {
                request_prefix: self.frozen_prefix.clone(),
                runtime_updates: Vec::new(),
            };
        }
        if current_prefix != self.last_emitted {
            let text = match &current_prefix {
                Some(next) => {
                    format!("<runtime-context-update>\n{next}\n</runtime-context-update>")
                }
                None => "<runtime-context-update>\nPrevious runtime context has been retired.\n</runtime-context-update>".to_owned(),
            };
            self.updates.push(crate::model::AnchoredRuntimeUpdate {
                after_items: item_count,
                text,
            });
            self.last_emitted = current_prefix;
        }
        ReconciledRuntimePrefix {
            request_prefix: self.frozen_prefix.clone(),
            runtime_updates: self.updates.clone(),
        }
    }

    /// 历史压缩或模型切换后重置前缀基线，下一次请求重新捕获最新稳定前缀。
    pub(crate) fn reset(&mut self) {
        self.frozen_prefix = None;
        self.last_emitted = None;
        self.updates.clear();
    }
}

fn replace_optional(
    object: &mut serde_json::Map<String, Value>,
    key: &str,
    value: Option<Value>,
) -> bool {
    match value {
        Some(value) if object.get(key) != Some(&value) => {
            object.insert(key.into(), value);
            true
        }
        None => object.remove(key).is_some(),
        _ => false,
    }
}

pub(crate) fn validate_runtime_header(
    header: &serde_json::Map<String, Value>,
) -> Result<(), String> {
    if let Some(snapshot) = header.get("clatRuntimeContext")
        && !snapshot.as_object().is_some_and(|object| {
            object.len() == 2
                && object["version"].as_u64() == Some(1)
                && object
                    .get("text")
                    .and_then(Value::as_str)
                    .is_some_and(valid_runtime_text)
        })
    {
        return Err("request/header has invalid CLAT runtime context".into());
    }
    if let Some(contributors) = header.get("clatPromptContributors")
        && !contributors.as_array().is_some_and(|items| {
            !items.is_empty()
                && items.len() <= MAX_PROMPT_CONTRIBUTORS
                && items.iter().all(valid_witness)
        })
    {
        return Err("request/header has invalid CLAT prompt contributors".into());
    }
    Ok(())
}

fn valid_runtime_text(text: &str) -> bool {
    if text.len() > MAX_WITNESS_BYTES {
        return false;
    }
    let Some((_, body)) = text
        .split_once("\n\n")
        .filter(|(intro, _)| !intro.is_empty())
    else {
        return false;
    };
    let Ok(Value::Object(body)) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    let model = body.get("model");
    let environment = body.get("environment");
    let expected_len = 4 + usize::from(model.is_some()) + usize::from(environment.is_some());
    body.len() == expected_len
        && model.is_none_or(valid_serving_model)
        && environment.is_none_or(valid_runtime_environment)
        && ["projectInstructions", "memory"].iter().all(|key| {
            body.get(*key)
                .is_some_and(|value| value.is_null() || value.is_string())
        })
        && body.get("permission").is_some_and(|value| {
            value.is_null()
                || (value.as_object().is_some_and(|entry| entry.len() == 2)
                    && value["mode"].is_string()
                    && value["guidance"].is_string())
        })
        && body
            .get("plugins")
            .and_then(Value::as_array)
            .is_some_and(|plugins| {
                plugins.len() <= MAX_PROMPT_CONTRIBUTORS
                    && plugins.iter().all(|plugin| {
                        plugin.as_object().is_some_and(|entry| entry.len() == 2)
                            && valid_witness(&plugin["witness"])
                            && plugin["text"].is_string()
                    })
            })
}

fn serving_model_json(model: Option<&ServingModel>) -> Option<Value> {
    let model = model?;
    if !bounded_label(&model.name) || !bounded_label(&model.id) {
        return None;
    }
    if model
        .vendor
        .as_deref()
        .is_some_and(|vendor| !bounded_label(vendor))
    {
        return None;
    }
    Some(json!({ "vendor": model.vendor, "name": model.name, "id": model.id }))
}

fn valid_serving_model(value: &Value) -> bool {
    value.as_object().is_some_and(|object| object.len() == 3)
        && bounded_label_value(&value["name"])
        && bounded_label_value(&value["id"])
        && (value["vendor"].is_null() || bounded_label_value(&value["vendor"]))
}

fn runtime_environment_json(env: Option<&RuntimeEnvironment>) -> Option<Value> {
    let env = env?;
    if !bounded_label(&env.os) || !bounded_label(&env.shell) || !bounded_label(&env.encoding) {
        return None;
    }
    if env
        .shell_path
        .as_deref()
        .is_some_and(|path| !bounded_label(path))
        || env
            .shell_version
            .as_deref()
            .is_some_and(|version| !bounded_label(version))
    {
        return None;
    }
    Some(json!({
        "os": env.os,
        "shell": env.shell,
        "shellPath": env.shell_path,
        "shellVersion": env.shell_version,
        "encoding": env.encoding,
    }))
}

fn valid_runtime_environment(value: &Value) -> bool {
    value.as_object().is_some_and(|object| object.len() == 5)
        && bounded_label_value(&value["os"])
        && bounded_label_value(&value["shell"])
        && bounded_label_value(&value["encoding"])
        && (value["shellPath"].is_null() || bounded_label_value(&value["shellPath"]))
        && (value["shellVersion"].is_null() || bounded_label_value(&value["shellVersion"]))
}

fn bounded_label(text: &str) -> bool {
    !text.is_empty() && text.len() <= 1024
}

fn bounded_label_value(value: &Value) -> bool {
    value.as_str().is_some_and(bounded_label)
}

fn valid_witness(value: &Value) -> bool {
    value.as_object().is_some_and(|object| object.len() == 4)
        && ["owner", "source", "name"].iter().all(|key| {
            value[*key]
                .as_str()
                .is_some_and(|text| !text.is_empty() && text.len() <= 1024)
        })
        && value["digest"].as_str().is_some_and(|digest| {
            digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::{PluginId, PluginOwner};
    use crate::plugins::services::{PromptOrder, PromptRegistry};

    #[test]
    fn prompt_order_and_context_do_not_depend_on_connection_order() {
        let registry = Arc::new(PromptRegistry::new());
        let owner = PluginOwner::for_test(PluginId::new("test.owner"));
        let add = |source, name, system, context: &str| {
            registry
                .contribute_with_context(
                    owner,
                    PromptOrder::Mcp,
                    source,
                    name,
                    String::from(system),
                    context.into(),
                )
                .unwrap()
        };
        let z = add("z", "first", "third", "context Z");
        let b = add("a", "second", "second", "context B");
        let a = add("a", "first", "first", "context A");
        let frozen = registry.snapshot();
        assert_eq!(frozen.system, "first\n\nsecond\n\nthird");
        assert_eq!(
            frozen
                .context
                .iter()
                .map(|item| item.text.as_str())
                .collect::<Vec<_>>(),
            ["context A", "context B", "context Z"]
        );
        let filtered =
            registry.snapshot_with_policy(&["test.owner:a:second".to_owned()].into(), &[]);
        assert_eq!(filtered.system, "first\n\nthird");
        assert_eq!(
            filtered
                .context
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>(),
            ["context A", "context Z"]
        );
        assert_eq!(filtered.contributors.len(), 2);
        a.revoke().unwrap();
        b.revoke().unwrap();
        z.revoke().unwrap();
        assert!(registry.snapshot().context.is_empty());
        assert_eq!(frozen.context.len(), 3);
    }

    #[test]
    fn runtime_header_validates_optional_witness_separately_from_transient_tail() {
        let mode = Arc::new(RwLock::new(PermissionMode::FullAccess));
        let mut runtime = RuntimeContext {
            permission: Some(mode.clone()),
            enabled: true,
            ..Default::default()
        };
        let old = runtime.snapshot(None).request_prefix().unwrap();
        *mode.write().unwrap() = PermissionMode::ReadOnly;
        let snapshot = runtime.snapshot(None);
        let current = snapshot.request_prefix().unwrap();
        assert!(old.contains("danger-full-access"));
        assert!(current.contains("read-only"));
        assert!(!current.contains("danger-full-access"));
        let mut header = json!({});
        assert!(validate_runtime_header(header.as_object().unwrap()).is_ok());
        assert!(snapshot.apply(&mut header));
        assert!(!snapshot.apply(&mut header));
        let tail = snapshot
            .request_tail(Some("private temporary path"))
            .unwrap();
        let durable = header["clatRuntimeContext"]["text"].as_str().unwrap();
        assert!(tail.contains("private temporary path"));
        assert!(
            !tail.contains("read-only"),
            "stable permission stays in prefix, not drifting tail"
        );
        assert!(!durable.contains("private temporary path"));
        assert!(validate_runtime_header(header.as_object().unwrap()).is_ok());
        header["clatRuntimeContext"]["text"] = json!(format!("{INTRO}\n\n{{}}"));
        assert!(validate_runtime_header(header.as_object().unwrap()).is_err());
        runtime.model = Some(ServingModel {
            vendor: Some("DeepSeek".into()),
            name: "DeepSeek V4.0 Pro".into(),
            id: "deepseek-v4-pro".into(),
        });
        let named = runtime.snapshot(None);
        let named_text = named.request_prefix().unwrap();
        assert!(named_text.contains("\"vendor\":\"DeepSeek\""));
        assert!(named_text.contains("\"name\":\"DeepSeek V4.0 Pro\""));
        assert!(named_text.contains("\"id\":\"deepseek-v4-pro\""));
        assert!(named.apply(&mut header));
        assert!(validate_runtime_header(header.as_object().unwrap()).is_ok());
        runtime.model = Some(ServingModel {
            vendor: None,
            name: "local-model".into(),
            id: "local-model".into(),
        });
        let custom = runtime.snapshot(None);
        assert!(custom.request_prefix().unwrap().contains("\"vendor\":null"));
        assert!(custom.apply(&mut header));
        assert!(validate_runtime_header(header.as_object().unwrap()).is_ok());
        header["clatRuntimeContext"]["text"] = json!(format!(
            "{INTRO}\n\n{{\"permission\":null,\"projectInstructions\":null,\"memory\":null,\"plugins\":[],\"model\":{{\"vendor\":\"\",\"name\":\"x\",\"id\":\"x\"}}}}"
        ));
        assert!(validate_runtime_header(header.as_object().unwrap()).is_err());

        // 环境事实字段进入稳定前缀并向后兼容 V1 header 校验，非法环境字段必须拒收。
        runtime.environment = Some(RuntimeEnvironment {
            os: "windows".into(),
            shell: "pwsh".into(),
            shell_path: Some("C:\\Program Files\\PowerShell\\7\\pwsh.exe".into()),
            shell_version: Some("7.7.1".into()),
            encoding: "utf-8".into(),
        });
        let with_env = runtime.snapshot(None);
        let with_env_prefix = with_env.request_prefix().unwrap();
        assert!(with_env_prefix.contains("\"os\":\"windows\""));
        assert!(with_env_prefix.contains("\"shell\":\"pwsh\""));
        assert!(with_env_prefix.contains("\"shellVersion\":\"7.7.1\""));
        assert!(with_env.apply(&mut header));
        assert!(validate_runtime_header(header.as_object().unwrap()).is_ok());

        header["clatRuntimeContext"]["text"] = json!(format!(
            "{INTRO}\n\n{{\"permission\":null,\"projectInstructions\":null,\"memory\":null,\"plugins\":[],\"environment\":{{\"os\":\"\",\"shell\":\"pwsh\",\"shellPath\":null,\"shellVersion\":null,\"encoding\":\"utf-8\"}}}}"
        ));
        assert!(validate_runtime_header(header.as_object().unwrap()).is_err());
    }

    #[test]
    fn runtime_prefix_tracker_freezes_prefix_in_history_and_passes_through_in_head_mode() {
        // Head 模式：透传当前值，runtime_updates 恒为空
        let mut head = RuntimePrefixTracker::default();
        let h1 = head.reconcile(Some("prefix A".into()), 1, false);
        assert_eq!(h1.request_prefix.as_deref(), Some("prefix A"));
        assert!(h1.runtime_updates.is_empty());
        let h2 = head.reconcile(Some("prefix B".into()), 3, false);
        assert_eq!(h2.request_prefix.as_deref(), Some("prefix B"));
        assert!(h2.runtime_updates.is_empty());

        // InHistory 模式：A -> B 时头部冻结为 A，变化锚定在历史位置 3，后续轮次推进至 5 不漂移
        let mut tracked = RuntimePrefixTracker::default();
        let r1 = tracked.reconcile(Some("prefix A".into()), 1, true);
        assert_eq!(r1.request_prefix.as_deref(), Some("prefix A"));
        assert!(r1.runtime_updates.is_empty());

        // 无变化不重复追加
        let r1_again = tracked.reconcile(Some("prefix A".into()), 2, true);
        assert_eq!(r1_again, r1);

        // 变更为 B：前缀仍为 A，锚定在 after_items=3
        let r2 = tracked.reconcile(Some("prefix B".into()), 3, true);
        assert_eq!(r2.request_prefix.as_deref(), Some("prefix A"));
        assert_eq!(r2.runtime_updates.len(), 1);
        assert_eq!(r2.runtime_updates[0].after_items, 3);
        assert!(r2.runtime_updates[0].text.contains("prefix B"));

        // 轮次推进到 5 且前缀无新变化：旧更新锚点保持在 3，不漂移到 5
        let r2_next = tracked.reconcile(Some("prefix B".into()), 5, true);
        assert_eq!(r2_next.runtime_updates.len(), 1);
        assert_eq!(r2_next.runtime_updates[0].after_items, 3);

        // 退役为 None：前缀仍为 A，新更新锚定在 6
        let r3 = tracked.reconcile(None, 6, true);
        assert_eq!(r3.request_prefix.as_deref(), Some("prefix A"));
        assert_eq!(r3.runtime_updates.len(), 2);
        assert_eq!(r3.runtime_updates[1].after_items, 6);
        assert!(r3.runtime_updates[1].text.contains("retired"));

        // reset 后重新捕获最新基线
        tracked.reset();
        let r4 = tracked.reconcile(Some("prefix C".into()), 2, true);
        assert_eq!(r4.request_prefix.as_deref(), Some("prefix C"));
        assert!(r4.runtime_updates.is_empty());
    }
}
