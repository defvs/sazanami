//! Previews (SPEC §10, Playing): tracks fetched from the network, in order, so that `/api/play` can serve them while
//! they arrive. A preview is one `szn-net` download marked `preview`: its pieces stay in the download store (never
//! rebuilt into files), and it is cancelled (pieces deleted) when it has not been read for [`UNREAD`], when another
//! preview replaces it, on `POST /api/preview/stop`, and when the node starts (`szn-net` removes previews then).

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use szn_model::{EntryId, GroupId, PcmFormat, PcmId, TrackShape, version_id};
use szn_net::dstore::DownloadStore;
use szn_net::{DownloadSpec, DownloadState, TrackSpec};
use tokio::sync::watch;

use super::{Net, jobs};
use crate::api::NetApi;
use crate::api::transfers::{Arriving, PreviewRequest};

/// A preview not read for this long is removed.
pub const UNREAD: Duration = Duration::from_secs(120);

/// How often unread previews are looked for.
const REAP_EVERY: Duration = Duration::from_secs(10);

struct Preview {
    /// The group whose node runs it (SPEC §13), for a track of a group's record; else the public node.
    group: Option<GroupId>,
    download: i64,
    tracks: Vec<PcmId>,
    last_read: Instant,
    failed: Option<String>,
}

/// The previews of a node.
#[derive(Default)]
pub struct Previews(Mutex<Vec<Preview>>);

impl Previews {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Preview>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Marks the previews of a track read: `Some(why it failed)` when a preview has it.
    fn touch(&self, pcm: &PcmId) -> Option<Option<String>> {
        let mut found = None;
        for p in self.lock().iter_mut().filter(|p| p.tracks.contains(pcm)) {
            p.last_read = Instant::now();
            found = Some(found.flatten().or(p.failed.clone()));
        }
        found
    }

    fn take(&self, f: impl Fn(&Preview) -> bool) -> Vec<(Option<GroupId>, i64)> {
        let mut l = self.lock();
        let (gone, kept): (Vec<Preview>, Vec<Preview>) = l.drain(..).partition(|p| f(p));
        *l = kept;
        gone.into_iter().map(|p| (p.group, p.download)).collect()
    }
}

