//! Out-of-process Sony audio device driver (`open-audioctl-driver-sony`).
//!
//! Exposes Sony WH-1000XM6 controls, 10-band equalizer + Clear Bass, voice guidance, and
//! Sony Automagic + Airoha RACE Single FOTA over the `open-audioctl` `v1.0` contract.

pub mod assets;
pub mod firmware_job;
pub mod fixture;
pub mod i18n;
pub mod session;
pub mod snapshot;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use open_audioctl_contract::{
    AssetData, AssetProvider, AudioDeviceDriver, AudioDeviceSession, BoxFuture, ContractError,
    ContractErrorCode, DeviceDescriptor, DeviceVisual, DiscoveredDevice, DiscoveredTransport,
    EventSink, Locale, LocaleCatalog, MatchedDevice,
};
use open_audioctl_driver_runtime::{
    ActiveJobTracker, FirmwareCheckCache, LocalPngAssetStore, TokioClock, sanitize_id_segment,
};
use open_audioctl_sony::{ModelSpec, SonyUpdateCheck, connect_rfcomm_with_retry, match_discovered};
use open_audioctl_transport::{Clock, HttpClient, RfcommConnector};
use open_audioctl_transport_linux::{
    LinuxHttpClient, LinuxRfcommConnector, resolve_configured_proxy,
};

use crate::fixture::{FixtureHttpClient, FixtureRfcommConnector, SonyFixtureConfig};
use crate::session::{SonySession, map_sony_error};

/// Operating mode of [`SonyDriver`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SonyDriverMode {
    /// Live Linux Bluetooth RFCOMM (`bluer`) and HTTPS (`reqwest`) transports.
    Live,
    /// Deterministic in-memory WH-1000XM6 fixture mode (zero BlueZ/USB/network I/O).
    FixtureDir(PathBuf),
}

/// Sony vendor driver implementing [`AudioDeviceDriver`] and [`AssetProvider`].
#[derive(Clone)]
pub struct SonyDriver {
    catalog: Arc<LocaleCatalog>,
    connector: Arc<dyn RfcommConnector>,
    http: Arc<dyn HttpClient>,
    clock: Arc<dyn Clock>,
    assets: LocalPngAssetStore,
    firmware_cache: FirmwareCheckCache<SonyUpdateCheck>,
    active_jobs: ActiveJobTracker,
}

impl fmt::Debug for SonyDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SonyDriver")
            .field("assets_root", &self.assets.root())
            .finish_non_exhaustive()
    }
}

impl SonyDriver {
    /// Construct a live Linux Sony driver backed by `LinuxRfcommConnector` and `LinuxHttpClient`.
    ///
    /// Picks up proxy defaults from `OPEN_AUDIOCTL_PROXY`, `HTTPS_PROXY`, or `ALL_PROXY`.
    ///
    /// # Errors
    ///
    /// Returns [`serde_json::Error`] if embedded i18n JSON catalogs fail to parse.
    pub fn live(active_jobs: ActiveJobTracker) -> Result<Self, serde_json::Error> {
        Self::live_with_proxy(active_jobs, None)
    }

    /// Construct a live Linux Sony driver with an optional explicit proxy URL override.
    ///
    /// Falls back to `OPEN_AUDIOCTL_PROXY`, `HTTPS_PROXY`, or `ALL_PROXY` when `proxy` is `None`.
    ///
    /// # Errors
    ///
    /// Returns [`serde_json::Error`] if embedded i18n JSON catalogs fail to parse.
    pub fn live_with_proxy(
        active_jobs: ActiveJobTracker,
        proxy: Option<&str>,
    ) -> Result<Self, serde_json::Error> {
        let configured_proxy = resolve_configured_proxy(proxy);
        Ok(Self {
            catalog: Arc::new(i18n::load_catalog()?),
            connector: Arc::new(LinuxRfcommConnector::new()),
            http: Arc::new(LinuxHttpClient::new().with_default_proxy(configured_proxy)),
            clock: Arc::new(TokioClock::new()),
            assets: assets::sony_asset_store(assets::default_assets_root()),
            firmware_cache: FirmwareCheckCache::new(),
            active_jobs,
        })
    }

    /// Construct a deterministic fixture Sony driver loaded from `fixture_dir` (zero OS/network I/O).
    ///
    /// # Errors
    ///
    /// Returns [`serde_json::Error`] if embedded i18n JSON catalogs fail to parse.
    pub fn fixture(
        fixture_dir: Option<&Path>,
        active_jobs: ActiveJobTracker,
    ) -> Result<Self, serde_json::Error> {
        let cfg = SonyFixtureConfig::load_from_dir(fixture_dir);
        Ok(Self {
            catalog: Arc::new(i18n::load_catalog()?),
            connector: Arc::new(FixtureRfcommConnector::new(&cfg)),
            http: Arc::new(FixtureHttpClient::from_config(&cfg)),
            clock: Arc::new(TokioClock::new()),
            assets: assets::sony_asset_store(assets::default_assets_root()),
            firmware_cache: FirmwareCheckCache::new(),
            active_jobs,
        })
    }

