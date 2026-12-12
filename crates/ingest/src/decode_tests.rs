use crate::ParserState;
use llm_history_core::fixture_record;
use llm_history_types::Harness;
use serde_json::{Value, json};
use std::path::Path;

#[test]
fn codex_side_chat_boundary_is_context_only_during_bootstrap() {
    let marker = json!({"type":"response_item","payload":{"type":"message","role":"user",
        "content":[{"type":"input_text","text":"Side conversation boundary.\n\nEverything before this boundary is inherited history from the parent thread. Test instructions."}]}});
    for (source, attached) in [("user", true), ("tui_side_chat", false)] {
        let mut parser = ParserState::default();
        parser.parse(
            Harness::Codex,
            &json!({"type":"session_meta","payload":{
                "id":"child","forked_from_id":"root","attached_thread":attached,"thread_source":source
            }}),
        );
        assert_eq!(parser.canonical.kind, "side_chat");
        assert_eq!(parser.parent, "root");
        assert_eq!(parser.relation, "forked_from");
        assert!(!parser.subagent);
        parser.parse(
            Harness::Codex,
            &json!({"type":"event_msg","payload":{"type":"turn_aborted"}}),
        );
        let mut resumed: ParserState =
            serde_json::from_value(serde_json::to_value(parser).unwrap()).unwrap();
        assert!(resumed.parse(Harness::Codex, &marker)[0].excluded);
        assert!(!resumed.parse(Harness::Codex, &marker)[0].excluded);
    }
    for event in [
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"turn"}}),
        json!({"type":"turn_context","payload":{"turn_id":"turn"}}),
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":"Side conversation boundary. My note."}}),
    ] {
        let mut p = ParserState::default();
        p.parse(
            Harness::Codex,
            &json!({"type":"session_meta","payload":{
                "id":"child","forked_from_id":"root","attached_thread":true
            }}),
        );
        assert!(!p.parse(Harness::Codex, &event)[0].excluded);
        assert!(!p.parse(Harness::Codex, &marker)[0].excluded);
    }
    let mut fork = ParserState::default();
    fork.parse(
        Harness::Codex,
        &json!({"type":"session_meta","payload":{
            "id":"fork","forked_from_id":"root","thread_source":"user"
        }}),
    );
    assert_eq!(fork.canonical.kind, "interactive");
    assert!(!fork.parse(Harness::Codex, &marker)[0].excluded);
    for kind in ["subagent", "guardian_review", "automation"] {
        let mut p = ParserState::default();
        p.parse(
            Harness::Codex,
            &json!({"type":"session_meta","payload":{
                "id":"other","thread_source":kind,"attached_thread":true
            }}),
        );
        assert_ne!(p.canonical.kind, "side_chat");
    }
}

#[test]
fn request_logs_never_replay() {
    let mut p = ParserState::new(Path::new("fake"), Harness::Claude);
    let f = p.parse(
        Harness::Claude,
        &json!({"type":"api-request-blob","message":{"content":"secret replay"}}),
    );
    assert_eq!(f[0].kind, "request_log");
    assert!(f[0].text.is_empty());
}

#[test]
fn parallel_tools_are_unique() {
    let mut p = ParserState::default();
    let f=p.parse(Harness::Claude,&json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"a"},{"type":"tool_use","id":"b"}]}}));
    assert_eq!(f.len(), 3);
    assert_ne!(f[1].index, f[2].index);
}

#[test]
fn claude_sessions_start_at_their_earliest_record() {
    let mut p = ParserState::default();
    for ts in ["2026-10-19T17:29:50.373Z", "2026-10-19T16:53:02.405Z"] {
        p.parse(
            Harness::Claude,
            &json!({"type":"queue-operation","sessionId":"s","timestamp":ts}),
        );
    }
    assert_eq!(p.canonical.started, "2026-10-19T16:53:02.405Z");
}

