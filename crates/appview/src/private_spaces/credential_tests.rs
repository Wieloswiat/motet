use atproto_space::credential::{create_delegation_token, create_space_credential};

use super::*;

const WORLD: &str = "did:plc:aaaaaaaaaaaaaaaaaaaaaaaa";
const MEMBER: &str = "did:plc:bbbbbbbbbbbbbbbbbbbbbbbb";
const CLIENT: &str = "https://app.example.org/oauth/client-metadata.json";

fn members() -> SpaceUri {
    format!("at:space/{WORLD}/{MEMBERS}/self")
        .parse()
        .expect("members Space")
}

fn scene() -> SpaceUri {
    format!("at:space/{WORLD}/{MEMBERS_SCENE}/3k5c5oqqa2222")
        .parse()
        .expect("scene Space")
}

/// The same valid signing key cannot substitute a World-origin delegation or
/// authorize a different Space. The authenticated session fixes the issuer.
#[test]
fn delegation_must_be_for_this_member_and_space() {
    let key = generate_key(KeyType::K256Private).expect("member key");
    let public = to_public(&key).expect("member verifying key");
    let token = create_delegation_token(MEMBER, &members(), &key, 60).expect("member delegation");
    verify_delegation(&token, MEMBER, &members(), &public).expect("authorized shape");
    let world_token = create_delegation_token(WORLD, &members(), &key, 60).expect("same-key World delegation");
    assert!(matches!(
        verify_delegation(&world_token, MEMBER, &members(), &public),
        Err(Error::Delegation)
    ));
    assert!(matches!(
        verify_delegation(&token, MEMBER, &scene(), &public),
        Err(Error::Delegation)
    ));
    let wrong_key = to_public(&generate_key(KeyType::K256Private).expect("another signer")).expect("other public key");
    assert!(matches!(
        verify_delegation(&token, MEMBER, &members(), &wrong_key),
        Err(Error::Delegation)
    ));
}

/// A World signature alone does not permit transferring a credential between
/// apps, Spaces or holders; an anonymous exchange must fail, even if signed.
#[test]
fn credential_must_name_this_app_space_and_fresh_binding() {
    let key = generate_key(KeyType::K256Private).expect("World key");
    let public = to_public(&key).expect("World verifying key");
    let binding = generate_key(KeyType::P256Private).expect("binding key");
    let kid = to_public(&binding).expect("binding public key").to_string();
    let space = members();
    let mint = |client| {
        create_space_credential(WORLD, &space, &kid, client, &key, 600)
            .expect("signed fixture")
            .token
    };
    verify_minted(mint(Some(CLIENT)), binding.clone(), CLIENT, &space, &public).expect("exact credential");
    for other in [None, Some("https://other.example.org/oauth/client-metadata.json")] {
        assert!(matches!(
            verify_minted(mint(other), binding.clone(), CLIENT, &space, &public),
            Err(Error::Credential)
        ));
    }
    assert!(matches!(
        verify_minted(mint(Some(CLIENT)), binding, CLIENT, &scene(), &public),
        Err(Error::Credential)
    ));
    let wrong = generate_key(KeyType::P256Private).expect("unrelated binding");
    assert!(matches!(
        verify_minted(mint(Some(CLIENT)), wrong, CLIENT, &space, &public),
        Err(Error::Credential)
    ));
}
