//! The client's requests and how it reads the answers, against a mock qBittorrent.

use qbittorrent::{Client, Error, MainData};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_string, body_string_contains, header, method, path, query_param},
};

/// A mock server and a client pointed at it.
#[expect(clippy::unwrap_used, reason = "the mock server's URI is always a valid host")]
async fn setup() -> (MockServer, Client) {
    let server = MockServer::start().await;
    let client = Client::new(&server.uri()).unwrap();
    (server, client)
}

/// Answer `verb` requests to `route` with `status`, expecting exactly one.
async fn expect(server: &MockServer, verb: &str, route: &str, status: u16) {
    Mock::given(method(verb))
        .and(path(route))
        .respond_with(ResponseTemplate::new(status))
        .expect(1)
        .mount(server)
        .await;
}

#[test]
fn rejects_hosts_that_arent_http() {
    assert!(matches!(Client::new("ftp://example.com"), Err(Error::InvalidHost(_))));
    assert!(matches!(Client::new("not a url"), Err(Error::InvalidHost(_))));
    assert!(Client::new("https://example.com").is_ok());
}

#[tokio::test]
async fn logs_in_with_the_credentials_and_a_matching_referer() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/api/v2/auth/login"))
        .and(header("referer", format!("{}/", server.uri())))
        .and(body_string("username=admin&password=p%40ss+word"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Ok."))
        .expect(1)
        .mount(&server)
        .await;

    client.login("admin", "p@ss word").await.unwrap();
}

#[tokio::test]
async fn keeps_the_hosts_sub_path() {
    let server = MockServer::start().await;
    let client = Client::new(&format!("{}/qbt", server.uri())).unwrap();
    Mock::given(method("POST"))
        .and(path("/qbt/api/v2/auth/login"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Ok."))
        .expect(1)
        .mount(&server)
        .await;

    client.login("admin", "secret").await.unwrap();
}

#[tokio::test]
async fn reports_wrong_credentials() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/api/v2/auth/login"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Fails."))
        .mount(&server)
        .await;

    let result = client.login("admin", "wrong").await;
    assert!(matches!(result, Err(Error::InvalidCredentials)), "{result:?}");
}

#[tokio::test]
async fn reports_a_banned_ip() {
    let (server, client) = setup().await;
    expect(&server, "POST", "/api/v2/auth/login", 403).await;

    let result = client.login("admin", "wrong").await;
    assert!(matches!(result, Err(Error::Banned)), "{result:?}");
}

#[tokio::test]
async fn reports_other_failed_logins_by_status() {
    let (server, client) = setup().await;
    expect(&server, "POST", "/api/v2/auth/login", 500).await;

    let result = client.login("admin", "secret").await;
    assert!(
        matches!(result, Err(Error::UnexpectedStatus(status)) if status == 500),
        "{result:?}"
    );
}

#[tokio::test]
async fn reports_an_expired_session() {
    let (server, client) = setup().await;
    expect(&server, "GET", "/api/v2/torrents/info", 403).await;

    let result = client.torrents().await;
    assert!(matches!(result, Err(Error::NotLoggedIn)), "{result:?}");
}

