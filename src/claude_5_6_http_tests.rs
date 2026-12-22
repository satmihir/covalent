// Exercise the real re:agent catalog and session launch against a loopback Anthropic API.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a re:agent catalog with Claude 5.6; enable when bumping the pin"]
async fn claude_5_6_catalog_and_session_launch() {
    use reagent::session_api::HostToolCall;

    const MODELS: [(&str, &str); 2] =
        [("claude-opus-5-6", "Opus"), ("claude-sonnet-5-6", "Sonnet")];
    const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
    const KEY: &str = "offline-claude-5-6-fixture";

    if std::env::var_os(CHILD).is_none() {
        let root = tempfile::tempdir_in("/tmp").unwrap();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let fake = Router::new()
            .route("/v1/messages", post(claude_5_6_reply))
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, fake).await.unwrap() });
        let env = [
            (
                "COVALENT_CLAUDE_TEST_ROOT",
                root.path().display().to_string(),
            ),
            (
                "GIT_CONFIG_GLOBAL",
                root.path().join("gitconfig").display().to_string(),
            ),
            (
                "XDG_CONFIG_HOME",
                root.path().join("config").display().to_string(),
            ),
            ("ANTHROPIC_API_KEY", KEY.into()),
            ("ANTHROPIC_AUTH_TOKEN", String::new()),
            ("REAGENT_ANTHROPIC_API_KEY_COMMAND", String::new()),
            ("REAGENT_ANTHROPIC_AUTH_TOKEN_COMMAND", String::new()),
            ("REAGENT_ANTHROPIC_BASE_URL", endpoint.clone()),
            ("REAGENT_ANTHROPIC_MODEL_PREFIX", String::new()),
            ("REAGENT_MODEL", String::new()),
            ("OPENAI_API_KEY", KEY.into()),
            ("REAGENT_OPENAI_API_KEY_COMMAND", String::new()),
            ("REAGENT_OPENAI_AUTH", "key".into()),
            ("REAGENT_OPENAI_BASE_URL", endpoint),
            ("API_PROXY_URL", String::new()),
            ("NO_PROXY", "127.0.0.1".into()),
            ("no_proxy", "127.0.0.1".into()),
        ];
        isolated("http::tests::claude_5_6_catalog_and_session_launch", &env);
        server.abort();
        let requests = seen.lock().unwrap();
        let expected: Vec<_> = MODELS
            .iter()
            .flat_map(|&(model, _)| EFFORTS.map(|effort| json!([model, effort])))
            .collect();
        assert_eq!(*requests, expected);
        return;
    }

    let root = PathBuf::from(std::env::var_os("COVALENT_CLAUDE_TEST_ROOT").unwrap());
    let coding = crate::coding::tests::coding(&root);
    let chats = Chats::with_coding(
        Store::open(&coding.data.join("covalent.db")).unwrap(),
        launch(&coding.data),
        coding.clone(),
    );
    let app = open(chats, None, &root.join("web"), &[]);
    let (status, picker) = call(&app, "GET", "/api/models", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{picker}");
    assert_eq!(picker["default"], "gpt-6.2-sol");
    assert_eq!(picker["default_effort"], "high");

    let tool = |name: &str, arguments: Value| {
        let (outcome, begun) = crate::tools::answer(
            &coding,
            &HostToolCall {
                name: name.into(),
                arguments,
                cancelled: Default::default(),
            },
        );
        assert!(outcome.ok, "{name}: {}", outcome.message);
        (outcome.data, begun)
    };
    let declared = crate::tools::models();
    for (model, family) in MODELS {
        let rows = picker["models"].as_array().unwrap();
        let row = rows
            .iter()
            .find(|entry| entry["id"] == model)
            .unwrap_or_else(|| {
                panic!("{model} is missing from /api/models; use the updated re:agent catalog")
            });
        assert_eq!(row["provider"], "anthropic");
        assert_eq!(row["family"], family);
        assert_eq!(row["version"], "5.6");
        assert_eq!(row["effort"], "medium");
        assert_eq!(row["efforts"], json!(EFFORTS));
        assert!(
            declared.contains(&format!(
                "{model} ({family} 5.6; efforts {})",
                EFFORTS.join(", ")
            )),
            "{declared}"
        );

        let (defaults, _) = tool("reagent_settings", json!({"model": model}));
        assert_eq!(defaults["model"], model);
        assert_eq!(defaults["effort"], "medium");
        let (status, created) = call(&app, "POST", "/api/chats", json!({"model": model})).await;
        assert_eq!(status, StatusCode::OK, "{created}");
        assert_eq!(created["chat"]["model"], model);
        assert_eq!(created["chat"]["effort"], "medium");
        let path = format!(
            "/api/chats/{}/model",
            created["chat"]["id"].as_str().unwrap()
        );

        for effort in EFFORTS {
            let selection = json!({"model": model, "effort": effort});
            let (status, switched) = call(&app, "POST", &path, selection.clone()).await;
            assert_eq!(status, StatusCode::OK, "{switched}");
            assert_eq!(switched["chat"]["model"], model);
            assert_eq!(switched["chat"]["effort"], effort);
            let (resolved, _) = tool("reagent_settings", selection);
            assert_eq!(resolved["model"], model);
            assert_eq!(resolved["effort"], effort);
            let (started, begun) = tool(
                "session_start",
                json!({
                    "repo":"me/proj", "name":format!("{model}-{effort}"), "task":"Say ok.",
                    "model": resolved["model"], "effort": resolved["effort"],
                }),
            );
            assert_eq!(started["model"], model);
            assert_eq!(started["effort"], effort);
            assert_eq!(
                coding.ended(&begun.unwrap()).unwrap().reply.as_deref(),
                Some("ok")
            );
        }
    }
}

async fn claude_5_6_reply(
    State(seen): State<Arc<std::sync::Mutex<Vec<Value>>>>,
    Json(request): Json<Value>,
) -> impl IntoResponse {
    seen.lock().unwrap().push(json!([
        request["model"],
        request["output_config"]["effort"]
    ]));
    let events = [
        json!({"type":"message_start","message":{"id":"m","model":request["model"],"content":[],"usage":{"input_tokens":1}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":"ok"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}),
        json!({"type":"message_stop"}),
    ];
    let body: String = events
        .iter()
        .map(|event| {
            format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap()
            )
        })
        .collect();
    ([(header::CONTENT_TYPE, "text/event-stream")], body)
}
