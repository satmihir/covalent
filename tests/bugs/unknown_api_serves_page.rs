use crate::common::Covalent;
use serde_json::Value;

#[test]
fn unknown_api_paths_are_errors_not_the_frontend() {
    let app = Covalent::start(vec![]);
    // A typo or a trailing slash in a script must not be mistaken for a successful API call.
    for path in [
        "/api",
        "/api/",
        "/api/typo",
        "/api/chats/",
        "/api/chats/not-an-id/missing",
    ] {
        for method in ["GET", "POST", "PUT", "DELETE", "PATCH"] {
            let response = app.request(method, path).send().unwrap();
            assert_eq!(response.status().as_u16(), 404, "{method} {path}");
            let body: Value = response.json().unwrap();
            assert_eq!(body["error"], "not_found", "{method} {path}: {body}");
            assert!(body["message"].as_str().is_some_and(|m| !m.is_empty()));
        }
    }
    // A known path with the wrong method remains a failure, not the SPA.
    assert_eq!(
        app.request("POST", "/api/models")
            .send()
            .unwrap()
            .status()
            .as_u16(),
        405
    );
    assert_eq!(
        app.request("GET", "/api/models")
            .send()
            .unwrap()
            .status()
            .as_u16(),
        200
    );

    // The API fallback is still subject to the same access-token and origin checks.
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap();
    for path in ["/api", "/api/typo"] {
        let response = client.get(format!("{}{path}", app.url)).send().unwrap();
        assert_eq!(response.status().as_u16(), 401, "{path}");
        assert_eq!(response.json::<Value>().unwrap()["error"], "unauthorized");
        let response = app
            .request("GET", path)
            .header("Origin", "https://elsewhere.example")
            .send()
            .unwrap();
        assert_eq!(response.status().as_u16(), 403, "{path}");
    }
    // Existing static assets, including voice assets, are still served as files.
    let web = app.data().parent().unwrap().join("web");
    for (path, contents) in [
        ("assets/app.js", "app script"),
        ("vad/worklet.js", "voice script"),
    ] {
        let file = web.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, contents).unwrap();
        let response = app.request("GET", &format!("/{path}")).send().unwrap();
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(response.text().unwrap(), contents);
    }
    // Client-side page routes still receive the frontend rather than the API error.
    for path in ["/", "/s/123", "/vad/missing.js"] {
        let response = app.request("GET", path).send().unwrap();
        assert_eq!(response.status().as_u16(), 200, "{path}");
        assert!(
            response.text().unwrap().contains("<!doctype html>"),
            "{path}"
        );
    }
}