#[tokio::test]
async fn starts_and_stops_torrents_by_hash() {
    let (server, client) = setup().await;
    for action in ["start", "stop"] {
        Mock::given(method("POST"))
            .and(path(format!("/api/v2/torrents/{action}")))
            .and(body_string("hashes=a%7Cb"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
    }

    client.start(&["a", "b"]).await.unwrap();
    client.stop(&["a", "b"]).await.unwrap();
}

#[tokio::test]
async fn falls_back_to_qbittorrent_4s_resume_and_pause() {
    let (server, client) = setup().await;
    expect(&server, "POST", "/api/v2/torrents/start", 404).await;
    expect(&server, "POST", "/api/v2/torrents/resume", 200).await;
    expect(&server, "POST", "/api/v2/torrents/stop", 404).await;
    expect(&server, "POST", "/api/v2/torrents/pause", 200).await;

    client.start_all().await.unwrap();
    client.stop_all().await.unwrap();
}

#[tokio::test]
async fn deletes_torrents_with_or_without_their_files() {
    let (server, client) = setup().await;
    for delete_files in ["true", "false"] {
        Mock::given(method("POST"))
            .and(path("/api/v2/torrents/delete"))
            .and(body_string(format!("hashes=a&deleteFiles={delete_files}")))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
    }

    client.delete(&["a"], true).await.unwrap();
    client.delete(&["a"], false).await.unwrap();
}

#[tokio::test]
async fn adds_links_one_per_line() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/api/v2/torrents/add"))
        .and(body_string("urls=magnet%3A%3Fxt%3Da%0Amagnet%3A%3Fxt%3Db"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Ok."))
        .expect(1)
        .mount(&server)
        .await;

    client.add_urls(&["magnet:?xt=a", "magnet:?xt=b"]).await.unwrap();
}

#[tokio::test]
async fn reports_links_qbittorrent_couldnt_add() {
    // qBittorrent 4 says so in the body; qBittorrent 5 with a status.
    for response in [
        ResponseTemplate::new(200).set_body_string("Fails."),
        ResponseTemplate::new(409),
    ] {
        let (server, client) = setup().await;
        Mock::given(method("POST"))
            .and(path("/api/v2/torrents/add"))
            .respond_with(response)
            .mount(&server)
            .await;

        let result = client.add_urls(&["magnet:?xt=bad"]).await;
        assert!(matches!(result, Err(Error::NotAdded)), "{result:?}");
    }
}

#[tokio::test]
async fn limits_torrents_speeds() {
    let (server, client) = setup().await;
    for action in ["setDownloadLimit", "setUploadLimit"] {
        Mock::given(method("POST"))
            .and(path(format!("/api/v2/torrents/{action}")))
            .and(body_string("hashes=a%7Cb&limit=1024"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
    }

    client.set_download_limit(&["a", "b"], 1024).await.unwrap();
    client.set_upload_limit(&["a", "b"], 1024).await.unwrap();
}

#[tokio::test]
async fn limits_global_speeds() {
    let (server, client) = setup().await;
    for action in ["setDownloadLimit", "setUploadLimit"] {
        Mock::given(method("POST"))
            .and(path(format!("/api/v2/transfer/{action}")))
            .and(body_string("limit=2048"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
    }

    client.set_global_download_limit(2048).await.unwrap();
    client.set_global_upload_limit(2048).await.unwrap();
}

#[tokio::test]
async fn reports_an_expired_session_when_limiting_global_speeds() {
    let (server, client) = setup().await;
    expect(&server, "POST", "/api/v2/transfer/setDownloadLimit", 403).await;

    let result = client.set_global_download_limit(0).await;
    assert!(matches!(result, Err(Error::NotLoggedIn)), "{result:?}");
}

#[tokio::test]
async fn reads_global_speeds_and_limits() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/api/v2/transfer/info"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "dl_info_speed": 1,
            "up_info_speed": 2,
            "dl_info_data": 3,
            "up_info_data": 4,
            "dl_rate_limit": 5,
            "up_rate_limit": 6,
            "connection_status": "connected",
        })))
        .mount(&server)
        .await;

    let transfer = client.transfer_info().await.unwrap();
    assert_eq!(transfer.dl_info_speed, 1);
    assert_eq!(transfer.up_info_data, 4);
    assert_eq!(transfer.dl_rate_limit, 5);
    assert_eq!(transfer.up_rate_limit, 6);
}

#[tokio::test]
async fn syncs_from_the_last_response_id() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/api/v2/sync/maindata"))
        .and(query_param("rid", "0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "rid": 7,
            "full_update": true,
            "server_state": {
                "dl_info_speed": 1,
                "up_info_speed": 2,
                "dl_info_data": 3,
                "up_info_data": 4,
            },
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v2/sync/maindata"))
        .and(query_param("rid", "7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "rid": 8 })))
        .expect(1)
        .mount(&server)
        .await;

    let mut data = MainData::new();
    data.update(&client).await.unwrap();
    data.update(&client).await.unwrap();
    assert_eq!(data.transfer().map(|transfer| transfer.dl_info_speed), Some(1));
}

#[tokio::test]
async fn sends_the_session_cookie_after_logging_in() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/api/v2/auth/login"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("set-cookie", "SID=abc123; path=/")
                .set_body_string("Ok."),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v2/torrents/info"))
        .and(header("cookie", "SID=abc123"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .expect(1)
        .mount(&server)
        .await;

    client.login("admin", "secret").await.unwrap();
    assert_eq!(client.torrents().await.unwrap(), []);
}

#[tokio::test]
async fn sends_limits_as_whole_bytes() {
    let (server, client) = setup().await;
    Mock::given(method("POST"))
        .and(path("/api/v2/transfer/setUploadLimit"))
        .and(body_string_contains(format!("limit={}", u64::MAX)))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;

    client.set_global_upload_limit(u64::MAX).await.unwrap();
}

#[tokio::test]
async fn reads_the_share_ratio_limit_from_the_preferences() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/api/v2/app/preferences"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "max_ratio_enabled": true,
            "max_ratio": 1.5,
            "save_path": "/downloads",
        })))
        .expect(1)
        .mount(&server)
        .await;

    let prefs = client.preferences().await.unwrap();
    assert_eq!(prefs.share_ratio_limit(), Some(1.5));
}

#[tokio::test]
async fn reads_a_disabled_share_ratio_limit_as_none() {
    let (server, client) = setup().await;
    Mock::given(method("GET"))
        .and(path("/api/v2/app/preferences"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "max_ratio_enabled": false,
            "max_ratio": -1,
        })))
        .mount(&server)
        .await;

    assert_eq!(client.preferences().await.unwrap().share_ratio_limit(), None);
}

