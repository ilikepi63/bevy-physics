//! Versioned world replication, engine- and transport-agnostic.
//!
//! The server keeps one [`ClientFeed`] per client: each tick it compares the
//! world state with what it last sent that client and, **only if something
//! changed**, bumps that client's version and produces a [`WorldDiff`]. The
//! client's [`Replica`] applies diffs in version order; if it ever sees a gap
//! (on 4, receives 7) it asks for the missing versions (5, 6) and applies them
//! in order once they arrive. A client too far behind the feed's history gets
//! a full state instead.
//!
//! Diffs are entity-granular: a spawned or changed entity is sent whole, a
//! removed one by id.

use std::collections::{BTreeMap, HashMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::{EnemySnapshot, LootSnapshot, PlayerSnapshot, ProjectileSnapshot};

/// How many recent diffs a feed keeps to answer catch-up requests.
pub const DIFF_HISTORY: usize = 128;

/// Everything a client is shown about the world.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct WorldState {
    pub players: Vec<PlayerSnapshot>,
    pub enemies: Vec<EnemySnapshot>,
    pub projectiles: Vec<ProjectileSnapshot>,
    pub loot: Vec<LootSnapshot>,
}

/// Changes to one entity list: entities spawned or changed (sent whole) and
/// entities removed (by id).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct EntityDiff<T> {
    pub upserted: Vec<T>,
    pub removed: Vec<u32>,
}

impl<T> Default for EntityDiff<T> {
    fn default() -> Self {
        Self {
            upserted: Vec::new(),
            removed: Vec::new(),
        }
    }
}

impl<T> EntityDiff<T> {
    pub fn is_empty(&self) -> bool {
        self.upserted.is_empty() && self.removed.is_empty()
    }
}

/// The changes between two consecutive versions of a client's world.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct WorldDiff {
    pub players: EntityDiff<PlayerSnapshot>,
    pub enemies: EntityDiff<EnemySnapshot>,
    pub projectiles: EntityDiff<ProjectileSnapshot>,
    pub loot: EntityDiff<LootSnapshot>,
}

impl WorldDiff {
    pub fn is_empty(&self) -> bool {
        self.players.is_empty()
            && self.enemies.is_empty()
            && self.projectiles.is_empty()
            && self.loot.is_empty()
    }
}

/// A replicated entity with a stable id.
pub trait Replicated: Clone + PartialEq {
    fn id(&self) -> u32;
}

impl Replicated for PlayerSnapshot {
    fn id(&self) -> u32 {
        self.id
    }
}
impl Replicated for EnemySnapshot {
    fn id(&self) -> u32 {
        self.id
    }
}
impl Replicated for ProjectileSnapshot {
    fn id(&self) -> u32 {
        self.id
    }
}
impl Replicated for LootSnapshot {
    fn id(&self) -> u32 {
        self.id
    }
}

fn diff_list<T: Replicated>(old: &[T], new: &[T]) -> EntityDiff<T> {
    let before: HashMap<u32, &T> = old.iter().map(|e| (e.id(), e)).collect();
    let after: HashMap<u32, &T> = new.iter().map(|e| (e.id(), e)).collect();
    EntityDiff {
        upserted: new
            .iter()
            .filter(|e| before.get(&e.id()) != Some(e))
            .cloned()
            .collect(),
        removed: old
            .iter()
            .map(Replicated::id)
            .filter(|id| !after.contains_key(id))
            .collect(),
    }
}

fn apply_list<T: Replicated>(list: &mut Vec<T>, diff: &EntityDiff<T>) {
    list.retain(|e| !diff.removed.contains(&e.id()));
    for e in &diff.upserted {
        match list.iter_mut().find(|x| x.id() == e.id()) {
            Some(slot) => *slot = e.clone(),
            None => list.push(e.clone()),
        }
    }
}

impl WorldState {
    /// The diff that turns `self` into `new`.
    pub fn diff(&self, new: &WorldState) -> WorldDiff {
        WorldDiff {
            players: diff_list(&self.players, &new.players),
            enemies: diff_list(&self.enemies, &new.enemies),
            projectiles: diff_list(&self.projectiles, &new.projectiles),
            loot: diff_list(&self.loot, &new.loot),
        }
    }

