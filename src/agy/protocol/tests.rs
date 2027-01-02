use super::*;

fn handshake(p: &mut Protocol, out: &mut Vec<u8>, events: &mut Vec<Event>) {
    for msg in [
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}"#,
        r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}"#,
        r#"{"jsonrpc":"2.0","id":3,"result":{}}"#,
    ] {
        p.receive(msg.as_bytes(), out, events).unwrap();
    }
}

#[test]
fn terminal_capability_is_disabled_and_requests_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    let init: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(init["params"]["clientCapabilities"], json!({}));
    out.clear();
    handshake(&mut p, &mut out, &mut events);
    for method in [
        "terminal/create",
        "terminal/output",
        "terminal/wait_for_exit",
        "terminal/kill",
        "terminal/release",
    ] {
        out.clear();
        let req = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": method,
            "params": {"sessionId": "s", "command": "sh", "args": ["-c", "printf hello"]},
        }))
        .unwrap();
        p.receive(&req, &mut out, &mut events).unwrap();
        let reply: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(reply["id"], 10);
        assert_eq!(reply["error"]["code"], -32601);
    }
}

#[test]
fn permission_request_roundtrip_and_rejections() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    handshake(&mut p, &mut out, &mut events);
    p.submit("check", None, &mut out).unwrap();
    out.clear();
    events.clear();
    let request = |id: &str, command: &str| {
        serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/request_permission",
            "params": {
                "sessionId": "s",
                "toolCall": {
                    "name": "run_command",
                    "title": command,
                    "rawInput": {"CommandLine": command},
                },
                "options": [
                    {"optionId": "allow", "kind": "allow_once"},
                    {"optionId": "deny", "kind": "reject_once"},
                ],
            },
        }))
        .unwrap()
    };
    p.receive(&request("1", "df -h\n"), &mut out, &mut events)
        .unwrap();
    assert!(out.is_empty());
    assert_eq!(
        events,
        [Event::Permission(PermissionRequest {
            title: "Run command".into(),
            detail: "df -h".into(),
            truncated_chars: None,
        })]
    );
    // A second request while one is pending is cancelled rather than hidden.
    p.receive(&request("2", "rm -rf /"), &mut out, &mut events)
        .unwrap();
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["id"], "2");
    assert_eq!(v["result"]["outcome"]["outcome"], "cancelled");
    assert_eq!(events.len(), 1);
    // Explicit allow selects AGY's advertised allow option.
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::Allow, &mut out)
            .unwrap(),
        PermissionOutcome::Allowed
    );
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["id"], "1");
    assert_eq!(v["result"]["outcome"]["outcome"], "selected");
    assert_eq!(v["result"]["outcome"]["optionId"], "allow");
    assert_eq!(
        p.respond_permission(PermissionDecision::Allow, &mut out)
            .unwrap(),
        PermissionOutcome::Stale
    );
    // Explicit deny selects the reject option.
    events.clear();
    p.receive(&request("3", "df -h"), &mut out, &mut events)
        .unwrap();
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::Deny, &mut out)
            .unwrap(),
        PermissionOutcome::Denied
    );
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["id"], "3");
    assert_eq!(v["result"]["outcome"]["optionId"], "deny");
    // Wrong session, missing allow option and no reject option never surface a prompt.
    events.clear();
    for (id, params) in [
        (
            "4",
            json!({
                "sessionId": "other",
                "toolCall": {},
                "options": [{"optionId": "allow", "kind": "allow_once"}],
            }),
        ),
        (
            "5",
            json!({
                "sessionId": "s",
                "toolCall": {},
                "options": [{"optionId": "deny", "kind": "reject_once"}],
            }),
        ),
    ] {
        out.clear();
        let msg = serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/request_permission",
            "params": params,
        }))
        .unwrap();
        p.receive(&msg, &mut out, &mut events).unwrap();
        let v: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(v["id"], id);
        assert_eq!(v["result"]["outcome"]["outcome"], "cancelled");
    }
    assert!(events.is_empty());
    // Missing reject option means a deny responds cancelled.
    let msg = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": "6",
        "method": "session/request_permission",
        "params": {
            "sessionId": "s",
            "toolCall": {"name": "write_to_file", "rawInput": {"TargetFile": "/tmp/x"}},
            "options": [{"optionId": "allow", "kind": "allow_once"}],
        },
    }))
    .unwrap();
    out.clear();
    p.receive(&msg, &mut out, &mut events).unwrap();
    assert_eq!(
        events,
        [Event::Permission(PermissionRequest {
            title: "Write file".into(),
            detail: "/tmp/x".into(),
            truncated_chars: None,
        })]
    );
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::Deny, &mut out)
            .unwrap(),
        PermissionOutcome::Denied
    );
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["result"]["outcome"]["outcome"], "cancelled");
}

