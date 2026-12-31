use super::*;

/// The same owner receipt serves two screens. Returning play to the setup
/// URL would disclose a creation attempt and resume the wrong workflow.
#[test]
fn owner_reentry_returns_to_the_requesting_screen_without_leaking_a_receipt_to_play() {
    let owner = SessionRef::from_db(&[42; 32]).unwrap();
    let attempt = Uuid::new_v4();
    let origin = "https://app.example.test";
    let world = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
    let resume = serde_json::from_str(r#""play""#).unwrap();
    let play = Intent::from_created_world(owner, attempt, world, Some(resume)).unwrap();
    let setup = Intent::from_created_world(owner, attempt, world, None).unwrap();
    let restored: Target = serde_json::from_value(serde_json::to_value(play.target).unwrap()).unwrap();
    assert_eq!(restored.space(), setup.target.space());
    let delegate = Target::DelegateOpen(members(world).unwrap());
    for status in ["granted", "denied", "retry"] {
        for target in [&restored, &delegate] {
            let url = target.resume(origin, attempt, status).unwrap();
            assert_eq!(url.as_str(), format!("{origin}/play/continue?consent={status}"));
        }
        let setup_url = setup.target.resume(origin, attempt, status).unwrap();
        assert_eq!(setup_url.path(), "/new-world");
        assert!(
            setup_url
                .query_pairs()
                .any(|(key, value)| key == "consentAttempt" && value == attempt.to_string())
        );
    }
    assert!(serde_json::from_str::<OwnerResume>(r#""https://other.example/""#).is_err());
}
