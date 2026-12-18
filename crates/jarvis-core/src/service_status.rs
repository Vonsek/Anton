//! Read-only service probes invoked only from Anton's direct conversation.
use crate::{prefs::Prefs, store::Store};
use anyhow::{bail, ensure, Result};
use serde_json::{json, Value};
use std::net::TcpStream;
use std::{io::Read, time::Duration};

pub const PROBES: [(&str, &str, &str); 4] = [
    ("github", "GitHub · olästa notiser", "ANTON_GITHUB_TOKEN"),
    ("spotify", "Spotify · aktuell låt", "ANTON_SPOTIFY_TOKEN"),
    (
        "home",
        "Home Assistant · lokal enhet på port 8123",
        "ANTON_HOME_TOKEN",
    ),
    ("obs", "OBS · inspelning på port 4455", "ANTON_OBS_PASSWORD"),
];

pub fn status(store: &Store, service: &str) -> Result<String> {
    let prefs = Prefs::load(store);
    ensure!(
        prefs.status_services.contains(service),
        "Aktivera tjänsten under Kopplingar"
    );
    let (_, _, key) = PROBES
        .iter()
        .find(|(id, _, _)| *id == service)
        .ok_or_else(|| anyhow::anyhow!("Okänd tjänst"))?;
    let secret = store.secret_value(key);
    let timeout = Duration::from_secs(5);
    if service == "obs" {
        let stream = TcpStream::connect_timeout(&([127, 0, 0, 1], 4455).into(), timeout)?;
        return Ok(obs(stream, secret.as_deref())?.to_string());
    }
    let token = secret.ok_or_else(|| anyhow::anyhow!("Lägg till {key} under API-nycklar"))?;
    ensure!(
        token.bytes().all(|b| b.is_ascii_graphic()),
        "Ogiltigt nyckelformat"
    );
    let url = match service {
        "github" => "https://api.github.com/notifications?per_page=100".to_owned(),
        "spotify" => "https://api.spotify.com/v1/me/player/currently-playing".to_owned(),
        "home" => {
            let entity = prefs.home_entity.trim();
            ensure!(
                entity.len() <= 128
                    && entity
                        .split_once('.')
                        .is_some_and(|(a, b)| [a, b].iter().all(|s| !s.is_empty()
                            && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))),
                "Ange en giltig enhet i Kopplingar"
            );
            format!("http://127.0.0.1:8123/api/states/{entity}")
        }
        _ => bail!("Okänd tjänst"),
    };
    let agent = ureq::AgentBuilder::new()
        .timeout(timeout)
        .redirects(0)
        .build();
    let response = agent
        .get(&url)
        .set("Authorization", &format!("Bearer {token}"))
        .set("User-Agent", "Anton")
        .call()
        .map_err(|error| match error {
            ureq::Error::Status(code, _) => anyhow::anyhow!("Tjänsten svarade med HTTP {code}"),
            _ => anyhow::anyhow!("Kunde inte nå tjänsten"),
        })?;
    if response.status() == 204 && service == "spotify" {
        return Ok(json!({"playing":false}).to_string());
    }
    ensure!(response.status() == 200, "Oväntat svar från tjänsten");
    let value: Value = serde_json::from_reader(response.into_reader().take(2_000_000))?;
    Ok(filter(service, value)?.to_string())
}

fn filter(service: &str, value: Value) -> Result<Value> {
    let short = |v: &Value| v.as_str().map(|s| s.chars().take(160).collect::<String>());
    match service {
        "spotify" if value["is_playing"].is_boolean() => Ok(json!({
            "playing":value["is_playing"],"track":short(&value["item"]["name"]),
            "artist":short(&value["item"]["artists"][0]["name"])
        })),
        "github" if value.is_array() => {
            Ok(json!({"unread_in_page":value.as_array().unwrap().len()}))
        }
        "home" if value["state"].is_string() => Ok(json!({"state":short(&value["state"])})),
        _ => bail!("Oväntat format på tjänstens svar"),
    }
}