impl Net {
    /// `POST /api/preview`.
    pub(super) fn preview_start(&self, req: PreviewRequest) -> Result<Value> {
        let pcms = req
            .pcm_ids
            .iter()
            .map(|s| s.parse::<PcmId>().map_err(|_| anyhow!("{s}: not a track ID")))
            .collect::<Result<Vec<_>>>()?;
        let record: Option<EntryId> =
            req.record.as_deref().map(|r| crate::show::record_for(&self.node, r)).transpose()?;
        if req.replace {
            self.preview_stop_all();
        }
        let previewed: HashSet<PcmId> = self.previews.lock().iter().flat_map(|p| p.tracks.clone()).collect();
        let mut seen = HashSet::new();
        let mut tracks = Vec::new();
        let mut version = None;
        let mut label = None;
        // The tracks of a group's record are fetched on the group's node, from its members (SPEC §13).
        let mut group: Option<Option<GroupId>> = None;
        for pcm in &pcms {
            if !seen.insert(*pcm) || previewed.contains(pcm) || crate::library::held(&self.node.store, pcm)? {
                continue;
            }
            let (rec, release, t) = self.track_of(record.as_ref(), pcm)?;
            let g = crate::private_groups::entry_group(&self.node, &rec)?;
            if *group.get_or_insert(g) != g {
                bail!("a preview fetches the tracks of one group's records, or of public ones");
            }
            version.get_or_insert_with(|| version_id(&release));
            label.get_or_insert_with(|| format!("preview: {} - {}", release.artist, release.title));
            let shape = TrackShape {
                pcm_id: *pcm,
                format: PcmFormat { rate: t.rate, bits: t.bits, channels: t.channels },
                frames: t.frames,
            };
            tracks.push(TrackSpec { shape, orig_size: t.orig.as_ref().map(|o| o.size) });
        }
        if !tracks.is_empty() {
            let group = group.flatten();
            let p2p = self.node_of(group.as_ref())?;
            let peers = self.rt.block_on(p2p.connected()).unwrap_or_default();
            let spec = DownloadSpec {
                label: label.unwrap_or_default(),
                version,
                tracks: tracks.clone(),
                blobs: Vec::new(),
                peers: peers.into_iter().map(|p| (p.peer, p.addrs)).collect(),
                preview: true,
            };
            let did = self.rt.block_on(p2p.download(spec)).map_err(jobs::download_error)?;
            self.previews.lock().push(Preview {
                group,
                download: did,
                tracks: tracks.iter().map(|t| t.shape.pcm_id).collect(),
                last_read: Instant::now(),
                failed: None,
            });
            let me = self.self_arc()?;
            self.spawn(async move {
                let why = match p2p.wait_download(did).await {
                    Ok(DownloadState::Failed(e)) => e,
                    Err(e) => e.to_string(),
                    Ok(_) => return,
                };
                for p in me.previews.lock().iter_mut().filter(|p| (p.group, p.download) == (group, did)) {
                    p.failed = Some(why.clone());
                }
            });
        }
        let net: &dyn NetApi = self;
        let states = pcms
            .iter()
            .map(|p| {
                let mut s = self.node.player.state(&self.node, Some(net), p)?;
                s["pcm_id"] = json!(p.to_hex());
                Ok(s)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(json!({ "tracks": states }))
    }

    /// A track of the record given, or of a record holding it, with the record.
    fn track_of(
        &self,
        record: Option<&EntryId>,
        pcm: &PcmId,
    ) -> Result<(EntryId, szn_model::Release, szn_model::Track)> {
        let mut recs: Vec<EntryId> = record.copied().into_iter().collect();
        recs.extend(self.node.store.records_with_track(pcm)?);
        for id in recs {
            if let Some((_, _, r)) = crate::show::release(&self.node, &id)?
                && let Some(t) = r.discs.iter().flat_map(|d| &d.tracks).find(|t| t.pcm_id == *pcm).cloned()
            {
                return Ok((id, r, t));
            }
        }
        bail!("no record holds track {}", pcm.to_hex())
    }

    /// Removes every preview: `{stopped}`.
    pub(super) fn preview_stop_all(&self) -> usize {
        let ids = self.previews.take(|_| true);
        self.free_previews(&ids);
        ids.len()
    }

    fn free_previews(&self, ids: &[(Option<GroupId>, i64)]) {
        for (group, did) in ids {
            let Ok(p2p) = self.node_of(group.as_ref()) else { continue };
            if let Err(e) = self.rt.block_on(p2p.cancel(*did)) {
                tracing::warn!("removing preview {did}: {e}");
            }
        }
    }

    /// A track a preview or a download fetches (marking its previews read).
    pub(super) fn preview_arriving(&self, pcm: &PcmId) -> Option<Arriving> {
        let previewed = self.previews.touch(pcm);
        // The download store of the node fetching it: the public one, or a group's.
        let mut first = None;
        for (_, p2p) in self.all_p2p() {
            let store = p2p.download_store().clone();
            let shape = store.track_shape(pcm).ok().flatten();
            if shape.is_some() {
                let failed = previewed.flatten().or_else(|| fetch_failed(&store, pcm));
                return Some(Arriving { store, shape, failed });
            }
            first.get_or_insert(store);
        }
        let store = first?;
        previewed.map(|failed| Arriving { store, shape: None, failed })
    }

    /// Removes previews not read for [`UNREAD`], until the network stops.
    pub(super) async fn reap_previews(self: Arc<Self>, mut stop: watch::Receiver<bool>) {
        loop {
            tokio::select! {
                _ = tokio::time::sleep(REAP_EVERY) => {}
                _ = stop.changed() => return,
            }
            let ids = self.previews.take(|p| p.last_read.elapsed() >= UNREAD);
            if ids.is_empty() {
                continue;
            }
            for (group, did) in ids {
                let Ok(p2p) = self.node_of(group.as_ref()) else { continue };
                tracing::info!("preview {did} not read for {} s: removed", UNREAD.as_secs());
                if let Err(e) = p2p.cancel(did).await {
                    tracing::warn!("removing preview {did}: {e}");
                }
            }
        }
    }
}

/// Why a track's pieces will not come: every download of `store` that fetches it failed (a failed job keeps its
/// download until it is cleared); `None` while one of them runs, is paused or is complete.
fn fetch_failed(store: &DownloadStore, pcm: &PcmId) -> Option<String> {
    let failed = store.ids(Some(&DownloadState::Failed(String::new()))).ok()?;
    if failed.is_empty() {
        return None;
    }
    let mut why = None;
    for id in store.ids(None).ok()? {
        if !store.spec(id).ok().flatten().is_some_and(|s| s.tracks.iter().any(|t| t.shape.pcm_id == *pcm)) {
            continue;
        }
        if !failed.contains(&id) {
            return None;
        }
        if why.is_none()
            && let Some(DownloadState::Failed(e)) = store.info(id).ok().flatten().map(|i| i.state)
        {
            why = Some(e);
        }
    }
    why
}
