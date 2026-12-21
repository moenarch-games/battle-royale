use battle_royale_core::BattleMatchId;
use battle_royale_game_server::{
    HostedMatch, WireIdentity, build_match_entries, build_match_host, invite,
};
use game_server::{
    BrowserRoutePrefix, DEFAULT_HOST_STATUS_PORT, DEFAULT_RECONNECT_GRACE_TICKS, HostSource,
    LiveMatchHost, MatchHostRecoveryConfig, MatchHostServer, MatchHostStatusConfig,
    MatchHostWebTransportConfig, prepare_match_host_for_recovery,
};
use std::env;
use std::error::Error;
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;
use tokio::sync::mpsc;

const DEFAULT_PORT: u16 = 4433;
const DEFAULT_DRAIN_GRACE_MS: u64 = 500;
const DEFAULT_ROUTE_PREFIX: &str = "/game";
const DEFAULT_MATCH_IDS: &str = "1";

#[derive(Clone, Debug, Eq, PartialEq)]
struct ConfigError(String);

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Error for ConfigError {}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    // `--wire-identity` prints what a client build must match and exits (#67), so a launcher
    // or release smoke compares the actual chosen artifacts before serving anyone.
    let identity = WireIdentity::of_this_build()?.to_json();
    match env::args().nth(1).as_deref() {
        None => {}
        Some("--wire-identity") => {
            println!("{identity}");
            return Ok(());
        }
        Some(other) => {
            return Err(ConfigError(format!(
                "unknown argument {other:?}; the host is configured by BATTLE_ROYALE_* variables, and --wire-identity prints its wire identity"
            ))
            .into());
        }
    }
    eprintln!("battle-royale-host wire identity: {identity}");
    let match_ids = parse_match_ids(&read_string("BATTLE_ROYALE_MATCH_IDS", DEFAULT_MATCH_IDS)?)?;
    let port = read_number("BATTLE_ROYALE_PORT", DEFAULT_PORT)?;
    let status_port = read_number("BATTLE_ROYALE_STATUS_PORT", DEFAULT_HOST_STATUS_PORT)?;
    let reconnect_grace_ticks = read_number(
        "BATTLE_ROYALE_RECONNECT_GRACE_TICKS",
        DEFAULT_RECONNECT_GRACE_TICKS,
    )?;
    let drain_grace_ms = read_number("BATTLE_ROYALE_DRAIN_GRACE_MS", DEFAULT_DRAIN_GRACE_MS)?;
    let certificate_pem = PathBuf::from(read_string("BATTLE_ROYALE_CERT_PEM", "cert.pem")?);
    let private_key_pem = PathBuf::from(read_string("BATTLE_ROYALE_KEY_PEM", "key.pem")?);
    let recovery_directory = read_optional_path("BATTLE_ROYALE_RECOVERY_DIR")?;
    let invite_mode = read_flag("BATTLE_ROYALE_INVITE")?;
    let route_prefix = BrowserRoutePrefix::new(read_string(
        "BATTLE_ROYALE_ROUTE_PREFIX",
        DEFAULT_ROUTE_PREFIX,
    )?)?;

    let (shutdown_sender, shutdown_receiver) = mpsc::channel(4);
    install_shutdown_forwarder(shutdown_sender)?;

    let transport_config = MatchHostWebTransportConfig {
        port,
        // Invited players arrive over WebRTC; the WebTransport listener stays on this
        // computer, so an invite host opens no port to the internet.
        bind_ip: invite_mode.then(|| std::net::Ipv4Addr::LOCALHOST.into()),
        certificate_pem,
        private_key_pem,
        route_prefix,
        drain_grace: Duration::from_millis(drain_grace_ms),
        allowed_origins: None,
    };
    let status_config = MatchHostStatusConfig { port: status_port };

    let host: HostSource<_> = if let Some(directory) = recovery_directory {
        if invite_mode {
            return Err(ConfigError(
                "BATTLE_ROYALE_INVITE does not combine with BATTLE_ROYALE_RECOVERY_DIR".to_owned(),
            )
            .into());
        }
        let matches = build_match_entries(match_ids)?;
        let max_matches = matches.len();
        prepare_match_host_for_recovery(
            matches,
            max_matches,
            reconnect_grace_ticks,
            MatchHostRecoveryConfig { directory },
        )
        .await?
        .into()
    } else if invite_mode {
        // Invite mode (#61): each match also becomes a moenarch.com lobby whose guests
        // join that same served match over WebRTC.
        invite::setup_endpoint().map_err(ConfigError)?;
        let host = LiveMatchHost::new(build_match_host(match_ids.clone(), reconnect_grace_ticks)?);
        for hosted in match_ids {
            tokio::spawn(invite::share(host.clone(), hosted));
        }
        host.into()
    } else {
        build_match_host(match_ids, reconnect_grace_ticks)?.into()
    };
    MatchHostServer::new(host, transport_config)
        .status(status_config)
        .shutdown(shutdown_receiver)
        .serve()
        .await?;

    Ok(())
}

