use super::*;
use crate::heard::Sent;

fn server() -> (Arc<Server>, mpsc::UnboundedReceiver<Value>) {
    server_with(false, "none")
}

fn server_with(only_chat: bool, chat: &str) -> (Arc<Server>, mpsc::UnboundedReceiver<Value>) {
    let (out, said) = mpsc::unbounded_channel();
    let server = Server {
        tools: Tools { options: vec![] },
        only_chat,
        chat_of: None,
        chat: Chat::at(std::env::temp_dir().join(format!("touchdown-{chat}-{}", std::process::id()))),
        out,
        session: Mutex::default(),
        running: Mutex::default(),
        asked: Mutex::default(),
        answers: Mutex::default(),
        number: AtomicU64::new(1),
    };
    (Arc::new(server), said)
}

async fn answer(server: &Arc<Server>, said: &mut mpsc::UnboundedReceiver<Value>, request: Value) -> Value {
    server.hear(&request.to_string());
    said.recv().await.unwrap()
}

fn meta(version: &str) -> Value {
    json!({"io.modelcontextprotocol/protocolVersion": version, "io.modelcontextprotocol/clientCapabilities": {"elicitation": {}}})
}

/// Taking `shop` back is asked of a person before anything else happens.
fn take_back() -> Value {
    json!({"server": "root@old", "name": "shop", "take_back": true})
}

#[tokio::test]
async fn a_client_of_today_needs_no_handshake() {
    let (server, mut said) = server();
    let discover = json!({"jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": {"_meta": meta(NEWEST)}});
    let found = answer(&server, &mut said, discover).await;
    assert_eq!(found["result"]["supportedVersions"], json!([NEWEST]));
    assert_eq!(found["result"]["resultType"], "complete");
    let list = json!({"jsonrpc": "2.0", "id": "a", "method": "tools/list", "params": {"_meta": meta(NEWEST)}});
    let list = answer(&server, &mut said, list).await;
    assert!(
        list["id"] == "a" && list["result"]["ttlMs"].is_u64() && list["result"]["tools"].as_array().unwrap().len() > 9
    );
    let other = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {"_meta": meta("1900-01-01")}});
    let other = answer(&server, &mut said, other).await;
    assert_eq!((&other["error"]["code"], &other["error"]["data"]["supported"]), (&json!(-32022), &json!([NEWEST])));
    let bare = answer(&server, &mut said, json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"})).await;
    assert_eq!(bare["error"]["code"], -32602);
}

#[tokio::test]
async fn a_client_of_yesterday_shakes_hands() {
    let (server, mut said) = server();
    for (asked, told) in [("2025-06-18", "2025-06-18"), ("2099-01-01", "2025-11-25")] {
        let params = json!({"protocolVersion": asked, "capabilities": {}, "clientInfo": {"name": "x", "version": "1"}});
        let hello =
            answer(&server, &mut said, json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": params}));
        assert_eq!(hello.await["result"]["protocolVersion"], told);
    }
    let list = answer(&server, &mut said, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await;
    assert!(list["result"]["tools"].is_array() && list["result"].get("resultType").is_none());
    let unknown = answer(&server, &mut said, json!({"jsonrpc": "2.0", "id": 2, "method": "prompts/list"})).await;
    assert_eq!(unknown["error"]["code"], -32601);
}

#[tokio::test]
async fn an_answer_counts_once_and_only_for_what_was_asked() {
    let (server, mut said) = server();
    let call = |more: Value| {
        let mut params = json!({"name": "settle", "arguments": take_back(), "_meta": meta(NEWEST)});
        params.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params})
    };
    let yes = json!({"allow": {"action": "accept", "content": {"name": "shop"}}});
    let mut state = async |server: &Arc<Server>| {
        let asked = answer(server, &mut said, call(json!({}))).await["result"].take();
        assert_eq!(asked["resultType"], "input_required");
        assert!(asked["inputRequests"]["allow"]["params"]["message"].as_str().unwrap().contains("is lost"));
        asked["requestState"].as_str().unwrap().to_owned()
    };
    let one = state(&server).await;
    let other = json!({"server": "root@old", "name": "other", "take_back": true});
    assert!(server.came_back(&one, "settle", &other, &yes["allow"]).is_err());
    assert!(server.came_back(&one, "settle", &take_back(), &yes["allow"]).is_err(), "it was used up");
    let one = state(&server).await;
    assert!(server.came_back(&one, "land", &take_back(), &yes["allow"]).is_err());
    for no in [json!({"action": "decline"}), json!({"action": "accept", "content": {"name": "shoe"}}), Value::Null] {
        let one = state(&server).await;
        assert!(server.came_back(&one, "settle", &take_back(), &no).is_err(), "{no}");
    }
    let one = state(&server).await;
    assert!(server.came_back(&one, "settle", &take_back(), &yes["allow"]).unwrap().contains("Take shop back"));
    let one = state(&server).await;
    let by_phone = json!({"action": "accept", "content": {"name": "Shop "}});
    assert!(
        server.came_back(&one, "settle", &take_back(), &by_phone).is_ok(),
        "it writes the first letter as a capital"
    );
    assert!(server.came_back("made up", "settle", &take_back(), &yes["allow"]).is_err());
    // An answer to no question allows nothing, and is asked for again.
    let asked = answer(&server, &mut said, call(json!({"inputResponses": yes}))).await;
    assert_eq!(asked["result"]["resultType"], "input_required");
}

