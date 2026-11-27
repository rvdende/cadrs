//! Reads SolidWorks documents (`.sldprt`, `.sldasm`): the container and its streams, each
//! configuration's Parasolid body, and the feature tree.
//!
//! The format is undocumented. What is known of it is from *SLDPRT format research* by blussyya,
//! <https://github.com/blussyya/sldprt-format-research>, licensed under CC BY-SA 4.0, and its
//! reference implementation (solidworks-converters and the lab notebook's scripts, Apache-2.0);
//! see `NOTICE`. No SolidWorks or Parasolid code, binaries or SDKs were used.

pub mod archive;
mod classes;
pub mod config0;
pub mod container;
pub mod features;
pub mod keywords;
pub mod mates;

use container::{ContainerKind, Streams};

/// A SolidWorks document, its streams read.
#[derive(Debug, Clone)]
pub struct SwDocument {
    pub streams: Streams,
}

/// A configuration's Parasolid partition.
#[derive(Debug, Clone)]
pub struct Partition {
    /// The stream it came from, `Contents/Config-N-Partition`.
    pub stream: String,
    /// The configuration number N.
    pub config: u32,
    /// The partition's transmit data (neutral binary), the stream's first section.
    pub data: Vec<u8>,
}

impl SwDocument {
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        Ok(Self {
            streams: Streams::read(bytes)?,
        })
    }

    pub fn container(&self) -> ContainerKind {
        self.streams.kind
    }

    /// The `Config-N-Partition` streams, by N.
    pub fn partition_streams(&self) -> Vec<(u32, &str)> {
        let mut out: Vec<(u32, &str)> = self
            .streams
            .names()
            .filter_map(|name| {
                let leaf = name.rsplit('/').next()?;
                let n = leaf.strip_prefix("Config-")?.strip_suffix("-Partition")?;
                Some((n.parse().ok()?, name))
            })
            .collect();
        out.sort();
        out
    }

    /// The configuration active when the file was saved: the one whose `Config-N-ModelHeader` is
    /// closest to `Header2` (a copy of it from about SolidWorks 2020 on), else the lowest N.
    pub fn active_config(&self) -> Option<u32> {
        let parts = self.partition_streams();
        let header = self.streams.get("Header2");
        let mut best = None;
        if let Some(h) = header {
            let mut score = 0.0;
            for &(n, _) in &parts {
                let Some(m) = self.streams.get(&format!("Config-{n}-ModelHeader")) else {
                    continue;
                };
                let c = closeness(m, h);
                if c > score {
                    score = c;
                    best = Some(n);
                }
            }
        }
        best.or(parts.first().map(|p| p.0))
    }

    /// Configuration `config`'s partition: the first section of its `Config-N-Partition` stream
    /// (the sections after it are rollback deltas).
    pub fn partition(&self, config: u32) -> Result<Partition, String> {
        let (_, name) = self
            .partition_streams()
            .into_iter()
            .find(|p| p.0 == config)
            .ok_or_else(|| format!("no partition for configuration {config}"))?;
        let stream = self.streams.streams.get(name).ok_or("stream missing")?;
        let (data, _) = container::section(stream, 0).map_err(|e| format!("{name}: {e}"))?;
        Ok(Partition {
            stream: name.to_string(),
            config,
            data,
        })
    }

    /// The saved configuration's partition.
    pub fn active_partition(&self) -> Result<Partition, String> {
        let n = self
            .active_config()
            .ok_or("the document holds no body (no Config-N-Partition stream)")?;
        self.partition(n)
    }

    /// Configuration `config`'s feature tree (`Config-N-ResolvedFeatures`), read as far as the
    /// reader knows its classes ([`archive::Archive::error`] says where it stopped).
    pub fn feature_archive(&self, config: u32) -> Option<archive::Archive> {
        let b = self
            .streams
            .get(&format!("Config-{config}-ResolvedFeatures"))?;
        let version = self.version().unwrap_or(0);
        let c0 = self.config_archive(config);
        Some(archive::read_resolved_features_with(
            b,
            version,
            c0.as_ref(),
        ))
    }

    /// Configuration `config`'s own archive (`Config-N`), which its feature tree continues.
    pub fn config_archive(&self, config: u32) -> Option<config0::Config0> {
        let b = self.streams.get(&format!("Config-{config}"))?;
        Some(config0::read_config0(b, self.version().unwrap_or(0)))
    }

    /// Configuration `config`'s feature tree, typed ([`features`]).
    pub fn feature_tree(&self, config: u32) -> Option<features::FeatureTree> {
        Some(features::feature_tree(&self.feature_archive(config)?))
    }

    /// The saved configuration's feature tree.
    pub fn active_feature_tree(&self) -> Option<features::FeatureTree> {
        self.feature_tree(self.active_config().unwrap_or(0))
    }

    /// The KeyWords index ([`keywords`]); modern files only.
    pub fn keywords(&self) -> Vec<keywords::Keyword> {
        self.keywords_xml()
            .map(|x| keywords::parse_keywords(&x))
            .unwrap_or_default()
    }

    /// The SolidWorks version that last saved the document (the `_MO_VERSION_<n>` stream name:
    /// 4700 for 2011, then 1000 a year, 15000 for 2022).
    pub fn version(&self) -> Option<u32> {
        self.streams
            .names()
            .filter_map(|n| {
                let at = n.find("_MO_VERSION_")? + "_MO_VERSION_".len();
                n[at..].split('/').next()?.parse().ok()
            })
            .max()
    }

    /// An assembly's mates in configuration `config` (`Config-N-MatesList`); empty when it has
    /// none.
    pub fn mates(&self, config: u32) -> Vec<mates::Mate> {
        let name = format!("Config-{config}-MatesList");
        self.streams
            .streams
            .iter()
            .find(|(k, _)| k.rsplit('/').next() == Some(name.as_str()))
            .map(|(_, b)| mates::read_mates(b))
            .unwrap_or_default()
    }

    /// `swXmlContents/KeyWords`, a plain XML index of the feature tree (modern files only).
    pub fn keywords_xml(&self) -> Option<String> {
        self.streams
            .get("KeyWords")
            .map(|b| String::from_utf8_lossy(b).into_owned())
    }
}

/// Bytes shared at both ends, as a share of the longer one.
fn closeness(a: &[u8], b: &[u8]) -> f64 {
    let n = a.len().min(b.len());
    let p = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let q = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(n - p)
        .take_while(|(x, y)| x == y)
        .count();
    (p + q) as f64 / a.len().max(b.len()).max(1) as f64
}