#[tokio::test]
async fn sets_and_removes_the_share_ratio_limit() {
    let (server, client) = setup().await;
    // Checked a field at a time, as the key order depends on serde_json's features.
    Mock::given(method("POST"))
        .and(path("/api/v2/app/setPreferences"))
        .and(body_string_contains(form_encode(r#""max_ratio_enabled":true"#)))
        .and(body_string_contains(form_encode(r#""max_ratio":2.0"#)))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v2/app/setPreferences"))
        .and(body_string(format!(
            "json={}",
            form_encode(r#"{"max_ratio_enabled":false}"#)
        )))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;

    client.set_share_ratio_limit(Some(2.0)).await.unwrap();
    client.set_share_ratio_limit(None).await.unwrap();
}

#[tokio::test]
async fn reads_the_seeding_time_limit_from_the_preferences() {
    for (enabled, minutes, expected) in [(true, 90, Some(90)), (false, 90, None), (true, -1, None)] {
        let (server, client) = setup().await;
        Mock::given(method("GET"))
            .and(path("/api/v2/app/preferences"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "max_seeding_time_enabled": enabled,
                "max_seeding_time": minutes,
            })))
            .mount(&server)
            .await;

        assert_eq!(client.preferences().await.unwrap().seeding_time_limit(), expected);
    }
}

#[tokio::test]
async fn sets_and_removes_the_seeding_time_limit() {
    let (server, client) = setup().await;
    // The second is capped to what fits in qBittorrent's 32-bit setting.
    for minutes in ["90", "2147483647"] {
        Mock::given(method("POST"))
            .and(path("/api/v2/app/setPreferences"))
            .and(body_string_contains(form_encode(r#""max_seeding_time_enabled":true"#)))
            .and(body_string_contains(form_encode(&format!(
                r#""max_seeding_time":{minutes}"#
            ))))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("POST"))
        .and(path("/api/v2/app/setPreferences"))
        .and(body_string(format!(
            "json={}",
            form_encode(r#"{"max_seeding_time_enabled":false}"#)
        )))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;

    client.set_seeding_time_limit(Some(90)).await.unwrap();
    client.set_seeding_time_limit(Some(u64::MAX)).await.unwrap();
    client.set_seeding_time_limit(None).await.unwrap();
}

#[tokio::test]
async fn reports_an_expired_session_when_setting_preferences() {
    let (server, client) = setup().await;
    expect(&server, "POST", "/api/v2/app/setPreferences", 403).await;

    let result = client.set_share_ratio_limit(None).await;
    assert!(matches!(result, Err(Error::NotLoggedIn)), "{result:?}");
}

/// `text` as `application/x-www-form-urlencoded`, like the client sends it.
fn form_encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => char::from(byte).to_string(),
            b' ' => "+".to_owned(),
            byte => format!("%{byte:02X}"),
        })
        .collect()
}