#[test]
fn only_guardian_prompts_search_their_action() {
    let prompt = "[1] user: hello\n>>> APPROVAL REQUEST START\n{}\n>>> APPROVAL REQUEST END\n";
    let searched = |source: Value| {
        let mut state = ParserState::default();
        state.parse(
            Harness::Codex,
            &json!({"type":"session_meta","payload":{"id":"s","source":source}}),
        );
        state
            .parse(
                Harness::Codex,
                &json!({"type":"response_item","payload":{"type":"message","role":"user",
                    "content":[{"type":"input_text","text":prompt}]}}),
            )
            .into_iter()
            .find(|fact| fact.kind == "message")
            .map(|fact| {
                (
                    llm_history_core::fact_search_text(&fact).to_owned(),
                    fact.text,
                )
            })
            .unwrap()
    };
    let (action, text) = searched(json!({"subagent":{"other":"guardian"}}));
    assert_eq!((action.as_str(), text.as_str()), ("{}", prompt));
    // Someone pasting a guardian prompt into a normal session still searches all of it.
    assert_eq!(searched(json!("cli")).0, prompt);
}

#[test]
fn exclusion_rules_follow_harness() {
    let text = "<environment_context> and <instructions> tags";
    let mut p = ParserState::default();
    let claude = &fixture_record(Harness::Claude, "s", text)[0];
    assert!(!p.parse(Harness::Claude, claude)[0].excluded);
    let mut meta = claude.clone();
    meta["isMeta"] = json!(true);
    assert!(p.parse(Harness::Claude, &meta)[0].excluded);
    let codex = &fixture_record(Harness::Codex, "s", text)[1];
    assert!(p.parse(Harness::Codex, codex)[0].excluded);
}

#[test]
fn harness_wrappers_in_the_user_role_are_not_user_turns() {
    let mut p = ParserState::default();
    let mut excluded = |harness, text: &str| {
        let records = fixture_record(harness, "s", text);
        p.parse(harness, records.last().unwrap())[0].excluded
    };
    for text in [
        "<turn_aborted>\nThe user interrupted the previous turn on purpose.\n</turn_aborted>",
        "<external_codex_apps_open_page>{\"page_id\":null}</external_codex_apps_open_page>",
        "<external_codex_apps_selected_page_part_1_of_1>snapshot</external_codex_apps_selected_page_part_1_of_1>",
        "<realtime_delegation><source>transcript_tail_flush</source></realtime_delegation>",
    ] {
        assert!(excluded(Harness::Codex, text), "{text}");
    }
    // A reply to an agent's question carries what the user answered.
    let reply = "<send_user_message_question_reply>[{\"answer\":\"yes\"}]</send_user_message_question_reply>";
    assert!(!excluded(Harness::Codex, reply));
    for text in [
        "<local-command-stdout>Login successful</local-command-stdout>",
        "<task-notification><status>completed</status></task-notification>",
        "<system-reminder>one</system-reminder>\n<system-reminder>two</system-reminder>",
    ] {
        assert!(excluded(Harness::Claude, text), "{text}");
    }
    // A reminder in front of what the user typed leaves a user turn, as does a slash command.
    assert!(!excluded(
        Harness::Claude,
        "<system-reminder>context</system-reminder>\nwhat do you make of this?"
    ));
    assert!(!excluded(
        Harness::Claude,
        "<command-name>/teach</command-name><command-args>teach me UI</command-args>"
    ));
}

#[test]
fn a_reply_to_the_agents_questions_reads_as_questions_and_answers() {
    let mut p = ParserState::default();
    let replies = "<send_user_message_question_reply> [\
        {\"questionItemId\":\"x\",\"question\":\"Which account?\",\"answer\":\"Gmail\"},\
        {\"answer\":\"Wool\",\"question\":\"What kind of socks?\"}] </send_user_message_question_reply>";
    let records = fixture_record(Harness::Codex, "s", replies);
    let fact = &p.parse(Harness::Codex, records.last().unwrap())[0];
    assert_eq!(
        fact.text,
        "Q: Which account?\nA: Gmail\n\nQ: What kind of socks?\nA: Wool"
    );
    assert!(!fact.excluded);
    // Anything that isn't that list stays as written.
    let odd = "<send_user_message_question_reply>not json</send_user_message_question_reply>";
    let records = fixture_record(Harness::Codex, "s", odd);
    assert_eq!(
        p.parse(Harness::Codex, records.last().unwrap())[0].text,
        odd
    );
}
