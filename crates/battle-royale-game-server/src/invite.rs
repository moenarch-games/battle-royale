//! Invite mode (#61, mmorpg #1418): a match hosted on someone's own computer becomes a
//! `moenarch.com` lobby, and friends join it over game-server's WebRTC transport
//! (direct-first ICE, the setup service's TURN credentials as fallback).
//!
//! The WebRTC attachment joins the same served match: it starts no second tick loop and
//! takes no ownership, so the match keeps its single writer. The setup service only
//! carries rendezvous and signaling. The arena is ephemeral (nothing is saved), so any
//! authenticated participant of the match's lobby may play, bounded by the lobby size
//! and the match's own admission phase.

use crate::{BattleRoyaleGameServerAdapter, HostedMatch, route_match_id};
use game_server::webrtc_transport::{
    Lobby, SetupConfig, WebRtcControlService, WebRtcHost, WebRtcHostConfig,
};
use game_server::{ControlContext, ControlServiceError, LiveMatchHost, MatchId};
use std::sync::Arc;
use std::time::Duration;

/// The production setup service; invitation text never chooses another.
pub const SETUP_ORIGIN: &str = "https://moenarch.com";
/// The setup service's page that turns a lobby into a shareable arena invite link.
pub const LINK_PAGE: &str = "/mmorpg-arena.html";
/// Seats in one match's lobby, the host included: the setup service's maximum.
pub const LOBBY_SIZE: usize = 16;
/// A loopback setup service for local acceptance only (`http://127.0.0.1:<port>`).
pub const TEST_SETUP_ENDPOINT: &str = "BATTLE_ROYALE_TEST_SETUP_ENDPOINT";
/// The local interface address WebRTC binds; by default the one with the default route.
pub const WEBRTC_BIND_IP: &str = "BATTLE_ROYALE_WEBRTC_BIND_IP";

const RETRY_DELAY: Duration = Duration::from_secs(5);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(60);

/// The setup endpoint: production `https://moenarch.com`, or a loopback HTTP test service.
pub fn setup_endpoint() -> Result<String, String> {
    match std::env::var(TEST_SETUP_ENDPOINT) {
        Ok(value) => {
            let loopback = ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"]
                .iter()
                .any(|prefix| value.starts_with(prefix));
            if !loopback || value.ends_with('/') {
                return Err(format!(
                    "{TEST_SETUP_ENDPOINT} must be a loopback http://host:port"
                ));
            }
            Ok(value)
        }
        Err(std::env::VarError::NotPresent) => Ok(SETUP_ORIGIN.to_owned()),
        Err(_) => Err(format!("{TEST_SETUP_ENDPOINT} is invalid")),
    }
}

/// The local interface address WebRTC gathers host candidates on.
pub fn bind_ip() -> Result<String, String> {
    if let Ok(value) = std::env::var(WEBRTC_BIND_IP) {
        let ip: std::net::IpAddr = value
            .parse()
            .map_err(|_| format!("{WEBRTC_BIND_IP} is not an IP address"))?;
        if ip.is_unspecified() || ip.is_multicast() {
            return Err(format!(
                "{WEBRTC_BIND_IP} must be an actual local interface"
            ));
        }
        return Ok(ip.to_string());
    }
    if std::env::var_os(TEST_SETUP_ENDPOINT).is_some() {
        return Ok("127.0.0.1".to_owned());
    }
    // No packet is sent: connecting a UDP socket only selects the default route's interface.
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").map_err(|error| error.to_string())?;
    socket
        .connect("1.1.1.1:53")
        .map_err(|_| "No network route; connect to a network and restart the host".to_owned())?;
    Ok(socket
        .local_addr()
        .map_err(|error| error.to_string())?
        .ip()
        .to_string())
}

/// The page that makes the shareable link for one match's lobby. It carries only the
/// public lobby code, match id and the match's netcode option, never a credential.
#[must_use]
pub fn link_page(endpoint: &str, lobby_id: &str, match_id: &MatchId, hit_rewind: bool) -> String {
    let netcode = if hit_rewind { "&netcode=rewind" } else { "" };
    format!(
        "{endpoint}{LINK_PAGE}?lobbyId={lobby_id}&matchId={}{netcode}",
        match_id.as_str()
    )
}

/// Battle Royale has no reliable-control operations; WebRTC peers get the same refusal.
struct NoControl;

impl WebRtcControlService for NoControl {
    fn handle(
        &self,
        _participant_id: &str,
        _match_id: &MatchId,
        _context: ControlContext,
        _payload: &[u8],
    ) -> Result<Vec<u8>, ControlServiceError> {
        Err(ControlServiceError::new(
            "battle royale has no control operations",
        ))
    }
}

/// Keeps one match invitable while the host serves it. A lobby that ends (setup expiry,
/// a lost signaling connection) is replaced by a new one with a new code; the old link
/// stops working and the new link page is printed.
pub async fn share(host: LiveMatchHost<BattleRoyaleGameServerAdapter>, hosted: HostedMatch) {
    while !host.is_serving() {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut delay = RETRY_DELAY;
    loop {
        let problem = match share_once(&host, hosted).await {
            Ok(()) => "its lobby ended".to_owned(),
            Err(error) => error,
        };
        if !host.is_serving() {
            return;
        }
        eprintln!(
            "Match {}: invite unavailable ({problem}); registering a new lobby in {} s.",
            hosted.match_id.get(),
            delay.as_secs()
        );
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(MAX_RETRY_DELAY);
    }
}

async fn share_once(
    host: &LiveMatchHost<BattleRoyaleGameServerAdapter>,
    hosted: HostedMatch,
) -> Result<(), String> {
    let endpoint = setup_endpoint()?;
    let config = SetupConfig::new(&endpoint, SETUP_ORIGIN).map_err(|error| error.to_string())?;
    let lobby = Lobby::create_persistent(config, LOBBY_SIZE)
        .await
        .map_err(|error| error.to_string())?;
    let match_id = route_match_id(hosted.match_id).map_err(|error| error.to_string())?;
    let page = link_page(&endpoint, lobby.lobby_id(), &match_id, hosted.hit_rewind);
    let rewind = if hosted.hit_rewind {
        ", hit rewind"
    } else {
        ""
    };
    let rtc = WebRtcHost::attach(
        lobby,
        host.clone(),
        match_id,
        Arc::new(NoControl),
        WebRtcHostConfig {
            bind_ip: bind_ip()?,
            relay_only: false,
        },
    )
    .map_err(|error| error.to_string())?;
    println!(
        "Match {}{rewind}: lobby {} — make its invite link at {page}",
        hosted.match_id.get(),
        rtc.lobby_id()
    );
    rtc.run(|_participant| true, std::future::pending())
        .await
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use battle_royale_core::BattleMatchId;

    #[test]
    fn link_page_names_only_public_lobby_and_match() {
        let match_id = route_match_id(BattleMatchId::new(2)).unwrap();
        assert_eq!(
            link_page(SETUP_ORIGIN, "0123456789AB", &match_id, true),
            "https://moenarch.com/mmorpg-arena.html?lobbyId=0123456789AB&matchId=br-0000000000000002&netcode=rewind"
        );
        assert_eq!(
            link_page("http://127.0.0.1:8787", "0123456789AB", &match_id, false),
            "http://127.0.0.1:8787/mmorpg-arena.html?lobbyId=0123456789AB&matchId=br-0000000000000002"
        );
    }
}