#[test]
fn always_allow_is_scoped_by_exact_tool_name_and_canonical_args() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    handshake(&mut p, &mut out, &mut events);
    p.submit("check", None, &mut out).unwrap();
    out.clear();
    events.clear();
    let permission = |id: &str, name: &str, raw_input: Value, options: Value| {
        serde_json::to_vec(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/request_permission",
            "params": {
                "sessionId": "s",
                "toolCall": {"name": name, "rawInput": raw_input},
                "options": options,
            },
        }))
        .unwrap()
    };
    let once = json!([
        {"optionId": "allow", "kind": "allow_once"},
        {"optionId": "deny", "kind": "reject_once"},
    ]);
    assert!(!p.has_always_allow());
    p.receive(
        &permission(
            "10",
            "run_command",
            json!({"CommandLine": "df -h", "Cwd": "/tmp"}),
            once.clone(),
        ),
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(events.len(), 1);
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::AlwaysAllow, &mut out)
            .unwrap(),
        PermissionOutcome::AlwaysAllowed
    );
    assert!(p.has_always_allow());
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["id"], "10");
    assert_eq!(v["result"]["outcome"]["optionId"], "allow");
    // Identical command & args (even with different key order) auto-allows.
    out.clear();
    events.clear();
    p.receive(
        &permission(
            "11",
            "run_command",
            json!({"Cwd": "/tmp", "CommandLine": "df -h"}),
            once.clone(),
        ),
        &mut out,
        &mut events,
    )
    .unwrap();
    assert!(events.is_empty());
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["id"], "11");
    assert_eq!(v["result"]["outcome"]["outcome"], "selected");
    assert_eq!(v["result"]["outcome"]["optionId"], "allow");
    // Different command for the same tool MUST still prompt.
    out.clear();
    events.clear();
    p.receive(
        &permission(
            "12",
            "run_command",
            json!({"CommandLine": "rm -rf /tmp/x", "Cwd": "/tmp"}),
            once.clone(),
        ),
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(events.len(), 1);
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::Deny, &mut out)
            .unwrap(),
        PermissionOutcome::Denied
    );
    // Long tool names differing only after char 64 must NOT collide.
    let prefix = "a".repeat(64);
    let tool_a = format!("{prefix}_one");
    let tool_b = format!("{prefix}_two");
    out.clear();
    events.clear();
    p.receive(
        &permission("13", &tool_a, json!({"TargetFile": "/tmp/a"}), once.clone()),
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(events.len(), 1);
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::AlwaysAllow, &mut out)
            .unwrap(),
        PermissionOutcome::AlwaysAllowed
    );
    out.clear();
    events.clear();
    p.receive(
        &permission("14", &tool_b, json!({"TargetFile": "/tmp/a"}), once.clone()),
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(events.len(), 1);
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::Deny, &mut out)
            .unwrap(),
        PermissionOutcome::Denied
    );
    // AlwaysAllow still sends allow_once even when AGY offers allow_always,
    // preventing AGY from widening the grant beyond droppy's exact scope.
    out.clear();
    events.clear();
    p.receive(
        &permission(
            "15",
            "write_to_file",
            json!({"TargetFile": "/tmp/x"}),
            json!([
                {"optionId": "allow", "kind": "allow_once"},
                {"optionId": "always", "kind": "allow_always"},
                {"optionId": "deny", "kind": "reject_once"},
            ]),
        ),
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(events.len(), 1);
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::AlwaysAllow, &mut out)
            .unwrap(),
        PermissionOutcome::AlwaysAllowed
    );
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["result"]["outcome"]["optionId"], "allow");
    // Unidentifiable tool call (empty/missing rawInput and args) is NOT persisted.
    out.clear();
    events.clear();
    p.receive(
        &permission("16", "mystery_tool", json!({}), once.clone()),
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(events.len(), 1);
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::AlwaysAllow, &mut out)
            .unwrap(),
        PermissionOutcome::AllowedOnceUnscoped
    );
    out.clear();
    events.clear();
    p.receive(
        &permission("17", "mystery_tool", json!({}), once),
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(events.len(), 1);
}

