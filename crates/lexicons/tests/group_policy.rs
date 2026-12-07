//! Published policy records can carry baseline or custom Space policies.

use motet_lexicons::com_atproto_space_policy::{Policy, PolicyPolicy, PolicyPolicyKnown};
use motet_lexicons::org_atgrp_policy::Policy as GroupPolicy;
use serde_json::json;

/// The baseline types share a short name but must decode to distinct branches.
/// Falling through to the unknown variant hides the typed policy from consumers.
#[test]
fn published_policies_keep_distinct_baseline_types() {
    for (index, policy) in [
        json!({"$type": "com.atproto.personalspace.policy"}),
        json!({"$type": "com.atproto.memberspace.policy", "publicRead": true}),
        json!({"$type": "com.atproto.managedspace.policy", "managingApp": "did:web:example.com#access"}),
    ]
    .into_iter()
    .enumerate()
    {
        let record = json!({"$type": "com.atproto.space.policy", "policy": policy});
        let decoded: Policy = serde_json::from_value(record.clone()).expect("baseline policy decodes");
        assert!(matches!(
            (index, &decoded.policy),
            (0, PolicyPolicy::Known(PolicyPolicyKnown::Personalspace(_)))
                | (1, PolicyPolicy::Known(PolicyPolicyKnown::Memberspace(_)))
                | (2, PolicyPolicy::Known(PolicyPolicyKnown::Managedspace(_)))
        ));
        assert_eq!(serde_json::to_value(decoded).expect("baseline policy encodes"), record);
    }
}

/// The published wrapper must preserve the Group policy and its tag even
/// though the base lexicon does not list it. Closing the union would reject it.
#[test]
fn group_policy_survives_the_open_published_wrapper() {
    let record = json!({
        "$type": "com.atproto.space.policy",
        "policy": {
            "$type": "org.atgrp.policy",
            "publicRead": true,
            "grants": [{"role": "member", "read": true, "write": false}],
        },
    });
    let decoded: Policy = serde_json::from_value(record.clone()).expect("group policy decodes in wrapper");
    assert!(matches!(&decoded.policy, PolicyPolicy::Unknown { kind, .. } if kind == "org.atgrp.policy"));
    let encoded = serde_json::to_value(decoded).expect("group policy encodes in wrapper");
    assert_eq!(encoded, record);
    let policy: GroupPolicy = serde_json::from_value(encoded["policy"].clone()).expect("typed group grants decode");
    assert_eq!(policy.public_read, Some(true));
    assert_eq!(policy.grants.first().map(|grant| grant.role.as_str()), Some("member"));
}