fn obs(stream: TcpStream, password: Option<&str>) -> Result<Value> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use sha2::{Digest, Sha256};
    use tungstenite::{client::client_with_config, protocol::WebSocketConfig};
    stream.set_read_timeout(Some(Duration::from_secs(4)))?;
    stream.set_write_timeout(Some(Duration::from_secs(4)))?;
    let cfg = WebSocketConfig {
        max_message_size: Some(65536),
        max_frame_size: Some(65536),
        ..Default::default()
    };
    let (mut socket, _) = client_with_config("ws://127.0.0.1:4455", stream, Some(cfg))
        .map_err(|_| anyhow::anyhow!("Kontrollera OBS WebSocket"))?;
    let hello: Value = serde_json::from_str(socket.read()?.to_text()?)?;
    ensure!(hello["op"] == 0, "Ogiltig OBS-hälsning");
    let mut identify = json!({"op":1,"d":{"rpcVersion":1,"eventSubscriptions":0}});
    if let Some(auth) = hello["d"].get("authentication") {
        let (Some(pass), Some(salt), Some(challenge)) =
            (password, auth["salt"].as_str(), auth["challenge"].as_str())
        else {
            bail!("Kontrollera ANTON_OBS_PASSWORD")
        };
        let hash = |s: String| STANDARD.encode(Sha256::digest(s.as_bytes()));
        let secret = hash(format!("{pass}{salt}"));
        identify["d"]["authentication"] = hash(format!("{secret}{challenge}")).into();
    }
    socket.send(identify.to_string().into())?;
    let ready: Value = serde_json::from_str(socket.read()?.to_text()?)?;
    ensure!(ready["op"] == 2, "OBS nekade anslutningen");
    socket.send(
        json!({"op":6,"d":{"requestType":"GetRecordStatus","requestId":"anton-status"}})
            .to_string()
            .into(),
    )?;
    let result: Value = serde_json::from_str(socket.read()?.to_text()?)?;
    let data = &result["d"];
    ensure!(
        result["op"] == 7
            && data["requestId"] == "anton-status"
            && data["requestStatus"]["result"] == true
            && data["responseData"]["outputActive"].is_boolean(),
        "OBS kunde inte rapportera inspelningsstatus"
    );
    Ok(json!({"recording":data["responseData"]["outputActive"]}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_status_only_returns_requested_fields() {
        let v=filter("spotify",json!({"is_playing":true,"item":{"name":"Musik","artists":[{"name":"Grupp"}],"private":"x"}})).unwrap();
        assert_eq!(v, json!({"playing":true,"track":"Musik","artist":"Grupp"}));
        assert_eq!(
            filter("github", json!([{"subject":{"title":"Private"}}])).unwrap(),
            json!({"unread_in_page":1})
        );
        assert_eq!(
            filter(
                "home",
                json!({"state":"on","attributes":{"secret":"value"}})
            )
            .unwrap(),
            json!({"state":"on"})
        );
        assert!(filter("home", json!({})).is_err());
    }
    #[test]
    fn service_status_obs_only_reads_recording() {
        use std::net::TcpListener;
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let peer = std::thread::spawn(move || {
            let mut socket = tungstenite::accept(server.accept().unwrap().0).unwrap();
            socket
                .send(json!({"op":0,"d":{"rpcVersion":1}}).to_string().into())
                .unwrap();
            let identify: Value =
                serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(identify["op"], 1);
            assert!(identify["d"].get("authentication").is_none());
            socket
                .send(
                    json!({"op":2,"d":{"negotiatedRpcVersion":1}})
                        .to_string()
                        .into(),
                )
                .unwrap();
            let request: Value =
                serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(request["d"]["requestType"], "GetRecordStatus");
            socket.send(json!({"op":7,"d":{"requestId":request["d"]["requestId"],"requestStatus":{"result":true},"responseData":{"outputActive":true}}}).to_string().into()).unwrap();
        });
        let result = obs(client, Some("not shared")).unwrap();
        assert_eq!(result, json!({"recording":true}));
        peer.join().unwrap();
    }
}