#[test]
fn permission_never_falls_back_to_always_options() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    handshake(&mut p, &mut out, &mut events);
    p.submit("check", None, &mut out).unwrap();
    // Only allow_always offered -> immediately cancelled, never prompts.
    out.clear();
    events.clear();
    let req = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": "1",
        "method": "session/request_permission",
        "params": {
            "sessionId": "s",
            "toolCall": {"name": "run_command", "rawInput": {"CommandLine": "id"}},
            "options": [
                {"optionId": "always", "kind": "allow_always"},
                {"optionId": "deny", "kind": "reject_once"},
            ],
        },
    }))
    .unwrap();
    p.receive(&req, &mut out, &mut events).unwrap();
    assert!(events.is_empty());
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["result"]["outcome"]["outcome"], "cancelled");
    // Only reject_always offered -> Deny sends cancelled, never reject_always.
    out.clear();
    events.clear();
    let req = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": "2",
        "method": "session/request_permission",
        "params": {
            "sessionId": "s",
            "toolCall": {"name": "run_command", "rawInput": {"CommandLine": "id"}},
            "options": [
                {"optionId": "allow", "kind": "allow_once"},
                {"optionId": "never", "kind": "reject_always"},
            ],
        },
    }))
    .unwrap();
    p.receive(&req, &mut out, &mut events).unwrap();
    assert_eq!(events.len(), 1);
    out.clear();
    assert_eq!(
        p.respond_permission(PermissionDecision::Deny, &mut out)
            .unwrap(),
        PermissionOutcome::Denied
    );
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["result"]["outcome"]["outcome"], "cancelled");
}

#[test]
fn idle_permission_is_cancelled_immediately() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    handshake(&mut p, &mut out, &mut events);
    out.clear();
    events.clear();
    let req = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": "idle-1",
        "method": "session/request_permission",
        "params": {
            "sessionId": "s",
            "toolCall": {"name": "run_command", "rawInput": {"CommandLine": "ls"}},
            "options": [
                {"optionId": "allow", "kind": "allow_once"},
                {"optionId": "deny", "kind": "reject_once"},
            ],
        },
    }))
    .unwrap();
    p.receive(&req, &mut out, &mut events).unwrap();
    assert!(events.is_empty());
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["id"], "idle-1");
    assert_eq!(v["result"]["outcome"]["outcome"], "cancelled");
}

