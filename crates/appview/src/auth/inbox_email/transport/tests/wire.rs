//! The sink accepts one connection on a numeric loopback address. It never forwards mail.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::process::Command;
use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use lettre::transport::smtp::client::{Certificate, Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, Tokio1Executor};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject as _};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use tokio::net::TcpListener;
use tokio::task::spawn_blocking;

use super::super::{Mailer, SEND_TIMEOUT};
use super::{ORIGIN, RECIPIENT, Relay, SENDER, check_reminder, check_verification};

// Generate a fresh issuer, not a localhost exception or a host trust-store change.
fn certificates() -> (Arc<ServerConfig>, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("req.cnf"), "[req]\ndistinguished_name=dn\n[dn]\n").unwrap();
    let issue = |name: &str, extra: &[&str]| {
        let result = Command::new("openssl")
            .current_dir(dir.path())
            .args(["req", "-config", "req.cnf", "-new", "-x509", "-days", "1", "-noenc"])
            .args(["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1"])
            .args(["-subj", &format!("/CN={name}")])
            .args(["-keyout", &format!("{name}.key"), "-out", &format!("{name}.pem")])
            .args(extra)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "cannot issue disposable SMTP certificate: {}",
            String::from_utf8(result.stderr).unwrap()
        );
    };
    issue("issuer", &["-addext", "basicConstraints=critical,CA:TRUE,pathlen:0"]);
    issue(
        "sink",
        &[
            "-CA",
            "issuer.pem",
            "-CAkey",
            "issuer.key",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
            "-addext",
            "subjectAltName=IP:127.0.0.1",
        ],
    );
    let cert = CertificateDer::from_pem_file(dir.path().join("sink.pem")).unwrap();
    let key = PrivateKeyDer::from_pem_file(dir.path().join("sink.key")).unwrap();
    let server = ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .unwrap();
    (Arc::new(server), std::fs::read(dir.path().join("issuer.pem")).unwrap())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Exchange {
    Check,
    Verification,
    Reminder,
    LostReply,
    Untrusted,
    MissingUpgrade,
}

impl Exchange {
    fn starttls(self) -> bool {
        matches!(self, Self::Reminder | Self::MissingUpgrade)
    }

    // Production accepts DNS names and a fixed submission port. Connect to neither:
    // keep the same lettre URL modes but use the sink's numeric address and port.
    fn relay(self, port: u16, issuer: &[u8]) -> Relay {
        let account = "mailer%40motet.test:sample%23password@127.0.0.1";
        let url = if self.starttls() {
            format!("smtp://{account}:{port}?tls=required")
        } else {
            format!("smtps://{account}:{port}")
        };
        let mut builder = AsyncSmtpTransport::<Tokio1Executor>::from_url(&url).unwrap();
        if !matches!(self, Self::Untrusted | Self::MissingUpgrade) {
            let tls = TlsParameters::builder(Ipv4Addr::LOCALHOST.to_string())
                .add_root_certificate(Certificate::from_pem(issuer).unwrap())
                .build()
                .unwrap();
            builder = builder.tls(if self.starttls() {
                Tls::Required(tls)
            } else {
                Tls::Wrapper(tls)
            });
        }
        Relay {
            smtp: builder.timeout(Some(SEND_TIMEOUT)).build(),
            sender: SENDER.parse().unwrap(),
            origin: ORIGIN.to_owned(),
        }
    }
}

fn command(input: &mut impl BufRead) -> String {
    let mut line = String::new();
    input.read_line(&mut line).unwrap();
    assert!(line.ends_with("\r\n"));
    line.truncate(line.len() - 2);
    line
}

fn reply(stream: &mut BufReader<impl Read + Write>, text: &str) {
    writeln!(stream.get_mut(), "{text}\r").unwrap();
    stream.get_mut().flush().unwrap();
}

fn greet(stream: &mut BufReader<impl Read + Write>) {
    reply(stream, "220 sink.test ESMTP");
    assert!(command(stream).starts_with("EHLO "));
}

fn finish(stream: &mut BufReader<impl Read + Write>) {
    let mut line = String::new();
    match stream.read_line(&mut line) {
        Ok(0) => {}
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => {}
        Ok(_) => {
            assert_eq!(line, "QUIT\r\n");
            reply(stream, "221 bye");
        }
        Err(error) => panic!("SMTP disconnect: {error}"),
    }
}

