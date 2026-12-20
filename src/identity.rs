//! A batch name and a server URL can both outlive the data they identify.
use crate::{batch::Manifest, row::Row, util};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

// Bump when the meaning or eligibility of any geocode form changes.
pub const QUERY_VERSION: u32 = 4;

pub fn batch_hash(manifest: &Manifest, rows: &[Row]) -> Result<String> {
    let mut digest = Sha256::new();
    let mut buf = Vec::new();
    serde_json::to_writer(
        &mut buf,
        &(&manifest.id, &manifest.corpus, &manifest.class, &manifest.snapshot, &manifest.sha256, &manifest.reference),
    )?;
    digest.update(&buf);
    for r in rows {
        buf.clear();
        serde_json::to_writer(&mut buf, r)?;
        digest.update(&buf);
        digest.update(b"\n");
    }
    Ok(util::hex(&digest.finalize()))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Identity {
    pub batch_sha256: String,
    pub query_version: u32,
    pub config_hash: String,
    pub system_version: Option<String>,
}
impl Identity {
    pub fn hash(&self) -> String {
        util::sha256_hex(&serde_json::to_vec(self).expect("serializable identity"))
    }
    pub fn check(&self, batch: &str, cfg: &str, version: Option<&str>) -> Result<()> {
        ensure!(self.batch_sha256 == batch, "batch contents changed since the run");
        ensure!(self.query_version == QUERY_VERSION, "incompatible query generator");
        ensure!(self.config_hash == cfg, "the adapter or --base-url changed");
        ensure!(self.system_version.as_deref() == version, "the system's version changed");
        Ok(())
    }
}
