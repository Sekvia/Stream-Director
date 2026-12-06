//! OBS connection (obs-websocket v5, built into OBS 28+).

use obws::requests::sources::{SourceId, TakeScreenshot};
use obws::Client;

pub struct Obs {
    client: Client,
}

impl Obs {
    pub async fn connect(host: &str, port: u16, password: Option<String>) -> anyhow::Result<Self> {
        let not_reachable = || {
            anyhow::anyhow!(
                "OBS isn't answering on {host}:{port}. Is OBS open, and is \"Enable WebSocket server\" ticked in Tools > WebSocket Server Settings?"
            )
        };
        let client = tokio::time::timeout(std::time::Duration::from_secs(5), Client::connect(host, port, password))
            .await
            .map_err(|_| not_reachable())?
            .map_err(|e| match e {
                obws::error::Error::Connect(_) | obws::error::Error::Timeout => not_reachable(),
                obws::error::Error::Handshake(_) => anyhow::anyhow!(
                    "OBS refused the connection: check the WebSocket password in Settings (OBS > Tools > WebSocket Server Settings > Show Connect Info)"
                ),
                other => anyhow::anyhow!("OBS: {other}"),
            })?;
        Ok(Self { client })
    }

    /// Screenshot of what viewers see right now.
    pub async fn program_screenshot(&self, width: u32) -> anyhow::Result<image::DynamicImage> {
        let scene = self.client.scenes().current_program_scene().await?.id.name;
        self.source_screenshot(&scene, width).await
    }

    pub async fn source_screenshot(
        &self,
        source: &str,
        width: u32,
    ) -> anyhow::Result<image::DynamicImage> {
        let uri = self
            .client
            .sources()
            .take_screenshot(TakeScreenshot {
                source: SourceId::Name(source),
                format: "jpg",
                width: Some(width),
                height: None,
                compression_quality: Some(75),
            })
            .await?;
        super::decode_data_uri(&uri)
    }
}