/// `7,11:rewind,42`: match ids, each optionally `:rewind` for the arena netcode trial's
/// capped hit rewind in that match (mmorpg #680).
fn parse_match_ids(value: &str) -> Result<Vec<HostedMatch>, ConfigError> {
    if value.is_empty() {
        return Err(ConfigError(
            "BATTLE_ROYALE_MATCH_IDS must not be empty".to_owned(),
        ));
    }

    value
        .split(',')
        .map(|raw| {
            let (id, hit_rewind) = match raw.split_once(':') {
                Some((id, "rewind")) => (id, true),
                Some((_, option)) => {
                    return Err(ConfigError(format!(
                        "BATTLE_ROYALE_MATCH_IDS contains unknown match option {option:?}"
                    )));
                }
                None => (raw, false),
            };
            let match_id = id.parse::<u64>().map(BattleMatchId::new).map_err(|error| {
                ConfigError(format!(
                    "BATTLE_ROYALE_MATCH_IDS contains invalid match id {raw:?}: {error}"
                ))
            })?;
            Ok(HostedMatch {
                match_id,
                hit_rewind,
            })
        })
        .collect()
}

fn read_string(name: &str, default: &str) -> Result<String, ConfigError> {
    match env::var(name) {
        Ok(value) => Ok(value),
        Err(env::VarError::NotPresent) => Ok(default.to_owned()),
        Err(error) => Err(ConfigError(format!("{name} is invalid: {error}"))),
    }
}

/// An opt-in switch: unset or `0` is off, `1` is on.
fn read_flag(name: &str) -> Result<bool, ConfigError> {
    match env::var(name).as_deref() {
        Err(env::VarError::NotPresent) | Ok("" | "0") => Ok(false),
        Ok("1") => Ok(true),
        _ => Err(ConfigError(format!("{name} must be 1 or 0"))),
    }
}

fn read_optional_path(name: &str) -> Result<Option<PathBuf>, ConfigError> {
    match env::var(name) {
        Ok(value) if value.is_empty() => Err(ConfigError(format!("{name} must not be empty"))),
        Ok(value) => Ok(Some(PathBuf::from(value))),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(ConfigError(format!("{name} is invalid: {error}"))),
    }
}

fn read_number<T>(name: &str, default: T) -> Result<T, ConfigError>
where
    T: FromStr,
    T::Err: fmt::Display,
{
    match env::var(name) {
        Ok(value) => value
            .parse::<T>()
            .map_err(|error| ConfigError(format!("{name} is invalid: {error}"))),
        Err(env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(ConfigError(format!("{name} is invalid: {error}"))),
    }
}

#[cfg(unix)]
fn install_shutdown_forwarder(sender: mpsc::Sender<()>) -> Result<(), Box<dyn Error>> {
    use tokio::signal::unix::{SignalKind, signal};

    let mut terminate = signal(SignalKind::terminate())?;
    tokio::spawn(async move {
        loop {
            let signal_received = tokio::select! {
                result = tokio::signal::ctrl_c() => result.is_ok(),
                received = terminate.recv() => received.is_some(),
            };
            if !signal_received || sender.send(()).await.is_err() {
                break;
            }
        }
    });
    Ok(())
}

#[cfg(not(unix))]
fn install_shutdown_forwarder(sender: mpsc::Sender<()>) -> Result<(), Box<dyn Error>> {
    tokio::spawn(async move {
        loop {
            if tokio::signal::ctrl_c().await.is_err() || sender.send(()).await.is_err() {
                break;
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ordered_match_ids() {
        assert_eq!(
            parse_match_ids("7,11,42").unwrap(),
            vec![
                HostedMatch::from(BattleMatchId::new(7)),
                HostedMatch::from(BattleMatchId::new(11)),
                HostedMatch::from(BattleMatchId::new(42)),
            ]
        );
    }

    #[test]
    fn parses_per_match_hit_rewind() {
        assert_eq!(
            parse_match_ids("7,11:rewind").unwrap(),
            vec![
                HostedMatch::from(BattleMatchId::new(7)),
                HostedMatch {
                    match_id: BattleMatchId::new(11),
                    hit_rewind: true,
                },
            ]
        );
        assert!(parse_match_ids("7:lag").is_err());
    }

    #[test]
    fn rejects_empty_and_invalid_match_ids() {
        assert_eq!(
            parse_match_ids("").unwrap_err(),
            ConfigError("BATTLE_ROYALE_MATCH_IDS must not be empty".to_owned())
        );
        assert!(parse_match_ids("7,nope").is_err());
        assert!(parse_match_ids("7,").is_err());
    }
}