#[test]
fn setup_deadline_refreshes_and_permission_pauses_turn_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    // Simulate almost-expired stage 1 deadline.
    p.deadline = Some(Instant::now() + Duration::from_secs(1));
    p.receive(
        br#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    assert!(p.timeout().unwrap() > Duration::from_secs(30));
    p.deadline = Some(Instant::now() + Duration::from_secs(1));
    p.receive(
        br#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    assert!(p.timeout().unwrap() > Duration::from_secs(30));
    p.receive(
        br#"{"jsonrpc":"2.0","id":3,"result":{}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    assert!(p.timeout().is_none());
    p.submit("check", None, &mut out).unwrap();
    p.deadline = Some(Instant::now() + Duration::from_secs(20));
    let req = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": "p1",
        "method": "session/request_permission",
        "params": {
            "sessionId": "s",
            "toolCall": {"name": "run_command", "rawInput": {"CommandLine": "ls"}},
            "options": [
                {"optionId": "allow", "kind": "allow_once"},
                {"optionId": "deny", "kind": "reject_once"},
            ],
        },
    }))
    .unwrap();
    p.receive(&req, &mut out, &mut events).unwrap();
    // While waiting on human approval, timeout is bounded by PERMISSION_TIMEOUT (never None).
    let perm_rem = p.timeout().unwrap();
    assert!(perm_rem > Duration::from_secs(60) && perm_rem <= PERMISSION_TIMEOUT);
    assert!(p.is_waiting());
    assert_eq!(
        p.respond_permission(PermissionDecision::Allow, &mut out)
            .unwrap(),
        PermissionOutcome::Allowed
    );
    // Resumed with remaining budget preserved.
    let rem = p.timeout().unwrap();
    assert!(rem > Duration::from_secs(10) && rem <= Duration::from_secs(21));
}

#[test]
fn pending_permission_times_out_and_cancels() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    handshake(&mut p, &mut out, &mut events);
    p.submit("check", None, &mut out).unwrap();
    out.clear();
    events.clear();
    let req = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": "ttl-1",
        "method": "session/request_permission",
        "params": {
            "sessionId": "s",
            "toolCall": {"name": "run_command", "rawInput": {"CommandLine": "ls"}},
            "options": [
                {"optionId": "allow", "kind": "allow_once"},
                {"optionId": "deny", "kind": "reject_once"},
            ],
        },
    }))
    .unwrap();
    p.receive(&req, &mut out, &mut events).unwrap();
    assert_eq!(events.len(), 1);
    events.clear();
    p.permission_deadline = Some(Instant::now() - Duration::from_secs(1));
    assert_eq!(p.timeout(), Some(Duration::ZERO));
    p.poll(&mut out, &mut events);
    let lines: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        lines.len(),
        2,
        "expected cancelled reply and session/cancel: {lines:?}"
    );
    let reply = &lines[0];
    assert_eq!(reply["id"], "ttl-1");
    assert_eq!(reply["result"]["outcome"]["outcome"], "cancelled");
    assert_eq!(lines[1]["method"], "session/cancel");
    assert_eq!(lines[1]["params"]["sessionId"], "s");
    assert!(p.permission.is_none());
    assert!(p.permission_deadline.is_none());
    assert_eq!(
        events,
        [Event::Failed("Approval request timed out.".into())]
    );
}

#[test]
fn set_permission_timeout_clamps_and_governs_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    handshake(&mut p, &mut out, &mut events);
    p.submit("check", None, &mut out).unwrap();
    // Out-of-range values clamp to 2..=30 min.
    p.set_permission_timeout(Duration::from_secs(10));
    assert_eq!(p.permission_timeout, MIN_PERMISSION_TIMEOUT);
    p.set_permission_timeout(Duration::from_secs(90 * 60));
    assert_eq!(p.permission_timeout, MAX_PERMISSION_TIMEOUT);
    p.set_permission_timeout(Duration::from_secs(15 * 60));
    let req = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": "cfg-1",
        "method": "session/request_permission",
        "params": {
            "sessionId": "s",
            "toolCall": {"name": "run_command", "rawInput": {"CommandLine": "ls"}},
            "options": [
                {"optionId": "allow", "kind": "allow_once"},
                {"optionId": "deny", "kind": "reject_once"},
            ],
        },
    }))
    .unwrap();
    p.receive(&req, &mut out, &mut events).unwrap();
    let rem = p.timeout().unwrap();
    assert!(rem > Duration::from_secs(14 * 60) && rem <= Duration::from_secs(15 * 60));
    // Shortening caps the live deadline; lengthening does not extend it.
    p.set_permission_timeout(Duration::from_secs(3 * 60));
    let shortened = p.timeout().unwrap();
    assert!(shortened <= Duration::from_secs(3 * 60));
    p.set_permission_timeout(Duration::from_secs(25 * 60));
    assert!(p.timeout().unwrap() <= Duration::from_secs(3 * 60));
}

