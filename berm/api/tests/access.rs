use berm_api::{Access, ToolSpec, host::Caller, webhook::Scheme};
use serde_json::json;

const STANDINGS: [Access; 3] = [Access::Private, Access::Public, Access::Anonymous];

#[test]
fn a_tool_admits_callers_its_access_reaches() {
    let mut tool: ToolSpec = serde_json::from_value(json!({
        "name": "echo", "description": "", "parameters": {}
    }))
    .unwrap();
    let callable = |tool: &ToolSpec| STANDINGS.map(|standing| tool.callable_by(standing));
    for (access, expected) in [
        (Access::Private, [true, false, false]),
        (Access::Public, [true, true, false]),
        (Access::Anonymous, [true, true, true]),
    ] {
        tool.set_access(access);
        assert_eq!(callable(&tool), expected, "{access}");
    }

    for hosted in [
        ToolSpec {
            socket: true,
            ..tool.clone()
        },
        ToolSpec {
            cron: true,
            ..tool.clone()
        },
        ToolSpec {
            webhook: Some(Scheme::Standard),
            ..tool
        },
    ] {
        assert_eq!(callable(&hosted), [false; 3], "{hosted:?}");
    }
}

#[test]
fn only_the_account_and_its_members_stand_as_private_and_never_through_an_app() {
    for (caller, standing) in [
        (json!({"id": "acme"}), Access::Private),
        (json!({"id": "alice", "account": "acme"}), Access::Private),
        (json!({"id": "alice", "member": true}), Access::Private),
        (json!({"id": "bob"}), Access::Public),
        (json!({"id": "acme", "app": "site"}), Access::Public),
    ] {
        let caller: Caller = serde_json::from_value(caller).unwrap();
        assert_eq!(
            Caller::standing(Some(&caller), "acme"),
            standing,
            "{caller:?}"
        );
    }
    assert_eq!(Caller::standing(None, "acme"), Access::Anonymous);
    let anyone: Caller = serde_json::from_value(json!({"id": "bob"})).unwrap();
    assert_eq!(Caller::standing(Some(&anyone), ""), Access::Private);
}