    pub fn apply(&mut self, diff: &WorldDiff) {
        apply_list(&mut self.players, &diff.players);
        apply_list(&mut self.enemies, &diff.enemies);
        apply_list(&mut self.projectiles, &diff.projectiles);
        apply_list(&mut self.loot, &diff.loot);
    }
}

/// One versioned diff, as kept in a feed's history.
#[derive(Clone, Debug, PartialEq)]
pub struct VersionedDiff {
    pub version: u64,
    pub server_time: f64,
    pub diff: WorldDiff,
}

/// Server side: the replication stream for one client.
#[derive(Debug)]
pub struct ClientFeed {
    version: u64,
    sent: WorldState,
    history: VecDeque<VersionedDiff>,
}

impl ClientFeed {
    /// Start a feed at version 1 with `state` (sent to the client as its full
    /// state).
    pub fn new(state: WorldState) -> Self {
        Self {
            version: 1,
            sent: state,
            history: VecDeque::new(),
        }
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// The state the client has as of `version()`.
    pub fn state(&self) -> &WorldState {
        &self.sent
    }

    /// Compare `state` with what this client last got; if anything changed,
    /// bump the version and return the diff to send. `None` = nothing changed
    /// (no version, nothing to send).
    pub fn update(&mut self, state: &WorldState, server_time: f64) -> Option<VersionedDiff> {
        let diff = self.sent.diff(state);
        if diff.is_empty() {
            return None;
        }
        self.version += 1;
        self.sent = state.clone();
        let v = VersionedDiff {
            version: self.version,
            server_time,
            diff,
        };
        self.history.push_back(v.clone());
        while self.history.len() > DIFF_HISTORY {
            self.history.pop_front();
        }
        Some(v)
    }

    /// Diffs `from..=to` for a catch-up request, or `None` if any of them has
    /// aged out of the history (the client then needs a full state).
    pub fn diffs(&self, from: u64, to: u64) -> Option<Vec<VersionedDiff>> {
        if from > to || to > self.version {
            return None;
        }
        let found: Vec<VersionedDiff> = self
            .history
            .iter()
            .filter(|d| d.version >= from && d.version <= to)
            .cloned()
            .collect();
        (found.len() as u64 == to - from + 1).then_some(found)
    }
}

/// Client side: the replicated world, kept in step with the server's versions.
#[derive(Debug, Default)]
pub struct Replica {
    pub state: WorldState,
    /// Last version applied (0 = nothing yet).
    pub version: u64,
    /// Server clock as of the last applied version.
    pub server_time: f64,
    /// Diffs received ahead of a gap, waiting for the missing versions.
    pending: BTreeMap<u64, (f64, WorldDiff)>,
    /// Highest version already requested, so a gap is only asked for once.
    requested_up_to: u64,
}

/// What the replica needs from the caller after taking in a message.
#[derive(Debug, Default, PartialEq)]
pub struct ReplicaUpdate {
    /// The state advanced (re-render).
    pub changed: bool,
    /// Ask the server for these versions (inclusive).
    pub request: Option<(u64, u64)>,
}

impl Replica {
    /// Replace everything with a full state at `version`.
    pub fn full_state(&mut self, version: u64, server_time: f64, state: WorldState) -> ReplicaUpdate {
        if version < self.version {
            return ReplicaUpdate::default();
        }
        self.state = state;
        self.version = version;
        self.server_time = server_time;
        self.pending.retain(|&v, _| v > version);
        self.requested_up_to = self.requested_up_to.max(version);
        self.drain();
        ReplicaUpdate {
            changed: true,
            request: None,
        }
    }

    /// Take in diff `version`: apply it (and anything it unblocks) if it's
    /// next, ignore it if already applied, or hold it and request the gap.
    pub fn diff(&mut self, version: u64, server_time: f64, diff: WorldDiff) -> ReplicaUpdate {
        if self.version == 0 || version <= self.version {
            return ReplicaUpdate::default(); // no base yet, or already applied
        }
        self.pending.insert(version, (server_time, diff));
        let before = self.version;
        self.drain();
        let mut update = ReplicaUpdate {
            changed: self.version != before,
            request: None,
        };
        // Still a gap below the earliest pending diff → ask for it once.
        if let Some(&first) = self.pending.keys().next() {
            let (from, to) = (self.version + 1, first - 1);
            if to > self.requested_up_to {
                update.request = Some((from.max(self.requested_up_to + 1), to));
                self.requested_up_to = to;
            }
        }
        update
    }