    /// Construct a driver with custom transports and asset root for deterministic unit/conformance tests.
    ///
    /// # Errors
    ///
    /// Returns [`serde_json::Error`] if embedded i18n JSON catalogs fail to parse.
    pub fn with_transports(
        connector: Arc<dyn RfcommConnector>,
        http: Arc<dyn HttpClient>,
        clock: Arc<dyn Clock>,
        assets_root: Option<PathBuf>,
        active_jobs: ActiveJobTracker,
    ) -> Result<Self, serde_json::Error> {
        Ok(Self {
            catalog: Arc::new(i18n::load_catalog()?),
            connector,
            http,
            clock,
            assets: assets::sony_asset_store(assets_root),
            firmware_cache: FirmwareCheckCache::new(),
            active_jobs,
        })
    }

    /// Override the optional local assets directory (primarily for tests).
    #[must_use]
    pub fn with_assets_root(mut self, root: Option<PathBuf>) -> Self {
        self.assets = assets::sony_asset_store(root);
        self
    }

    fn resolve_candidate(candidate: &DiscoveredDevice) -> Option<(&'static ModelSpec, &str)> {
        let spec = match_discovered(candidate)?;
        let DiscoveredTransport::Bluetooth { address, .. } = &candidate.transport else {
            return None;
        };
        Some((spec, address.as_str()))
    }
}

impl AssetProvider for SonyDriver {
    fn get_asset(&self, asset_id: &str) -> Option<AssetData> {
        self.assets.get_asset(asset_id)
    }
}

impl AudioDeviceDriver for SonyDriver {
    fn driver_id(&self) -> &'static str {
        "sony"
    }

    fn probe(&self, candidate: &DiscoveredDevice) -> Option<DeviceDescriptor> {
        let (spec, address) = Self::resolve_candidate(candidate)?;
        let id = build_device_id(spec, &candidate.endpoint_id, address);
        let asset_id = self.assets.asset_id_if_available(spec.asset_id);

        Some(DeviceDescriptor {
            id,
            driver_id: self.driver_id().to_owned(),
            kind: spec.kind,
            vendor: spec.vendor.to_owned(),
            model: spec.slug.to_owned(),
            display_name: spec.display_name.to_owned(),
            address: address.to_owned(),
            visual: DeviceVisual {
                theme_icon: spec.theme_icon.to_owned(),
                asset_id,
            },
        })
    }

    fn open_session<'a>(
        &'a self,
        device: &'a MatchedDevice,
        events: EventSink,
    ) -> BoxFuture<'a, Result<Box<dyn AudioDeviceSession>, ContractError>> {
        Box::pin(async move {
            let en = Locale::english();
            let view = self.catalog.for_locale(&en);

            let Some((spec, address)) = device.candidates.iter().find_map(Self::resolve_candidate)
            else {
                return Err(ContractError::new(
                    ContractErrorCode::UnknownDevice,
                    i18n::tr(&view, "error.unknown_device")?,
                ));
            };

            let mdr = connect_rfcomm_with_retry(
                self.connector.as_ref(),
                Arc::clone(&self.clock),
                address,
                spec.rfcomm_channel,
            )
            .await
            .map_err(|e| map_sony_error(&e, &view))?;

            Ok(Box::new(SonySession::new(
                device.binding.descriptor.clone(),
                Arc::clone(&self.catalog),
                mdr,
                spec.rfcomm_channel,
                Arc::clone(&self.connector),
                Arc::clone(&self.http),
                Arc::clone(&self.clock),
                events,
                self.firmware_cache.clone(),
                self.active_jobs.clone(),
            )) as Box<dyn AudioDeviceSession>)
        })
    }
}

fn build_device_id(spec: &ModelSpec, endpoint_id: &str, address: &str) -> String {
    let ep = endpoint_id.trim();
    let addr = address.trim();
    if ep.is_empty() {
        format!("sony-{}-{}", spec.slug, sanitize_id_segment(addr))
    } else if addr.is_empty() || ep.contains(addr) {
        format!("sony-{}-{}", spec.slug, sanitize_id_segment(ep))
    } else {
        format!(
            "sony-{}-{}-{}",
            spec.slug,
            sanitize_id_segment(ep),
            sanitize_id_segment(addr)
        )
    }
}