fn receive(socket: TcpStream, server: Arc<ServerConfig>, exchange: Exchange) {
    socket.set_nonblocking(false).unwrap();
    socket.set_read_timeout(Some(SEND_TIMEOUT)).unwrap();
    socket.set_write_timeout(Some(SEND_TIMEOUT)).unwrap();
    let mut plain = BufReader::new(socket);
    if exchange.starttls() {
        greet(&mut plain);
        if exchange == Exchange::MissingUpgrade {
            reply(&mut plain, "250-sink.test\r\n250 AUTH PLAIN");
            finish(&mut plain);
            return;
        }
        reply(&mut plain, "250-sink.test\r\n250 STARTTLS");
        assert_eq!(command(&mut plain), "STARTTLS");
        reply(&mut plain, "220 start TLS");
    }
    let mut socket = plain.into_inner();
    let mut tls = ServerConnection::new(server).unwrap();
    if exchange == Exchange::Untrusted {
        let error = tls.complete_io(&mut socket).expect_err("client trusted an unknown CA");
        assert!(tls.protocol_version().is_some(), "client did not negotiate TLS");
        assert!(matches!(
            error.kind(),
            ErrorKind::InvalidData | ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset
        ));
        return;
    }
    let mut stream = BufReader::new(StreamOwned::new(tls, socket));
    if exchange.starttls() {
        assert!(command(&mut stream).starts_with("EHLO "));
    } else {
        greet(&mut stream);
    }
    reply(&mut stream, "250-sink.test\r\n250 AUTH PLAIN");
    let token = STANDARD.encode(b"\0mailer@motet.test\0sample#password");
    assert_eq!(command(&mut stream), format!("AUTH PLAIN {token}"));
    reply(&mut stream, "235 accepted");
    if exchange == Exchange::Check {
        assert_eq!(command(&mut stream), "NOOP");
        reply(&mut stream, "250 connected");
        finish(&mut stream);
        return;
    }
    assert_eq!(command(&mut stream), "MAIL FROM:<alerts@motet.test>");
    reply(&mut stream, "250 sender");
    assert_eq!(command(&mut stream), format!("RCPT TO:<{RECIPIENT}>"));
    reply(&mut stream, "250 recipient");
    assert_eq!(command(&mut stream), "DATA");
    reply(&mut stream, "354 continue");
    let mut mail = String::new();
    loop {
        let start = mail.len();
        assert!(stream.read_line(&mut mail).unwrap() > 0);
        if mail.get(start..) == Some(".\r\n") {
            mail.truncate(start);
            break;
        }
    }
    if exchange == Exchange::Verification {
        check_verification(&mail);
    } else {
        check_reminder(&mail);
    }
    if exchange != Exchange::LostReply {
        reply(&mut stream, "250 accepted");
        finish(&mut stream);
    }
}

async fn exercise(exchange: Exchange, server: &Arc<ServerConfig>, issuer: &[u8]) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let relay = exchange.relay(listener.local_addr().unwrap().port(), issuer);
    let sending = async {
        if exchange == Exchange::Check {
            relay.check().await.map_err(|_| ())
        } else if exchange == Exchange::Verification {
            relay.verify(RECIPIENT, "00123456").await
        } else {
            relay.remind(RECIPIENT).await
        }
    };
    tokio::pin!(sending);
    let socket = tokio::select! {
        accepted = listener.accept() => accepted.unwrap().0.into_std().unwrap(),
        _ = &mut sending => panic!("mail attempt did not reach the sink"),
    };
    let server = Arc::clone(server);
    let sink = spawn_blocking(move || receive(socket, server, exchange));
    let result = tokio::select! {
        biased;
        _ = listener.accept() => panic!("a single send opened another connection"),
        result = sending => result,
    };
    sink.await.unwrap();
    assert_eq!(
        result.is_ok(),
        matches!(exchange, Exchange::Check | Exchange::Verification | Exchange::Reminder)
    );
}

/// A relay that offers AUTH without STARTTLS, or presents an untrusted
/// certificate, must not receive credentials or mail.
#[tokio::test]
#[ignore = "integration: disposable OpenSSL certificates and loopback SMTP"]
async fn credentials_require_authenticated_tls() {
    let (server, issuer) = spawn_blocking(certificates).await.unwrap();
    exercise(Exchange::Untrusted, &server, &issuer).await;
    exercise(Exchange::MissingUpgrade, &server, &issuer).await;
}

/// Check both submission modes through the terminating dot. Reconnecting on
/// a missing final 250 could deliver a second copy of an accepted reminder.
#[tokio::test]
#[ignore = "integration: disposable OpenSSL certificates and loopback SMTP"]
async fn authenticated_mail_reaches_just_one_recipient_without_replaying_data() {
    let (server, issuer) = spawn_blocking(certificates).await.unwrap();
    exercise(Exchange::Check, &server, &issuer).await;
    exercise(Exchange::Verification, &server, &issuer).await;
    exercise(Exchange::Reminder, &server, &issuer).await;
    exercise(Exchange::LostReply, &server, &issuer).await;
}
