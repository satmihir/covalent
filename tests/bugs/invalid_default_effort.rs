use crate::common::Covalent;
use std::net::{TcpListener, TcpStream};
use std::process::Stdio;
use std::time::{Duration, Instant};

#[test]
fn unsupported_configured_effort_is_reported_before_serving_chats() {
    // Use a private HOME and fake provider. Unlike an invalid effort supplied to
    // the chat API, these settings formerly reached the provider only on first use.
    let mut fixture = Covalent::start(vec![]);
    fixture.stop();
    for (model_key, effort_key, model, effort) in [
        ("COVALENT_MODEL", "COVALENT_EFFORT", "gpt-6-luna", "invalid"),
        ("COVALENT_MODEL", "COVALENT_EFFORT", "gpt-6.1-sol", "none"),
        (
            "COVALENT_TITLE_MODEL",
            "COVALENT_TITLE_EFFORT",
            "gpt-6-luna",
            "invalid",
        ),
        (
            "COVALENT_TITLE_MODEL",
            "COVALENT_TITLE_EFFORT",
            "gpt-6.1-sol",
            "none",
        ),
        // The title model also defers to REAGENT_MODEL when not specified.
        (
            "REAGENT_MODEL",
            "COVALENT_TITLE_EFFORT",
            "gpt-6.1-sol",
            "none",
        ),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let mut child = fixture
            .command(&[])
            .env("COVALENT_PORT", address.port().to_string())
            .env("COVALENT_TITLE_MODEL", "")
            .env(model_key, model)
            .env(effort_key, effort)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if TcpStream::connect(address).is_ok() {
                child.kill().unwrap();
                let output = child.wait_with_output().unwrap();
                panic!("server accepted {effort_key}={effort} for {model} instead of reporting the bad setting: {}", String::from_utf8_lossy(&output.stderr));
            }
            assert!(
                Instant::now() < deadline,
                "server neither refused nor started"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains(effort_key) && error.contains(model) && error.contains(effort),
            "{error}"
        );
    }
    // An unlisted model can deliberately be served by a compatible gateway.
    // Do not reject its effort based only on its absence from the catalog.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let mut child = fixture
        .command(&[])
        .env("COVALENT_PORT", address.port().to_string())
        .env("COVALENT_MODEL", "gpt-private-model")
        .env("COVALENT_EFFORT", "gateway-effort")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        assert!(
            child.try_wait().unwrap().is_none(),
            "unlisted model was refused"
        );
        if TcpStream::connect(address).is_ok() {
            break;
        }
        assert!(Instant::now() < deadline, "server did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