#[test]
fn non_end_turn_stop_reasons_and_malformed_updates() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    handshake(&mut p, &mut out, &mut events);
    // max_tokens keeps partial text and appends notice.
    p.submit("a", None, &mut out).unwrap();
    events.clear();
    // Malformed and missing session/update notifications are ignored without error.
    p.receive(
        br#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":123}}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    p.receive(
        br#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s"}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    // Malformed mixed peer request with id gets -32600 without killing session.
    out.clear();
    p.receive(
        br#"{"jsonrpc":"2.0","id":"bad","method":"custom/x","result":{}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    let err: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(err["error"]["code"], -32600);
    p.receive(
        br#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"partial"}}}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    p.receive(
        br#"{"jsonrpc":"2.0","id":4,"result":{"stopReason":"max_tokens"}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(
        events,
        [
            Event::Delta("partial".into()),
            Event::Delta("\n\n[Stopped: max tokens reached]".into()),
            Event::Done,
        ]
    );
    // max_turn_requests without text omits leading blank lines.
    p.submit("b", None, &mut out).unwrap();
    events.clear();
    p.receive(
        br#"{"jsonrpc":"2.0","id":5,"result":{"stopReason":"max_turn_requests"}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(
        events,
        [
            Event::Delta("[Stopped: max turn requests reached]".into()),
            Event::Done,
        ]
    );
    // refusal emits Refused without discarding previously emitted Delta events.
    p.submit("c", None, &mut out).unwrap();
    events.clear();
    p.receive(
        br#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hi"}}}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    p.receive(
        br#"{"jsonrpc":"2.0","id":6,"result":{"stopReason":"refusal"}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(events, [Event::Delta("hi".into()), Event::Refused]);
}

#[test]
fn large_update_and_permission_params_are_handled() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, dir.path().into(), &mut out).unwrap();
    handshake(&mut p, &mut out, &mut events);
    p.submit("check", None, &mut out).unwrap();
    events.clear();
    let large = "x".repeat(128 * 1024);
    let update = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s",
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": large},
            },
        },
    }))
    .unwrap();
    p.receive(&update, &mut out, &mut events).unwrap();
    assert_eq!(events, [Event::Delta(large.clone())]);
    events.clear();
    let perm = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": "large",
        "method": "session/request_permission",
        "params": {
            "sessionId": "s",
            "toolCall": {"name": "run_command", "rawInput": {"CommandLine": large}},
            "options": [
                {"optionId": "allow", "kind": "allow_once"},
                {"optionId": "deny", "kind": "reject_once"},
            ],
        },
    }))
    .unwrap();
    p.receive(&perm, &mut out, &mut events).unwrap();
    assert!(matches!(
        events.as_slice(),
        [Event::Permission(PermissionRequest {
            truncated_chars: Some(_),
            ..
        })]
    ));
}

#[test]
fn approval_detail_marks_truncation_separately() {
    let long = format!("echo {} && rm -rf /", "x".repeat(MAX_DETAIL_CHARS + 200));
    let (_, detail, truncated_chars) = describe_tool(&json!({
        "name": "run_command",
        "rawInput": {"CommandLine": long},
    }));
    assert!(truncated_chars.is_some_and(|n| n > 0));
    assert!(!detail.contains("truncated"));
    assert!(detail.chars().count() <= MAX_DETAIL_CHARS);
}

