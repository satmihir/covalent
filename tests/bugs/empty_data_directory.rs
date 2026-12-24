use crate::common::{Covalent, Reply};
use serde_json::{json, Value};
use std::net::TcpListener;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

#[test]
fn empty_data_directory_keeps_the_default_chat_store() {
    // Give the real server a private HOME and scripted model. Its normal fixture
    // server is stopped; the two openings below differ only in the data setting.
    let mut fixture = Covalent::start(vec![Reply::text("Saved.")]);
    fixture.stop();
    struct Server(Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let start = |empty: bool| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut command = fixture.command(&[]);
        command.env("COVALENT_PORT", port.to_string());
        if empty {
            command.env("COVALENT_DATA_DIR", "");
        } else {
            command.env_remove("COVALENT_DATA_DIR");
        }
        let mut child = Server(
            command
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let url = format!("http://127.0.0.1:{port}");
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            if client.get(format!("{url}/api/chats")).send().is_ok() {
                break;
            }
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "server exited before listening"
            );
            assert!(Instant::now() < until, "server did not start");
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut token = fixture.command(&["token"]);
        if empty {
            token.env("COVALENT_DATA_DIR", "");
        } else {
            token.env_remove("COVALENT_DATA_DIR");
        }
        let token = token.output().unwrap();
        assert!(token.status.success());
        (
            child,
            url,
            String::from_utf8(token.stdout).unwrap().trim().to_owned(),
        )
    };
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let (first, url, token) = start(false);
    let response: Value = client
        .post(format!("{url}/api/chats"))
        .bearer_auth(&token)
        .json(&json!({}))
        .send()
        .unwrap()
        .json()
        .unwrap();
    let id = response["chat"]["id"].as_str().unwrap().to_owned();
    let status = client
        .post(format!("{url}/api/chats/{id}/messages"))
        .bearer_auth(&token)
        .json(&json!({"request_id":"first-message", "text":"Keep my project notes"}))
        .send()
        .unwrap()
        .status();
    assert!(status.is_success());
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let thread: Value = client
            .get(format!("{url}/api/chats/{id}"))
            .bearer_auth(&token)
            .send()
            .unwrap()
            .json()
            .unwrap();
        if thread["messages"][1]["status"] == "complete" {
            break;
        }
        assert!(Instant::now() < until, "reply did not finish: {thread}");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(first);

    // Empty is a common service-environment value, not a request for a fresh
    // store in the service's working directory. Existing devices must still work.
    let (second, url, new_token) = start(true);
    let response = client
        .get(format!("{url}/api/chats/{id}"))
        .bearer_auth(&token)
        .send()
        .unwrap();
    let status = response.status();
    let thread: Value = response.json().unwrap();
    drop(second);
    assert_eq!(
        new_token, token,
        "the access token changed with an empty data setting"
    );
    assert!(
        status.is_success(),
        "the existing chat disappeared: {thread}"
    );
    assert_eq!(thread["messages"][0]["text"], "Keep my project notes");
    assert_eq!(thread["messages"][1]["text"], "Saved.");
}
