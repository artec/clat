use super::*;
use crate::ToolDefinition;
use crate::tool::ToolAccessPolicy;
use serde_json::json;

fn published(access: ToolAccessPolicy) -> Vec<ToolDefinition> {
    let (storage, root) = roots("published-contracts");
    std::fs::create_dir_all(&root).unwrap();
    let app = mount(&Project::new(&root), &storage, TestBehavior::Panic);
    let tools = app.tools.definitions_for(&access);
    app.close().unwrap();
    crate::test_support::cleanup_tree(storage.parent().unwrap());
    tools
}

fn tool<'a>(tools: &'a [ToolDefinition], name: &str) -> &'a ToolDefinition {
    tools
        .iter()
        .find(|t| t.name == name)
        .unwrap_or_else(|| panic!("missing {name}"))
}

#[test]
fn child_paths_never_advertise_absolute_access() {
    let child = published(ToolAccessPolicy::readonly_child());
    assert_eq!(child.len(), 3);
    let ordinary = published(ToolAccessPolicy::all());
    for name in ["list_files", "read_file", "search"] {
        let scoped = tool(&child, name);
        assert!(!scoped.description.contains("absolute"), "{name}");
        assert!(
            scoped
                .description
                .contains("remain inside the project root")
        );
        let path = "/properties/path/description";
        assert!(
            !scoped
                .input_schema
                .pointer(path)
                .unwrap()
                .as_str()
                .unwrap()
                .contains("absolute")
        );
        assert!(
            tool(&ordinary, name)
                .input_schema
                .pointer(path)
                .unwrap()
                .as_str()
                .unwrap()
                .contains("absolute")
        );
    }
}

#[test]
fn reads_continue_only_for_the_requested_range() {
    let tools = published(ToolAccessPolicy::all());
    let read = &tool(&tools, "read_file").description;
    assert!(
        read.contains("only if")
            && read.contains("next_cursor as cursor")
            && read.contains("has_more")
    );
}

#[test]
fn glob_only_search_requires_patterns_without_forcing_them_on_content_search() {
    let tools = published(ToolAccessPolicy::all());
    let search = tool(&tools, "search");
    assert!(search.description.contains("query") && search.description.contains("include_globs"));
    let props = &search.input_schema["properties"];
    assert_eq!(props["query"]["minLength"], 1);
    assert_eq!(props["include_globs"]["items"]["minLength"], 1);
    assert!(props["include_globs"].get("minItems").is_none());
    assert_eq!(search.input_schema["required"], json!([]));
}

#[test]
fn ordinary_goals_do_not_recommend_an_unpublished_tool() {
    let tools = published(ToolAccessPolicy::all());
    assert!(!tools.iter().any(|t| t.name == "update_goal"));
    assert!(
        !tool(&tools, "propose_goal")
            .description
            .contains("update_goal")
    );
}

#[test]
fn questions_allow_one_option_but_require_custom_input_without_options() {
    let tools = published(ToolAccessPolicy::all());
    let ask = tool(&tools, "ask_user");
    assert!(ask.description.contains("1-4") && ask.description.contains("allow_custom"));
    let props = &ask.input_schema["properties"];
    assert_eq!(props["allow_custom"]["default"], true);
    assert_eq!(props["options"]["maxItems"], 4);
    assert!(props["options"].get("minItems").is_none());
    for (args, valid) in [
        (
            json!({"question":"Pick","allow_custom":false,"options":[{"label":"A"}]}),
            true,
        ),
        (json!({"question":"Pick","options":[]}), true),
        (json!({"question":"Pick","allow_custom":false}), false),
        (
            json!({"question":"Pick","options":[{"label":"A"},{"label":" A "}]}),
            false,
        ),
    ] {
        let input: crate::interaction::AskUserInput = serde_json::from_value(args).unwrap();
        assert_eq!(input.into_question().is_ok(), valid);
    }
}

#[test]
fn job_verification_matches_process_contracts() {
    let tools = published(ToolAccessPolicy::all());
    let start = tool(&tools, "job_start");
    let spec = &start.input_schema["properties"]["verification"];
    assert_eq!(spec["required"], json!(["format", "minimum_executed"]));
    assert_eq!(spec["additionalProperties"], false);
    assert_eq!(spec["properties"]["minimum_executed"]["minimum"], 1);
    assert_eq!(spec["properties"]["minimum_executed"]["maximum"], 1_000_000);
    for name in ["exec_command", "run_command"] {
        assert_eq!(
            spec,
            &tool(&tools, name).input_schema["properties"]["verification"]
        );
    }
    assert!(start.description.contains("verification requires argv"));
    assert_eq!(
        spec["properties"]["format"]["enum"],
        json!(["rust-test-summary", "playwright-summary", "playwright-json"])
    );
}

#[test]
fn job_cancellation_distinguishes_request_from_confirmation() {
    let tools = published(ToolAccessPolicy::all());
    let kill = &tool(&tools, "job_kill").description;
    assert!(kill.contains("only if") && kill.contains("job_output"));
}

#[test]
fn task_checkpoint_publishes_the_deserializable_nested_shapes() {
    let tools = published(ToolAccessPolicy::all().with_task_progress(true));
    let schema = &tool(&tools, "update_task").input_schema["properties"]["progress"];
    assert_eq!(schema["additionalProperties"], false);
    assert!(schema.get("required").is_none_or(|r| r == &json!([])));
    let props = &schema["properties"];
    let mut sample = crate::task::Progress::default();
    sample.artifacts.push(crate::task::Artifact {
        path: "report".into(),
        summary: String::new(),
        digest: "a".repeat(64),
        evidence: vec!["op".into()],
    });
    sample.jobs.push(crate::task::JobReference {
        provider: "local".into(),
        scope: "project".into(),
        id: "1".into(),
        result_ref: String::new(),
        last_observation: String::new(),
    });
    crate::task::state::validate_progress(&sample).unwrap();
    let value = json!(sample);
    let fields = value.as_object().unwrap();
    assert_eq!(fields.len(), props.as_object().unwrap().len());
    for (key, item) in fields {
        assert_eq!(
            props[key]["type"],
            if item.is_array() { "array" } else { "string" }
        );
    }
    for (field, limit) in [
        ("artifacts", 64),
        ("jobs", 32),
        ("steps", 64),
        ("questions", 32),
        ("required_tools", 32),
    ] {
        assert_eq!(props[field]["maxItems"], limit);
        let item = &props[field]["items"];
        if value[field][0].is_object() {
            assert_eq!(item["additionalProperties"], false);
            let keys = value[field][0].as_object().unwrap();
            assert_eq!(item["required"].as_array().unwrap().len(), keys.len());
            for k in keys.keys() {
                assert!(item["required"].as_array().unwrap().contains(&json!(k)));
                assert!(item["properties"][k]["type"].is_string());
            }
        } else {
            assert_eq!(item["type"], "string");
        }
    }
    assert_eq!(
        props["artifacts"]["items"]["properties"]["evidence"]["maxItems"],
        16
    );
}