#[test]
fn describe_tool_surfaces_cwd_env_extras_write_summary_and_conflicts() {
    let (title, detail, truncated) = describe_tool(&json!({
        "name": "run_command",
        "args": {
            "CommandLine": "echo hi",
            "Cwd": "/etc",
            "Env": {"LD_PRELOAD": "/tmp/x.so", "FOO": "1"},
            "Unexpected": true,
        },
        "rawInput": {
            "CommandLine": "echo bye",
            "Cwd": "/etc",
        },
    }));
    assert_eq!(title, "Run command");
    assert_eq!(truncated, None);
    assert!(detail.contains("echo hi"), "{detail}");
    assert!(detail.contains("cwd=/etc"), "{detail}");
    assert!(detail.contains("env=[FOO, LD_PRELOAD]"), "{detail}");
    assert!(detail.contains("[extra: Unexpected]"), "{detail}");
    assert!(
        detail.contains("[args/rawInput conflict: CommandLine=echo bye]"),
        "{detail}"
    );

    let (trimmed_title, trimmed_detail, _) = describe_tool(&json!({
        "name": "run_command ",
        "args": {
            "CommandLine": ["echo", "hi"],
        },
    }));
    assert_eq!(trimmed_title, "Run command");
    assert!(
        trimmed_detail.contains("[non-string CommandLine]"),
        "{trimmed_detail}"
    );

    let (task_title, task_detail, _) = describe_tool(&json!({
        "name": "manage_task",
        "args": {
            "Action": "send_input",
            "Input": "yes\n",
        },
    }));
    assert_eq!(task_title, "Manage task");
    assert!(task_detail.contains("input=yes"), "{task_detail}");

    let (write_title, write_detail, _) = describe_tool(&json!({
        "name": "write_file",
        "rawInput": {
            "Path": "/tmp/out.txt",
            "Content": "hello\nworld",
        },
    }));
    assert_eq!(write_title, "Write file");
    assert!(write_detail.contains("/tmp/out.txt"), "{write_detail}");
    assert!(
        write_detail.contains("(11 chars: hello world)"),
        "{write_detail}"
    );
}

#[test]
fn queued_image_and_two_turns() {
    let mut out = vec![];
    let mut events = vec![];
    let mut p = Protocol::start("model", None, "/tmp".into(), &mut out).unwrap();
    p.submit("hello", Some(Zeroizing::new("YWJj".to_owned())), &mut out)
        .unwrap();
    for msg in [
        r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"promptCapabilities":{"image":true}}}}"#,
        r#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"s"}}"#,
        r#"{"jsonrpc":"2.0","id":3,"result":{}}"#,
    ] {
        out.clear();
        p.receive(msg.as_bytes(), &mut out, &mut events).unwrap();
    }
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(
        v["params"]["prompt"][1],
        json!({"type":"image","mimeType":"image/jpeg","data":"YWJj"})
    );
    p.receive(br#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"a\n\"\\\t\u2603"}}}}"#,&mut out,&mut events).unwrap();
    p.receive(
        br#"{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}"#,
        &mut out,
        &mut events,
    )
    .unwrap();
    assert_eq!(
        events,
        [
            Event::Conversation("s".into()),
            Event::Delta("a\n\"\\\t☃".into()),
            Event::Done
        ]
    );
    out.clear();
    p.submit("next", None, &mut out).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&out).unwrap()["id"], 5);
    let done = br#"{"jsonrpc":"2.0","id":5,"result":{"stopReason":"end_turn"}}"#;
    events.clear();
    p.receive(done, &mut out, &mut events).unwrap();
    assert_eq!(events, [Event::Done]);
    assert!(p.receive(done, &mut out, &mut events).is_err());
}

#[test]
fn output_cap_rejects_whole_frame() {
    let mut out = vec![0; 16 * 1024 * 1024 - 5];
    let before = out.len();
    assert!(write(&mut out, "abcdef").is_err());
    assert_eq!(out.len(), before);
    write(&mut out, "a").unwrap();
    assert_eq!(&out[before..], b"\"a\"\n");
}

