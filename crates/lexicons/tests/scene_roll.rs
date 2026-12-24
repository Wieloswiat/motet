use motet_lexicons::at_motet_pilot_dicedefs::{Request, Result as Roll};
use serde_json::json;

/// The same total can hide a missing die, a different rule, or a modifier
/// inserted by the author. Never present those as the requested World roll.
#[test]
fn a_scene_roll_accounts_for_each_requested_die_and_only_the_agreed_modifier() {
    let mut request: Request = serde_json::from_value(json!({"count":2,"sides":6,"modifier":-3})).unwrap();
    let roll: Roll = serde_json::from_value(json!({
        "count":2,"sides":6,"modifier":-3,"faces":[2,6],"total":5
    }))
    .unwrap();
    assert!(roll.matches_request(&request));
    for faces in [vec![8], vec![1, 7], vec![0, 3, 5], vec![2, 5], vec![i64::MAX, 1]] {
        assert!(!Roll { faces, ..roll.clone() }.matches_request(&request));
    }
    let mut changed = roll;
    changed.sides = 8;
    assert!(!changed.matches_request(&request));
    request.sides = 8;
    request.extra.insert("keepHighest".into(), json!(1));
    assert!(!changed.matches_request(&request));
}
