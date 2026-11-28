use std::collections::BTreeMap;

use tauri_utils::acl::{capability::Capability, manifest::Manifest, resolved::Resolved};
use tauri_utils::platform::Target;

#[test]
fn chatgpt_usage_links_have_scoped_desktop_permissions() {
    let manifests: BTreeMap<String, Manifest> =
        serde_json::from_str(include_str!("../gen/schemas/acl-manifests.json")).unwrap();
    let capability: Capability =
        serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
    let capabilities = BTreeMap::from([(capability.identifier.clone(), capability)]);
    let resolved = Resolved::resolve(&manifests, capabilities, Target::current()).unwrap();
    let commands = resolved
        .allowed_commands
        .get("plugin:opener|open_url")
        .unwrap();
    for window in ["main", "settings"] {
        let command = commands
            .iter()
            .find(|command| {
                command
                    .windows
                    .iter()
                    .any(|pattern| pattern.matches(window))
            })
            .unwrap();
        let scope = &resolved.command_scope[&command.scope_id.unwrap()];
        let allow: Vec<serde_json::Value> = scope.allow.iter().cloned().map(Into::into).collect();
        assert_eq!(
            allow,
            vec![serde_json::json!({"url": "https://chatgpt.com/settings/usage"})]
        );
        assert!(scope.deny.is_empty());
    }
}