#[tokio::test]
async fn a_client_of_yesterday_asks_the_person_too() {
    let (server, mut said) = server();
    let call = json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "settle", "arguments": take_back()}});
    let hello =
        |able: Value| json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"capabilities": able}});
    answer(&server, &mut said, hello(json!({"elicitation": {}}))).await;
    let asked = answer(&server, &mut said, call.clone()).await;
    assert_eq!(asked["method"], "elicitation/create");
    let no = json!({"jsonrpc": "2.0", "id": asked["id"], "result": {"action": "decline"}});
    let ended = answer(&server, &mut said, no).await;
    assert!(ended["id"] == 5 && ended["result"]["isError"] == true, "{ended}");
    // Cancelled while the person thinks: a late yes finds nobody.
    let asked = answer(&server, &mut said, call.clone()).await;
    server
        .hear(&json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 5}}).to_string());
    assert_eq!(said.recv().await.unwrap()["params"]["requestId"], asked["id"], "the question is taken away");
    server.hear(
        &json!({"jsonrpc": "2.0", "id": asked["id"], "result": {"action": "accept", "content": {"name": "shop"}}})
            .to_string(),
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(said.try_recv().is_err());
    // One that cannot ask says what the person can type.
    answer(&server, &mut said, hello(json!({}))).await;
    let told = answer(&server, &mut said, call).await["result"].take();
    assert!(told["isError"] == true && told["content"][0]["text"].as_str().unwrap().contains("--take-back"), "{told}");
}

#[tokio::test]
async fn arguments_that_do_not_fit_are_told_to_the_agent() {
    let (server, mut said) = server();
    let mut call = async |tool: &str, given: Value| {
        let params = json!({"name": tool, "arguments": given, "_meta": meta(NEWEST)});
        answer(&server, &mut said, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params})).await
    };
    for (tool, given) in [
        ("check", json!({})),
        ("check", json!({"server": "-oProxyCommand=x"})),
        ("check", json!({"server": "old", "ssh": "sh"})),
        ("settle", json!({"server": "old;reboot", "name": "shop"})),
        ("wait", json!({"name": "../x"})),
        ("fix", json!({"name": "shop", "command": "true\nland"})),
        ("approach", json!({"server": "old", "name": "x", "pause": 0})),
        ("approach", json!({"server": "old", "name": "x", "open": [80]})),
    ] {
        let told = call(tool, given.clone()).await;
        assert_eq!(told["result"]["isError"], true, "{tool} {given}: {told}");
    }
    assert_eq!(call("format", json!({})).await["error"]["code"], -32602);
}

#[tokio::test]
async fn who_sees_only_the_chat_allows_it_by_a_message() {
    let (server, mut said) = server_with(true, "chat");
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "settle", "arguments": take_back(), "_meta": meta(NEWEST)}});
    let mut told = async || {
        let told = answer(&server, &mut said, call.clone()).await["result"].take();
        assert!(told["isError"] == true, "it is no form: {told}");
        told["content"][0]["text"].as_str().unwrap().to_owned()
    };
    // Nobody tells us what they send, so a terminal is all there is.
    assert!(told().await.contains("touchdown settle 'root@old' --name shop --take-back"));
    let sent = |message: &str, shown: &str| Sent { message: message.into(), shown: shown.into(), ..Sent::default() };
    server.chat.hear(&sent("take the shop back", "")).unwrap();
    for _ in 0..2 {
        let told = told().await;
        assert!(told.contains("is lost") && told.contains("next message: shop"), "{told}");
    }
    let question = "Take shop back to root@old? The old server serves again, as it was when it landed. What people did on \
                    the new server since then is lost.";
    server.chat.hear(&sent("Shop", question)).unwrap();
    assert!(server.chat.allowed("shop", question));
    assert!(told().await.contains("next message: shop"), "it counts once");
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("touchdown-chat-{}", std::process::id())));
}
