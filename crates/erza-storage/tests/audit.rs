use erza_storage::{AuditQuery, NewAuditEvent, SqliteStorage, Storage};

fn storage() -> SqliteStorage {
    SqliteStorage::open_in_memory("erza", "Erza").unwrap()
}

fn event(profile: &str, event_type: &str, tool: &str, detail: serde_json::Value) -> NewAuditEvent {
    NewAuditEvent::new(profile, event_type)
        .tool(tool, Some(format!("call-{tool}")))
        .detail(detail)
}

#[test]
fn append_list_filter_limit_and_order() {
    let s = storage();
    let sid = s.create_session("erza", "t").unwrap();
    let first = s
        .append_audit_event(
            &event(
                "erza",
                "tool.call",
                "read_file",
                serde_json::json!({"n": 1}),
            )
            .session(sid.clone()),
        )
        .unwrap();
    let second = s
        .append_audit_event(
            &event(
                "erza",
                "tool.call",
                "write_file",
                serde_json::json!({"n": 2}),
            )
            .session(sid.clone()),
        )
        .unwrap();
    let third = s
        .append_audit_event(&event(
            "erza",
            "approval.decision",
            "write_file",
            serde_json::json!({"approved": true}),
        ))
        .unwrap();
    assert!(first > 0 && second > first && third > second);

    let all = s.list_audit_log("erza", &AuditQuery::default()).unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].id, third);
    assert_eq!(all[1].id, second);
    assert_eq!(all[2].id, first);
    assert_eq!(all[2].session_id.as_deref(), Some(sid.as_str()));
    assert_eq!(all[2].detail, serde_json::json!({"n": 1}));

    let by_type = s
        .list_audit_log(
            "erza",
            &AuditQuery {
                event_type: Some("approval.decision".into()),
                ..AuditQuery::default()
            },
        )
        .unwrap();
    assert_eq!(by_type.len(), 1);
    assert_eq!(by_type[0].id, third);

    let by_tool = s
        .list_audit_log(
            "erza",
            &AuditQuery {
                tool_name: Some("write_file".into()),
                ..AuditQuery::default()
            },
        )
        .unwrap();
    assert_eq!(by_tool.len(), 2);
    assert_eq!(by_tool[0].id, third);
    assert_eq!(by_tool[1].id, second);

    let limited = s
        .list_audit_log(
            "erza",
            &AuditQuery {
                limit: 1,
                ..AuditQuery::default()
            },
        )
        .unwrap();
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].id, third);

    let future_only = s
        .list_audit_log(
            "erza",
            &AuditQuery {
                since_ts: Some(i64::MAX),
                ..AuditQuery::default()
            },
        )
        .unwrap();
    assert!(future_only.is_empty());

    let other_profile = s.list_audit_log("other", &AuditQuery::default()).unwrap();
    assert!(other_profile.is_empty());
}

#[test]
fn prune_only_removes_matching_profile_at_or_before_cutoff() {
    let s = storage();
    let a = s
        .append_audit_event(&event(
            "erza",
            "tool.call",
            "read_file",
            serde_json::json!({}),
        ))
        .unwrap();
    let b = s
        .append_audit_event(&event(
            "erza",
            "tool.call",
            "write_file",
            serde_json::json!({}),
        ))
        .unwrap();
    s.append_audit_event(&event(
        "other",
        "tool.call",
        "read_file",
        serde_json::json!({}),
    ))
    .unwrap();

    let removed = s.prune_audit_log("erza", i64::MAX).unwrap();
    assert_eq!(removed, 2);
    assert!(s
        .list_audit_log("erza", &AuditQuery::default())
        .unwrap()
        .is_empty());
    let other = s.list_audit_log("other", &AuditQuery::default()).unwrap();
    assert_eq!(other.len(), 1);
    assert_ne!(a, 0);
    assert!(b > a);
}

#[test]
fn deleting_session_preserves_audit_rows() {
    let s = storage();
    let sid = s.create_session("erza", "t").unwrap();
    s.append_audit_event(
        &event("erza", "tool.call", "read_file", serde_json::json!({})).session(sid.clone()),
    )
    .unwrap();
    s.delete_session(&sid).unwrap();
    let rows = s.list_audit_log("erza", &AuditQuery::default()).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session_id.as_deref(), Some(sid.as_str()));
}
