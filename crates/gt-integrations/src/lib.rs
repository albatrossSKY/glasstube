pub mod control_bus;
pub mod discord;
pub mod jam;
pub mod remote_server;
pub mod scrobble;
pub mod updater;

pub use control_bus::{BusQueueItem, ControlBus, ControlBusCommand, ControlBusSnapshot};
pub use discord::{DiscordRpcClient, DiscordStatus};
pub use jam::{JamIncoming, JamManager, JamWireMessage};
pub use remote_server::{RemoteServerHandle, detect_lan_ipv4, generate_qr_matrix};
pub use scrobble::{ScrobbleManager, ScrobbleTrack, compute_lastfm_sig};
pub use updater::{DEFAULT_RELEASE_REPO, check_github_release, is_newer_semver};