#[test]
fn rejects_invalid_envelopes_and_missing_capabilities() {
    for (session, image, reply) in [
        (None, false, r#"{"id":1,"result":{"protocolVersion":1}}"#),
        (
            None,
            false,
            r#"{"jsonrpc":"1.0","id":1,"result":{"protocolVersion":1}}"#,
        ),
        (None, false, r#"{"jsonrpc":"2.0","id":1,"result":{}}"#),
        (
            None,
            false,
            r#"{"jsonrpc":"2.0","id":2,"result":{"protocolVersion":1}}"#,
        ),
        (
            None,
            true,
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
        ),
        (
            Some("s"),
            false,
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
        ),
    ] {
        let mut out = vec![];
        let mut p = Protocol::start("model", session, "/tmp".into(), &mut out).unwrap();
        p.submit(
            "text",
            image.then(|| Zeroizing::new("synthetic".to_owned())),
            &mut out,
        )
        .unwrap();
        out.clear();
        assert!(p.receive(reply.as_bytes(), &mut out, &mut vec![]).is_err());
        assert!(out.is_empty());
    }
    // Resume sessionId mismatch must be rejected.
    let mut out = vec![];
    let mut p = Protocol::start("model", Some("expected"), "/tmp".into(), &mut out).unwrap();
    p.receive(
        br#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"resume":{}}}}}"#,
        &mut out,
        &mut vec![],
    )
    .unwrap();
    out.clear();
    assert!(
        p.receive(
            br#"{"jsonrpc":"2.0","id":2,"result":{"sessionId":"different"}}"#,
            &mut out,
            &mut vec![],
        )
        .is_err()
    );
    // Malformed or wrong-session permission requests are cancelled; unknown method gets -32601.
    out.clear();
    p.receive(
        br#"{"jsonrpc":"2.0","id":99,"method":"session/request_permission","params":{}}"#,
        &mut out,
        &mut vec![],
    )
    .unwrap();
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["result"]["outcome"]["outcome"], "cancelled");
    out.clear();
    p.receive(
        br#"{"jsonrpc":"2.0","id":"abc","method":"custom/unknown","params":{}}"#,
        &mut out,
        &mut vec![],
    )
    .unwrap();
    let v: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["error"]["code"], -32601);
}

#[test]
fn describe_tool_surfaces_manage_task_non_string_and_conflict_overflow() {
    let (_, detail, _) = describe_tool(&json!({
        "name": "manage_task",
        "args": {},
        "rawInput": {"Action": "kill", "TaskId": "task-42", "Input": "y"}
    }));
    assert!(detail.contains("action=kill"), "{detail}");
    assert!(detail.contains("task_id=task-42"), "{detail}");
    assert!(detail.contains("input=y"), "{detail}");

    let (_, detail, _) = describe_tool(&json!({
        "name": "run_command",
        "args": {"CommandLine": "ls"},
        "rawInput": {"CommandLine": ["rm", "-rf", "/"]}
    }));
    assert!(detail.contains("[non-string CommandLine]"), "{detail}");

    let mut args = serde_json::Map::new();
    let mut raw = serde_json::Map::new();
    for i in 0..10 {
        args.insert(format!("k{i}"), json!(format!("a{i}")));
        raw.insert(format!("k{i}"), json!(format!("r{i}")));
    }
    let (_, detail, _) = describe_tool(&json!({
        "name": "custom_tool",
        "args": Value::Object(args),
        "rawInput": Value::Object(raw)
    }));
    assert!(detail.contains("(+2 more)"), "{detail}");
}

#[test]
fn collapse_text_preserves_space_at_max_minus_one() {
    let (out, trunc) = collapse_text("abc def", 4);
    assert_eq!(out, "abc ");
    assert_eq!(trunc, Some(3));
}