    fn drain(&mut self) {
        while let Some((time, diff)) = self.pending.remove(&(self.version + 1)) {
            self.state.apply(&diff);
            self.version += 1;
            self.server_time = time;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Health, LootKind, Vec3};

    fn loot(id: u32, x: f32) -> LootSnapshot {
        LootSnapshot {
            id,
            position: Vec3::new(x, 0.0, 0.0),
            kind: LootKind::Coins(1),
        }
    }

    fn state(loot_items: Vec<LootSnapshot>) -> WorldState {
        WorldState {
            loot: loot_items,
            ..Default::default()
        }
    }

    #[test]
    fn diff_then_apply_reproduces_state() {
        let a = state(vec![loot(1, 0.0), loot(2, 0.0)]);
        let b = state(vec![loot(2, 5.0), loot(3, 0.0)]);
        let d = a.diff(&b);
        assert_eq!(d.loot.removed, vec![1]);
        assert_eq!(d.loot.upserted.len(), 2);
        let mut c = a.clone();
        c.apply(&d);
        let mut ids: Vec<u32> = c.loot.iter().map(|l| l.id).collect();
        ids.sort();
        assert_eq!(ids, vec![2, 3]);
        assert_eq!(c.loot.iter().find(|l| l.id == 2), b.loot.iter().find(|l| l.id == 2));
    }

    #[test]
    fn unchanged_world_produces_no_version() {
        let s = state(vec![loot(1, 0.0)]);
        let mut feed = ClientFeed::new(s.clone());
        assert!(feed.update(&s, 1.0).is_none());
        assert!(feed.update(&s, 2.0).is_none());
        assert_eq!(feed.version(), 1, "version only moves when the world changes");
        assert!(feed.update(&state(vec![loot(1, 1.0)]), 3.0).is_some());
        assert_eq!(feed.version(), 2);
    }

    #[test]
    fn replica_fills_a_gap_in_order() {
        let mut feed = ClientFeed::new(state(vec![]));
        let mut replica = Replica::default();
        replica.full_state(feed.version(), 0.0, feed.state().clone());

        let v2 = feed.update(&state(vec![loot(1, 0.0)]), 1.0).unwrap();
        let v3 = feed.update(&state(vec![loot(1, 0.0), loot(2, 0.0)]), 2.0).unwrap();
        let v4 = feed.update(&state(vec![loot(2, 0.0)]), 3.0).unwrap();

        // v2 and v3 are "lost": v4 arrives first → request 2..=3.
        let u = replica.diff(v4.version, v4.server_time, v4.diff.clone());
        assert_eq!(u, ReplicaUpdate { changed: false, request: Some((2, 3)) });
        // A duplicate of v4 doesn't re-request.
        assert_eq!(replica.diff(v4.version, v4.server_time, v4.diff).request, None);

        for d in feed.diffs(2, 3).unwrap() {
            replica.diff(d.version, d.server_time, d.diff);
        }
        assert_eq!(replica.version, 4);
        assert_eq!(replica.state, *feed.state());
        let _ = (v2, v3);
    }

    #[test]
    fn aged_out_history_needs_full_state() {
        let mut feed = ClientFeed::new(state(vec![]));
        for i in 0..(DIFF_HISTORY as u32 + 5) {
            feed.update(&state(vec![loot(1, i as f32)]), i as f64);
        }
        assert!(feed.diffs(2, 3).is_none());
        let v = feed.version();
        assert!(feed.diffs(v - 1, v).is_some());
    }

    #[test]
    fn diff_roundtrips_over_the_wire() {
        let d = state(vec![]).diff(&WorldState {
            enemies: vec![EnemySnapshot {
                id: 9,
                kind: crate::EnemyKind::Grunt,
                position: Vec3::new(1.0, 2.0, 3.0),
                yaw: 0.5,
                health: Health::new(30),
                winding_up: false,
                statuses: vec![],
            }],
            ..Default::default()
        });
        let back: WorldDiff = crate::decode(&crate::encode(&d)).unwrap();
        assert_eq!(back, d);
    }
}
