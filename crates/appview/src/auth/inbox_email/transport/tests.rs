mod wire;

use super::{Relay, load};

const SMTP: &str = "smtps://mailer%40motet.test:sample%23password@relay.test:465";
const SENDER: &str = "Motet <alerts@motet.test>";
const ORIGIN: &str = "https://motet.test";
const RECIPIENT: &str = "reader+mail@example.test";

/// A group-readable mount or a malformed file must stop startup without
/// printing the relay credentials or the sender address in the diagnostic.
#[cfg(unix)]
#[test]
fn the_mail_loader_requires_private_files_and_redacts_bad_input() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let url = dir.path().join("smtp-url");
    let sender = dir.path().join("sender");
    for (path, value) in [(&url, SMTP), (&sender, SENDER)] {
        fs::write(path, value).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let rejected = || {
        let error = load(dir.path(), ORIGIN).err().unwrap();
        let report = format!("{error:?}");
        for private in ["sample", "relay.test", "alerts@motet.test"] {
            assert!(!report.contains(private));
        }
    };
    assert!(load(dir.path(), ORIGIN).is_ok());
    for path in [&url, &sender] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o640)).unwrap();
        rejected();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fs::write(&url, SMTP.replace("smtps:", "smtp:")).unwrap();
    rejected();
    fs::write(&url, SMTP).unwrap();
    fs::write(&sender, format!("{SENDER}\nBcc: other@motet.test")).unwrap();
    rejected();
}

#[test]
fn only_the_intended_recipient_gets_the_code_and_it_never_appears_in_headers_or_links() {
    let relay = Relay::new(SMTP, SENDER, ORIGIN).unwrap();
    let message = relay.verification(RECIPIENT, "00123456").unwrap();
    assert_eq!(message.envelope().from().unwrap().to_string(), "alerts@motet.test");
    assert_eq!(
        message.envelope().to(),
        &[RECIPIENT.parse::<lettre::Address>().unwrap()]
    );
    check_verification(&String::from_utf8(message.formatted()).unwrap());
}

fn check_verification(mail: &str) {
    let (headers, body) = mail.split_once("\r\n\r\n").unwrap();
    assert!(!headers.contains("00123456"));
    assert!(body.contains("00123456"));
    assert!(body.contains("15 minutes"));
    assert!(!body.contains(RECIPIENT));
    assert!(!mail.contains("://"));
    assert!(!mail.contains("password"));
}

#[test]
fn reminders_link_to_the_inbox_and_opt_out_without_embedding_a_reader_or_post() {
    let relay = Relay::new("smtp://mailer:sample@relay.test:587?tls=required", SENDER, ORIGIN).unwrap();
    let mail = String::from_utf8(relay.reminder(RECIPIENT).unwrap().formatted()).unwrap();
    check_reminder(&mail);
}

fn check_reminder(mail: &str) {
    let (_, body) = mail.split_once("\r\n\r\n").unwrap();
    assert!(body.contains("unread public posts"));
    assert!(!body.contains("00123456"));
    let links = body.lines().filter(|line| line.contains("://"));
    assert!(links.eq(["https://motet.test/inbox", "https://motet.test/settings#notifications"]));
    assert!(!body.contains(RECIPIENT));
    assert!(!mail.contains("did:"));
    assert!(!mail.contains("relay.test"));
    assert!(!mail.contains("sample"));
}

#[test]
fn input_cannot_add_a_recipient_or_supply_other_message_content() {
    let relay = Relay::new(SMTP, SENDER, ORIGIN).unwrap();
    for invalid in [
        "reader@example.test,other@example.test",
        "reader@example.test\r\nBcc: other@example.test",
        "reader@example.test\n",
    ] {
        assert!(relay.reminder(invalid).is_err());
        assert!(Relay::new(SMTP, invalid, ORIGIN).is_err());
    }
    assert!(relay.verification(RECIPIENT, "12345678\nhttps://other.test").is_err());
    assert!(relay.verification(RECIPIENT, "1234\n567").is_err());
}

#[test]
fn invalid_links_and_unsafe_relay_modes_fail_at_startup_without_echoing_credentials() {
    assert!(Relay::new("smtps://mailer:sample@relay.test", SENDER, ORIGIN).is_ok());
    for origin in [
        "http://motet.test",
        "https://motet.test:8080",
        "https://motet.test@other.test",
        "https://motet.test?reader=1",
        "https://motet.test/settings",
    ] {
        assert!(Relay::new(SMTP, SENDER, origin).is_err());
    }
    for url in [
        "smtp://mailer:sample@relay.test:587",
        "smtp://mailer:sample@relay.test:587?tls=opportunistic",
        "smtp://mailer:sample@relay.test:25?tls=required",
        "smtp://mailer:sample@relay.test:587?tls=required&tls=opportunistic",
        "smtps://relay.test",
        "smtps://mailer@relay.test",
        "smtps://:sample@relay.test",
        "smtps://mailer:sample@relay.test#fragment",
        "smtps://mailer:sample@relay.test/other.test",
        "smtps://mailer:sample%00extra@relay.test",
        "smtps://mailer:sample%FF@relay.test",
        "smtps://mailer:sample%ZZ@relay.test",
    ] {
        let error = Relay::new(url, SENDER, ORIGIN).err().unwrap();
        let report = format!("{error:?}");
        assert!(!report.contains("sample"));
        assert!(!report.contains("relay.test"));
        assert!(!report.contains("alerts@motet.test"));
    }
}
