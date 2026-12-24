use crate::common::Covalent;
use reqwest::blocking::Client;
use reqwest::redirect::Policy;

#[test]
fn signing_in_returns_to_the_requested_chat_or_session_view() {
    let app = Covalent::start(vec![]);
    let chat = app.chat();
    let client = Client::builder()
        .no_proxy()
        .redirect(Policy::none())
        .build()
        .unwrap();
    for path in [format!("/c/{chat}"), "/s/0123456789abcdef".to_string()] {
        // Follow a link in a browser without a cookie, then submit the sign-in form.
        let first = client.get(format!("{}{path}", app.url)).send().unwrap();
        assert_eq!(first.status().as_u16(), 303);
        let login = first.headers()["location"].to_str().unwrap();
        assert!(login.starts_with("/login?"), "{login}");
        let page = client
            .get(format!("{}{login}", app.url))
            .send()
            .unwrap()
            .text()
            .unwrap();
        assert!(page.contains(&format!("value=\"{path}\"")), "{page}");
        let encoded = path.replace('/', "%2F");
        let wrong = client
            .post(format!("{}/login", app.url))
            .header("content-type", "application/x-www-form-urlencoded")
            .body(format!("token=wrong&next={encoded}"))
            .send()
            .unwrap();
        let body = wrong.text().unwrap();
        assert!(body.contains("not this Covalent's token"));
        assert!(body.contains(&format!("value=\"{path}\"")), "{body}");
        let correct = client
            .post(format!("{}/login", app.url))
            .header("content-type", "application/x-www-form-urlencoded")
            .body(format!("token={}&next={encoded}", app.token))
            .send()
            .unwrap();
        assert_eq!(correct.status().as_u16(), 303);
        assert_eq!(correct.headers()["location"].to_str().unwrap(), path);
        let cookie = correct.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        assert_eq!(
            client
                .get(format!("{}{path}", app.url))
                .header("cookie", cookie)
                .send()
                .unwrap()
                .status()
                .as_u16(),
            200
        );
    }
    // A caller cannot turn the sign-in response into a redirect to another site.
    for next in [
        "%2F%2Fevil.example",
        "https%3A%2F%2Fevil.example",
        "%2Fc%2Fbad",
    ] {
        let response = client
            .post(format!("{}/login", app.url))
            .header("content-type", "application/x-www-form-urlencoded")
            .body(format!("token={}&next={next}", app.token))
            .send()
            .unwrap();
        assert_eq!(response.headers()["location"], "/");
    }
}
